//! Day 41: merge operators aur conflict mode, poore text -> parse -> execute raaste se (test language ke words).

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{ErrKind, ExecError, Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::{Db, DbOptions, Engine, MvccDb, SyncMode};
use wisedb_txn::TxnManager;

const LANG: &str = include_str!("../../../lang/test.lang.toml");

// Ek khula database: kai sessions/threads ise share karte hain.
struct Env {
    mgr: Arc<TxnManager>,
    lang: Language,
    ex: Executor,
}

impl Env {
    // `memtable` chhota rakhne se flush/compaction jaldi hote hain.
    fn open(dir: &TempDir, memtable: usize) -> Self {
        let options = DbOptions {
            memtable_size_limit: memtable,
            sync_mode: SyncMode::OsDecides,
            ..DbOptions::default()
        };
        let db = Db::open_with_options(dir.path(), options).unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
        Self {
            lang: Language::from_toml(LANG).unwrap(),
            ex: Executor::new(ModelDb::new(Arc::clone(&mgr))),
            mgr,
        }
    }

    fn run(&self, s: &mut Session, text: &str) -> Result<QueryResult, ExecError> {
        self.ex.execute(s, self.lang.parse(text).unwrap())
    }

    fn ok(&self, s: &mut Session, text: &str) -> QueryResult {
        self.run(s, text)
            .unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }

    // Auto-commit statement.
    fn auto(&self, text: &str) -> QueryResult {
        self.ok(&mut Session::new(), text)
    }

    // `likes` table, ek row (id=1, n=0).
    fn counter(dir: &TempDir) -> Self {
        let env = Self::open(dir, 4 << 20);
        env.auto("kw_make kw_tbl t ( id t_int, n t_int, tags t_json kw_maybe, s t_text kw_maybe ) kw_key ( id )");
        env.auto("kw_put t ( id, n ) kw_rows (1, 0)");
        env
    }

    // Row 1 ka ek column.
    fn read(&self, s: &mut Session, col: &str) -> Datum {
        match self.ok(s, &format!("kw_get {col} kw_from t kw_when id == 1")) {
            QueryResult::Rows { rows, .. } => rows[0][0].clone(),
            other => panic!("{other:?}"),
        }
    }

    fn n(&self) -> Datum {
        self.read(&mut Session::new(), "n")
    }

    fn conflicts(&self) -> u64 {
        self.mgr.stats().conflicts
    }
}

const ADD1: &str = "kw_chg t kw_set n kw_add 1 kw_when id == 1";

fn is_conflict(r: Result<QueryResult, ExecError>) -> bool {
    matches!(r, Err(e) if e.kind() == ErrKind::Conflict)
}

// 64 threads x 1000 increments ek hi key par: ek bhi conflict nahi, jod bilkul 64000.
#[test]
fn concurrent_increments_never_conflict_and_sum_exactly() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    std::thread::scope(|scope| {
        for _ in 0..64 {
            scope.spawn(|| {
                let mut s = Session::new();
                for _ in 0..1000 {
                    env.ok(&mut s, ADD1);
                }
            });
        }
    });
    assert_eq!(env.conflicts(), 0);
    assert_eq!(env.n(), Datum::Int(64_000));
}

// Saare operators, set-append unique, aur khula txn apne pending merges padhta hai.
#[test]
fn every_operator_and_read_your_own_merges() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    env.auto("kw_chg t kw_set n kw_max 10, s kw_min 'm' kw_when id == 1");
    env.auto("kw_chg t kw_set n kw_max 3 kw_when id == 1");
    assert_eq!(env.n(), Datum::Int(10));
    env.auto("kw_chg t kw_set n kw_min 4, s kw_min 'z' kw_when id == 1");
    let mut s = Session::new();
    assert_eq!(env.read(&mut s, "n"), Datum::Int(4));
    assert_eq!(env.read(&mut s, "s"), Datum::Text("m".into()));
    for tag in [7, 8, 7] {
        env.auto(&format!(
            "kw_chg t kw_set tags kw_push {tag} kw_when id == 1"
        ));
    }
    assert_eq!(
        env.read(&mut s, "tags"),
        Datum::Json(serde_json::json!([7, 8]))
    );
    env.ok(&mut s, "kw_begin");
    env.ok(&mut s, ADD1);
    env.ok(&mut s, ADD1);
    assert_eq!(env.read(&mut s, "n"), Datum::Int(6));
    // Scan bhi pending merge dikhata hai.
    match env.ok(&mut s, "kw_get n kw_from t") {
        QueryResult::Rows { rows, .. } => assert_eq!(rows, vec![vec![Datum::Int(6)]]),
        other => panic!("{other:?}"),
    }
    env.ok(&mut s, "kw_commit");
    assert_eq!(env.n(), Datum::Int(6));
}

