//! Day 44: memory budget, work_mem, max transaction size (executor level).

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{ErrKind, ExecError, ExecLimits, Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::{Component, MemoryAccountant, MvccDb};
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    lang: Language,
    db: Arc<ModelDb>,
    ex: Executor,
    acc: Arc<MemoryAccountant>,
    s: Session,
}

// `budget` wale accountant ke saath executor (0 = koi budget nahi).
fn env(budget: usize) -> Env {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    let acc = Arc::new(MemoryAccountant::new(budget));
    Env {
        _dir: dir,
        lang: Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap(),
        ex: Executor::new(Arc::clone(&db)).with_memory(Arc::clone(&acc)),
        db,
        acc,
        s: Session::new(),
    }
}

impl Env {
    fn run(&mut self, text: &str) -> Result<QueryResult, ExecError> {
        let op = self.lang.parse(text).unwrap();
        self.ex.execute(&mut self.s, op)
    }
    fn ok(&mut self, text: &str) -> QueryResult {
        self.run(text).unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }
    fn count(&mut self, text: &str) -> usize {
        match self.ok(text) {
            QueryResult::Rows { rows, .. } => rows.len(),
            QueryResult::Scored { rows, .. } => rows.len(),
            other => panic!("rows chahiye: {other:?}"),
        }
    }
    fn table(&mut self) {
        self.ok("kw_make kw_tbl t ( id t_int, v t_int, pad t_text ) kw_key ( id )");
    }
    // `ids` ki rows, har ek mein ~200 byte ka pad.
    fn put(&self, ids: std::ops::Range<usize>) -> String {
        let pad = "x".repeat(200);
        let rows: Vec<String> = ids.map(|i| format!("({i},{},'{pad}')", i % 10)).collect();
        format!("kw_put t ( id, v, pad ) kw_rows {}", rows.join(","))
    }
}

fn limits(work_mem: Option<usize>, max_txn_bytes: Option<usize>) -> ExecLimits {
    ExecLimits {
        work_mem,
        max_txn_bytes,
        ..Default::default()
    }
}

// Ek statement jo seema se bada ho: TxnTooLarge, poori txn rollback, pehle wale statements bhi gayab.
#[test]
fn a_big_transaction_is_too_large_and_is_rolled_back() {
    let mut e = env(0);
    e.table();
    e.s.limits = limits(None, Some(20_000));
    e.ok("kw_begin");
    let small = e.put(0..10);
    e.ok(&small);
    let big = e.put(10..300);
    let err = e.run(&big).unwrap_err();
    assert!(
        matches!(err, ExecError::TxnTooLarge { limit: 20_000, used } if used > 20_000),
        "{err:?}"
    );
    assert_eq!(err.kind(), ErrKind::ResourceExhausted);
    assert!(!e.s.in_transaction(), "txn rollback ho jaani chahiye");
    assert!(matches!(
        e.run("kw_commit").unwrap_err(),
        ExecError::NoTransaction
    ));
    assert_eq!(e.count("kw_get id kw_from t"), 0);
    assert_eq!(e.acc.usage().get(Component::TxnBuffers), 0);
}

// Seema chhote-chhote statements ke jod par bhi lagti hai, aur auto-commit par bhi.
#[test]
fn many_small_statements_and_autocommit_hit_the_same_limit() {
    let mut e = env(0);
    e.table();
    e.s.limits = limits(None, Some(20_000));
    e.ok("kw_begin");
    let mut failed = None;
    for i in 0..200 {
        let q = e.put(i..i + 1);
        if let Err(err) = e.run(&q) {
            failed = Some((i, err));
            break;
        }
    }
    let (at, err) = failed.expect("seema lagni chahiye thi");
    assert!(at > 10, "pehle kuch statements chalne chahiye the: {at}");
    assert!(matches!(err, ExecError::TxnTooLarge { .. }), "{err:?}");
    // Auto-commit: ek hi bada insert.
    let big = e.put(0..300);
    assert!(matches!(
        e.run(&big).unwrap_err(),
        ExecError::TxnTooLarge { .. }
    ));
    assert_eq!(e.count("kw_get id kw_from t"), 0);
    // Seema ke andar wala chalta hai.
    let ok = e.put(0..20);
    e.ok(&ok);
    assert_eq!(e.count("kw_get id kw_from t"), 20);
}

// Ek hi key baar-baar likhne se write set nahi badhta (overwrite do baar nahi gina jaata).
#[test]
fn rewriting_the_same_key_does_not_add_up() {
    let mut e = env(0);
    e.s.limits = limits(None, Some(2_000));
    e.ok("kw_begin");
    for _ in 0..500 {
        e.ok("kw_kvput 'k' 'value-value-value'");
    }
    assert!(e.acc.usage().get(Component::TxnBuffers) < 200);
    e.ok("kw_commit");
}

#[test]
fn work_mem_limits_result_buffers_and_leaves_data_alone() {
    let mut e = env(0);
    e.table();
    let q = e.put(0..500);
    e.ok(&q);
    e.s.limits = limits(Some(20_000), None);
    let err = e.run("kw_get kw_all kw_from t").unwrap_err();
    assert!(
        matches!(&err, ExecError::WorkMemExceeded(o) if o.limit == 20_000),
        "{err:?}"
    );
    assert_eq!(err.kind(), ErrKind::ResourceExhausted);
    // Limit wala chhota nateeja chalta hai.
    assert_eq!(e.count("kw_get id kw_from t kw_cap 10"), 10);
    // Remove/Modify ko bhi poori rows chahiye: fail ho to kuch na badle.
    assert!(matches!(
        e.run("kw_del kw_from t kw_when id > -1").unwrap_err(),
        ExecError::WorkMemExceeded(_)
    ));
    assert!(matches!(
        e.run("kw_chg t kw_set v == 99 kw_when id > -1")
            .unwrap_err(),
        ExecError::WorkMemExceeded(_)
    ));
    assert_eq!(e.acc.usage().get(Component::QueryBuffers), 0);
    e.s.limits = Default::default();
    assert_eq!(e.count("kw_get id kw_from t"), 500);
    assert_eq!(e.count("kw_get id kw_from t kw_when v == 99"), 0);
}

// Hybrid query (filter + nearest): candidates aur unka sort work_mem mein.
#[test]
fn work_mem_limits_hybrid_candidates() {
    let mut e = env(0);
    e.ok("kw_make kw_tbl d ( id t_int, v t_int, e t_vec(4) ) kw_key ( id )");
    e.ok("kw_make kw_idx d.v");
    let rows: Vec<String> = (0..600)
        .map(|i| format!("({i},{},[{i}, 1, 0, 0])", i % 2))
        .collect();
    e.ok(&format!("kw_put d ( id, v, e ) kw_rows {}", rows.join(",")));
    let q = "kw_near 3 kw_in d.e kw_to [1,1,0,0] kw_when v == 1";
    assert_eq!(e.count(q), 3);
    e.s.limits = limits(Some(8_000), None);
    let err = e.run(q).unwrap_err();
    assert!(matches!(err, ExecError::WorkMemExceeded(_)), "{err:?}");
    e.s.limits = limits(Some(1 << 20), None);
    assert_eq!(e.count(q), 3);
}

// Cursor page par bhi seema; fail hua page cursor ko aage nahi badhata.
#[test]
fn work_mem_limits_a_cursor_page() {
    let mut e = env(0);
    e.table();
    let q = e.put(0..100);
    e.ok(&q);
    e.s.limits = limits(Some(5_000), None);
    let op = e.lang.parse("kw_get id, pad kw_from t").unwrap();
    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
    assert!(matches!(
        e.ex.fetch_more(&mut c, 100).unwrap_err(),
        ExecError::WorkMemExceeded(_)
    ));
    let (rows, _) = e.ex.fetch_more(&mut c, 5).unwrap();
    assert_eq!(rows[0][0], Datum::Int(0));
    assert_eq!(rows.len(), 5);
}