// Txn ne row padhi phir merge likha: beech mein koi aur badle to conflict. Na padhi ho to conflict nahi.
#[test]
fn read_before_merge_is_conflict_checked_blind_merge_is_not() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    // Blind: do khule txns, dono commit.
    let (mut a, mut b) = (Session::new(), Session::new());
    env.ok(&mut a, "kw_begin");
    env.ok(&mut b, "kw_begin");
    env.ok(&mut a, ADD1);
    env.ok(&mut b, ADD1);
    env.ok(&mut a, "kw_commit");
    env.ok(&mut b, "kw_commit");
    assert_eq!(env.n(), Datum::Int(2));
    // Padha (point get), phir merge.
    env.ok(&mut a, "kw_begin");
    env.read(&mut a, "n");
    env.ok(&mut a, ADD1);
    env.auto(ADD1);
    assert!(is_conflict(env.run(&mut a, "kw_commit")));
    // Padha (poora scan), phir merge.
    env.ok(&mut a, "kw_begin");
    env.ok(&mut a, "kw_get kw_all kw_from t");
    env.ok(&mut a, ADD1);
    env.auto(ADD1);
    assert!(is_conflict(env.run(&mut a, "kw_commit")));
    // Filter value par nirbhar: merge khud ek read hai.
    env.ok(&mut a, "kw_begin");
    env.ok(
        &mut a,
        "kw_chg t kw_set n kw_add 100 kw_when id == 1 kw_and n < 50",
    );
    env.auto(ADD1);
    assert!(is_conflict(env.run(&mut a, "kw_commit")));
    assert_eq!(env.n(), Datum::Int(5));
}

// Aam write merge se takrata hai (warna lost update); merge aam write ke upar lagta hai.
#[test]
fn normal_writes_still_conflict_with_merges() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    let mut a = Session::new();
    env.ok(&mut a, "kw_begin");
    env.ok(&mut a, "kw_chg t kw_set n == 100 kw_when id == 1");
    env.auto(ADD1);
    assert!(is_conflict(env.run(&mut a, "kw_commit")));
    // Ulta order: merge baad mein commit ho to naye set ke upar lagta hai.
    env.ok(&mut a, "kw_begin");
    env.ok(&mut a, ADD1);
    env.auto("kw_chg t kw_set n == 100 kw_when id == 1");
    env.ok(&mut a, "kw_commit");
    assert_eq!(env.n(), Datum::Int(101));
    // Row delete ho chuki: merge usse wapas zinda nahi karta.
    env.ok(&mut a, "kw_begin");
    env.ok(&mut a, ADD1);
    env.auto("kw_del kw_from t kw_when id == 1");
    env.ok(&mut a, "kw_commit");
    match env.auto("kw_get kw_all kw_from t") {
        QueryResult::Rows { rows, .. } => assert!(rows.is_empty(), "{rows:?}"),
        other => panic!("{other:?}"),
    }
}