// Total = saare hisson ka jod, aur har hissa apne asli source ke barabar.
#[test]
fn accountant_total_is_the_sum_of_every_component() {
    let mut e = env(0);
    e.table();
    e.ok("kw_make kw_tbl d ( id t_int, e t_vec(8) ) kw_key ( id )");
    e.ok("kw_make kw_ann d.e");
    let q = e.put(0..300);
    e.ok(&q);
    e.db.manager().engine().inner().flush().unwrap();
    let rows: Vec<String> = (0..50)
        .map(|i| format!("({i},[{i},1,0,0,0,0,0,0])"))
        .collect();
    e.ok(&format!("kw_put d ( id, e ) kw_rows {}", rows.join(",")));
    assert_eq!(e.count("kw_near 3 kw_in d.e kw_to [1,1,0,0,0,0,0,0]"), 3);
    e.db.wait_ann_indexed();
    // Cache bharne ke liye padho.
    assert_eq!(e.count("kw_get id kw_from t"), 300);
    // Ek khuli txn: TxnBuffers mein kuch.
    e.ok("kw_begin");
    let q = e.put(1000..1010);
    e.ok(&q);
    let u = e.ex.memory_usage();
    let s = e.db.manager().engine().inner().memory_usage();
    assert_eq!(u.get(Component::BlockCache), s.block_cache);
    assert_eq!(u.get(Component::Memtables), s.memtables);
    assert_eq!(u.get(Component::TableMeta), s.table_meta);
    assert_eq!(u.get(Component::Hnsw), e.db.ann_memory_bytes());
    for c in Component::ALL {
        if c != Component::QueryBuffers {
            assert!(u.get(c) > 0, "{} khaali: {u}", c.name());
        }
    }
    assert_eq!(
        u.total(),
        Component::ALL.iter().map(|&c| u.get(c)).sum::<usize>()
    );
    // Stats statement wahi numbers deta hai.
    let QueryResult::Rows { cols, rows } = e.ok("kw_memstats") else {
        panic!("rows chahiye");
    };
    assert_eq!(cols, ["component", "bytes"]);
    let value = |name: &str| {
        rows.iter()
            .find(|r| r[0] == Datum::Text(name.into()))
            .map(|r| r[1].clone())
            .unwrap_or_else(|| panic!("{name} row nahi"))
    };
    for c in Component::ALL {
        assert_eq!(value(c.name()), Datum::Int(u.get(c) as i64), "{}", c.name());
    }
    assert_eq!(value("total"), Datum::Int(u.total() as i64));
    // Rollback: txn buffer wapas.
    e.ok("kw_rollback");
    assert_eq!(e.acc.usage().get(Component::TxnBuffers), 0);
    // Commit aur session abort bhi chhodte hain.
    for end in ["kw_commit", "abort", "drop"] {
        e.ok("kw_begin");
        e.ok("kw_kvput 'a' 'b'");
        assert!(e.acc.usage().get(Component::TxnBuffers) > 0, "{end}");
        match end {
            "abort" => e.s.abort_transaction(),
            "drop" => e.s = Session::new(),
            _ => {
                e.ok("kw_commit");
            }
        }
        assert_eq!(e.acc.usage().get(Component::TxnBuffers), 0, "{end}");
    }
}

// Budget ke paas pehle block cache chhota hota hai; dabav hatne par wapas; cache ke bina bhi zyada ho to `Some`.
#[test]
fn pressure_shrinks_the_block_cache_first_and_restores_it() {
    let mut e = env(0);
    e.table();
    let q = e.put(0..2000);
    e.ok(&q);
    let engine = Arc::clone(e.db.manager().engine());
    let db = engine.inner();
    db.flush().unwrap();
    assert_eq!(e.count("kw_get id kw_from t"), 2000);
    let full_capacity = db.block_cache_capacity();
    let cached = db.memory_usage().block_cache;
    assert!(cached > 100_000, "cache bhara hona chahiye: {cached}");
    let others = e.ex.memory_usage().total() - cached;
    // Ye executors cache ghatane se PEHLE bane: dono asli capacity yaad rakhte hain.
    let with_budget = |budget| {
        Executor::new(Arc::clone(&e.db)).with_memory(Arc::new(MemoryAccountant::new(budget)))
    };
    let tight = with_budget((others + cached / 2) / 8 * 10);
    let roomy = with_budget(1 << 30);
    let hopeless = with_budget(others / 2);
    assert_eq!(tight.memory_pressure(), None, "cache ghata kar bach jaana");
    assert!(db.memory_usage().block_cache < cached);
    assert!(db.block_cache_capacity() < full_capacity);
    assert_eq!(roomy.memory_pressure(), None);
    assert_eq!(db.block_cache_capacity(), full_capacity);
    assert!(hopeless.memory_pressure().is_some());
    assert_eq!(db.block_cache_capacity(), 0);
    // Budget 0 = kabhi dabav nahi.
    assert_eq!(e.ex.memory_pressure(), None);
}

// Vector wali txn: index log commit par judta hai. Wahan seema paar ho to bhi saaf `TxnTooLarge`, kuch nahi likha.
#[test]
fn limit_hit_while_appending_the_index_log_at_commit_is_also_too_large() {
    let mut e = env(0);
    e.ok("kw_make kw_tbl d ( id t_int, e t_vec(64) ) kw_key ( id )");
    let v = vec!["1"; 64].join(",");
    let insert = format!("kw_put d ( id, e ) kw_rows (1,[{v}]), (2,[{v}])");
    // Pehle naapo ki statements ke baad write set kitna hai.
    e.ok("kw_begin");
    e.ok(&insert);
    let bytes = e.acc.usage().get(Component::TxnBuffers);
    e.ok("kw_rollback");
    // Seema bas thodi upar: statement chalta hai, commit ka log nahi samata.
    e.s.limits = limits(None, Some(bytes + 16));
    e.ok("kw_begin");
    e.ok(&insert);
    let err = e.run("kw_commit").unwrap_err();
    assert!(matches!(err, ExecError::TxnTooLarge { .. }), "{err:?}");
    assert!(!e.s.in_transaction());
    assert_eq!(e.count("kw_get id kw_from d"), 0);
    assert_eq!(e.acc.usage().get(Component::TxnBuffers), 0);
}