// Purana snapshot purana jod dekhta hai; flush + compaction ke baad value wahi; restart (WAL replay + SSTables) ke
// baad bhi.
#[test]
fn snapshot_compaction_and_restart_keep_the_sum() {
    let dir = TempDir::new().unwrap();
    let env = Env::open(&dir, 1024);
    env.auto("kw_make kw_tbl t ( id t_int, n t_int ) kw_key ( id )");
    env.auto("kw_put t ( id, n ) kw_rows (1, 0)");
    for _ in 0..20 {
        env.auto(ADD1);
    }
    let mut old = Session::new();
    env.ok(&mut old, "kw_begin");
    assert_eq!(env.read(&mut old, "n"), Datum::Int(20));
    for _ in 0..500 {
        env.auto(ADD1);
    }
    let db = env.mgr.engine().inner();
    db.flush().unwrap();
    db.compact_all().unwrap();
    assert_eq!(env.read(&mut old, "n"), Datum::Int(20));
    assert_eq!(env.n(), Datum::Int(520));
    env.ok(&mut old, "kw_rollback");
    // Watermark ab aage: poori chain fold ho sakti hai.
    env.auto(ADD1);
    db.flush().unwrap();
    db.compact_all().unwrap();
    assert_eq!(env.n(), Datum::Int(521));
    for _ in 0..3 {
        env.auto(ADD1);
    }
    drop(env);
    let env = Env::open(&dir, 1024);
    assert_eq!(env.n(), Datum::Int(524));
    env.auto(ADD1);
    assert_eq!(env.n(), Datum::Int(525));
    assert!(env.mgr.engine().inner().get(b"nahi").unwrap().is_none());
}

// Galat type, key column, indexed column, non-array: write time par saaf error.
#[test]
fn bad_merges_are_rejected_at_write_time() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    let mut s = Session::new();
    for bad in [
        "kw_chg t kw_set s kw_add 1 kw_when id == 1",
        "kw_chg t kw_set n kw_add 'x' kw_when id == 1",
        "kw_chg t kw_set n kw_push 1 kw_when id == 1",
        "kw_chg t kw_set tags kw_max 1 kw_when id == 1",
        "kw_chg t kw_set id kw_add 1 kw_when id == 1",
        "kw_chg t kw_set n kw_add kw_nil kw_when id == 1",
    ] {
        assert!(env.run(&mut s, bad).is_err(), "{bad}");
    }
    env.auto("kw_chg t kw_set tags == '{\"a\":1}' kw_when id == 1");
    let e = env
        .run(&mut s, "kw_chg t kw_set tags kw_push 1 kw_when id == 1")
        .unwrap_err();
    assert!(e.to_string().contains("array"), "{e}");
    env.auto("kw_make kw_idx t . n");
    let e = env.run(&mut s, ADD1).unwrap_err();
    assert!(e.to_string().contains("indexed"), "{e}");
}

// Seedha set + merge ek saath: read-modify-write (conflict check ke saath), nateeja sahi.
#[test]
fn mixed_set_and_merge_is_applied_and_checked() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    let mut a = Session::new();
    env.ok(&mut a, "kw_begin");
    env.ok(
        &mut a,
        "kw_chg t kw_set n kw_add 5, s == 'hi' kw_when id == 1",
    );
    env.auto(ADD1);
    assert!(is_conflict(env.run(&mut a, "kw_commit")));
    env.auto("kw_chg t kw_set n kw_add 5, s == 'hi' kw_when id == 1");
    assert_eq!(env.n(), Datum::Int(6));
}

// Wide-column: merge fallback read-modify-write.
#[test]
fn wide_column_merge_falls_back_to_read_modify_write() {
    let dir = TempDir::new().unwrap();
    let env = Env::open(&dir, 4 << 20);
    env.auto("kw_make kw_wide w ( p t_int, c t_int, n t_int ) kw_part ( p ) kw_clust ( c )");
    env.auto("kw_put w ( p, c, n ) kw_rows (1, 1, 10)");
    env.auto("kw_chg w kw_set n kw_add 5 kw_when p == 1 kw_and c == 1");
    match env.auto("kw_get n kw_from w kw_when p == 1") {
        QueryResult::Rows { rows, .. } => assert_eq!(rows, vec![vec![Datum::Int(15)]]),
        other => panic!("{other:?}"),
    }
}

// Last-writer-wins table: write-write conflict nahi; index ke saath mana; wapas strict ho sakta hai.
#[test]
fn last_writer_wins_tables_skip_the_conflict_check() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    env.auto("kw_mode t md_lww");
    let (mut a, mut b) = (Session::new(), Session::new());
    env.ok(&mut a, "kw_begin");
    env.ok(&mut b, "kw_begin");
    env.ok(&mut a, "kw_chg t kw_set n == 1 kw_when id == 1");
    env.ok(&mut b, "kw_chg t kw_set n == 2 kw_when id == 1");
    env.ok(&mut a, "kw_commit");
    env.ok(&mut b, "kw_commit");
    assert_eq!(env.n(), Datum::Int(2));
    assert!(env.run(&mut a, "kw_make kw_idx t . n").is_err());
    env.auto("kw_mode t md_strict");
    env.auto("kw_make kw_idx t . n");
    assert!(env.run(&mut a, "kw_mode t md_lww").is_err());
    env.ok(&mut a, "kw_begin");
    env.ok(&mut b, "kw_begin");
    env.ok(&mut a, "kw_chg t kw_set s == 'a' kw_when id == 1");
    env.ok(&mut b, "kw_chg t kw_set s == 'b' kw_when id == 1");
    env.ok(&mut a, "kw_commit");
    assert!(is_conflict(env.run(&mut b, "kw_commit")));
}

// Conflict report: table ka kul aur sabse garam row.
#[test]
fn conflict_report_names_the_table_and_hot_row() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    let mut a = Session::new();
    for _ in 0..3 {
        env.ok(&mut a, "kw_begin");
        env.ok(&mut a, "kw_chg t kw_set n == 1 kw_when id == 1");
        env.auto("kw_chg t kw_set n == 2 kw_when id == 1");
        assert!(is_conflict(env.run(&mut a, "kw_commit")));
    }
    match env.auto("kw_conflicts") {
        QueryResult::Rows { rows, .. } => {
            let text = |s: &str| Datum::Text(s.into());
            assert_eq!(rows[0], vec![text("t"), Datum::Null, Datum::Int(3)]);
            assert_eq!(rows[1], vec![text("t"), text("[Int(1)]"), Datum::Int(3)]);
        }
        other => panic!("{other:?}"),
    }
}

// Parser: sirf `=` wala statement purana `Modify`; merge wala `Merge`; operators na hon to language phir bhi load ho.
#[test]
fn merge_syntax_maps_to_the_right_op() {
    use wisedb_lang::Op;
    use wisedb_model::MergeKind;
    let lang = Language::from_toml(LANG).unwrap();
    assert!(matches!(
        lang.parse("kw_chg t kw_set v == 1 kw_when id == 1")
            .unwrap(),
        Op::Modify { .. }
    ));
    match lang
        .parse("kw_chg t kw_set a kw_add 1, b == 2, c kw_push 'x' kw_when id == 1")
        .unwrap()
    {
        Op::Merge { set, .. } => {
            let kinds: Vec<_> = set.iter().map(|(_, k, _)| *k).collect();
            assert_eq!(
                kinds,
                vec![Some(MergeKind::AddInt), None, Some(MergeKind::SetAppend)]
            );
        }
        other => panic!("{other:?}"),
    }
    let without: String = LANG
        .lines()
        .filter(|l| {
            !["add = ", "max = ", "min = ", "append = "]
                .iter()
                .any(|p| l.starts_with(p))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let lang = Language::from_toml(&without).unwrap();
    assert!(lang
        .parse("kw_chg t kw_set a kw_add 1 kw_when id == 1")
        .is_err());
}

// Day 41 + Day 52 ka jod: composite index ke DOOSRE column par merge bhi mana (warna index baasi reh jaata).
#[test]
fn merge_on_a_later_column_of_a_composite_index_is_refused() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    env.auto("kw_make kw_tbl ci ( id t_int, a t_int, b t_int ) kw_key ( id )");
    env.auto("kw_make kw_idx ci . a , b");
    env.auto("kw_put ci ( id, a, b ) kw_rows (1, 1, 1)");
    let mut s = Session::new();
    assert!(env
        .run(&mut s, "kw_chg ci kw_set b kw_add 1 kw_when id == 1")
        .is_err());
}
