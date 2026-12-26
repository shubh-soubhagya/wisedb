//! Executor ke end-to-end tests: text (test language) -> parse -> execute -> nateeja. Saare 14 `Op` yahan chalte hain.

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{ExecError, Executor, QueryResult, Session};
use wisedb_lang::{Consistency, Language};
use wisedb_model::{Datum, Metric, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    lang: Language,
    ex: Executor,
    s: Session,
}

fn env() -> Env {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let ex = Executor::new(ModelDb::new(mgr)).with_default_metric(Metric::L2);
    Env {
        _dir: dir,
        lang,
        ex,
        s: Session::new(),
    }
}

impl Env {
    fn run(&mut self, text: &str) -> Result<QueryResult, ExecError> {
        let op = self.lang.parse(text).unwrap();
        self.ex.execute(&mut self.s, op)
    }
    fn ok(&mut self, text: &str) -> QueryResult {
        self.run(text)
            .unwrap_or_else(|e| panic!("`{text}` fail: {e}"))
    }
    fn rows(&mut self, text: &str) -> Vec<Vec<Datum>> {
        match self.ok(text) {
            QueryResult::Rows { rows, .. } => rows,
            other => panic!("Rows chahiye the, mila {other:?}"),
        }
    }
}

fn i(n: i64) -> Datum {
    Datum::Int(n)
}
fn t(s: &str) -> Datum {
    Datum::Text(s.into())
}

fn users(e: &mut Env) {
    e.ok("kw_make kw_tbl users ( id t_int, name t_text, age t_int kw_maybe, city t_text kw_maybe ) kw_key ( id )");
    e.ok("kw_put users ( id, name, age, city ) kw_rows (1,'ann',30,'pune'), (2,'bob',20,'delhi'), (3,'cat',40,'pune'), (4,'dan',kw_nil,'goa')");
}

#[test]
fn relational_crud_filter_limit_projection() {
    let mut e = env();
    users(&mut e);
    assert_eq!(e.rows("kw_get kw_all kw_from users").len(), 4);
    // pk equality
    assert_eq!(
        e.rows("kw_get name kw_from users kw_when id == 2"),
        vec![vec![t("bob")]]
    );
    // range + and/or/not; Null wali row (dan) age > 25 mein nahi aati
    assert_eq!(
        e.rows("kw_get id kw_from users kw_when age > 25 kw_and city == 'pune'"),
        vec![vec![i(1)], vec![i(3)]]
    );
    assert_eq!(
        e.rows("kw_get id kw_from users kw_when kw_not ( age > 25 kw_or city == 'goa' )"),
        vec![vec![i(2)]]
    );
    assert_eq!(e.rows("kw_get id kw_from users kw_cap 2").len(), 2);
    // Null equality
    assert_eq!(
        e.rows("kw_get id kw_from users kw_when age == kw_nil"),
        vec![vec![i(4)]]
    );
    // modify + remove
    assert_eq!(
        e.ok("kw_chg users kw_set age == 99 kw_when city == 'pune'"),
        QueryResult::Affected(2)
    );
    assert_eq!(e.rows("kw_get id kw_from users kw_when age == 99").len(), 2);
    assert_eq!(
        e.ok("kw_del kw_from users kw_when id < 3"),
        QueryResult::Affected(2)
    );
    assert_eq!(e.rows("kw_get kw_all kw_from users").len(), 2);
}

#[test]
fn secondary_index_is_used_and_maintained() {
    let mut e = env();
    users(&mut e);
    e.ok("kw_make kw_idx users.city");
    assert_eq!(
        e.rows("kw_get id kw_from users kw_when city == 'pune'"),
        vec![vec![i(1)], vec![i(3)]]
    );
    // index modify ke baad bhi sahi
    e.ok("kw_chg users kw_set city == 'goa' kw_when id == 1");
    assert_eq!(
        e.rows("kw_get id kw_from users kw_when city == 'pune'"),
        vec![vec![i(3)]]
    );
    assert_eq!(
        e.rows("kw_get id kw_from users kw_when city == 'goa'")
            .len(),
        2
    );
}

#[test]
fn errors_are_reported() {
    let mut e = env();
    users(&mut e);
    assert!(matches!(
        e.run("kw_get kw_all kw_from nope"),
        Err(ExecError::NoSuchTable(_))
    ));
    assert!(matches!(
        e.run("kw_get zzz kw_from users"),
        Err(ExecError::NoSuchColumn { .. })
    ));
    assert!(matches!(
        e.run("kw_get id kw_from users kw_when zzz == 1"),
        Err(ExecError::NoSuchColumn { .. })
    ));
    // type mismatch: age Int hai, text se compare
    assert!(matches!(
        e.run("kw_get id kw_from users kw_when age == 'x'"),
        Err(ExecError::BadValue(_))
    ));
    // duplicate pk
    assert!(matches!(
        e.run("kw_put users ( id, name ) kw_rows (1, 'x')"),
        Err(ExecError::Model(_))
    ));
    // name non-nullable, diya nahi
    assert!(e.run("kw_put users ( id ) kw_rows (9)").is_err());
    // key column badalna mana
    assert!(matches!(
        e.run("kw_chg users kw_set id == 7 kw_when id == 1"),
        Err(ExecError::BadValue(_))
    ));
    assert!(e.run("kw_put users ( id, id ) kw_rows (1, 2)").is_err());
    assert!(matches!(
        e.run("kw_make kw_tbl users ( id t_int ) kw_key ( id )"),
        Err(ExecError::Model(_))
    ));
    assert!(matches!(
        e.run("kw_drop kw_tbl nope"),
        Err(ExecError::NoSuchTable(_))
    ));
    // Int -> Float promotion kaam karta hai
    e.ok("kw_make kw_tbl f ( id t_int, x t_float ) kw_key ( id )");
    e.ok("kw_put f ( id, x ) kw_rows (1, 2)");
    assert_eq!(
        e.rows("kw_get x kw_from f kw_when x == 2"),
        vec![vec![Datum::Float(2.0)]]
    );
}

#[test]
fn wide_column_partition_reads() {
    let mut e = env();
    e.ok("kw_make kw_wide ev ( d t_text, ts t_int, v t_float kw_maybe, tag t_text kw_maybe ) kw_part ( d ) kw_clust ( ts )");
    e.ok("kw_put ev ( d, ts, v ) kw_rows ('a',3,3.5), ('a',1,1.5), ('a',2,2.5), ('b',1,9.0)");
    let r = e.rows("kw_get ts, v kw_from ev kw_when d == 'a'");
    assert_eq!(
        r.iter().map(|x| x[0].clone()).collect::<Vec<_>>(),
        vec![i(1), i(2), i(3)]
    ); // clustering order
    assert_eq!(
        e.rows("kw_get ts kw_from ev kw_when d == 'a' kw_and ts > 1 kw_cap 1"),
        vec![vec![i(2)]]
    );
    // partition ke bina full scan nahi
    assert!(matches!(
        e.run("kw_get kw_all kw_from ev"),
        Err(ExecError::Unsupported(_))
    ));
    e.ok("kw_chg ev kw_set tag == 'x' kw_when d == 'a' kw_and ts == 2");
    assert_eq!(
        e.rows("kw_get tag kw_from ev kw_when d == 'a' kw_and ts == 2"),
        vec![vec![t("x")]]
    );
    assert_eq!(
        e.ok("kw_del kw_from ev kw_when d == 'a' kw_and ts < 3"),
        QueryResult::Affected(2)
    );
    assert_eq!(
        e.rows("kw_get ts kw_from ev kw_when d == 'a'"),
        vec![vec![i(3)]]
    );
}

#[test]
fn documents() {
    let mut e = env();
    e.ok("kw_make kw_doc posts");
    e.ok(r#"kw_put posts ( id, doc ) kw_rows (1, '{"title":"hi","n":5}'), (2, '{"title":"yo","n":9}')"#);
    assert_eq!(e.rows("kw_get kw_all kw_from posts").len(), 2);
    assert_eq!(
        e.rows("kw_get id, title kw_from posts kw_when n > 6"),
        vec![vec![i(2), t("yo")]]
    );
    assert_eq!(e.rows("kw_get id kw_from posts kw_when id == 1").len(), 1);
    // kisi doc mein jo field nahi, wo match nahi (error nahi)
    assert!(e
        .rows("kw_get id kw_from posts kw_when zzz == 1")
        .is_empty());
    assert!(e
        .run("kw_put posts ( id, doc ) kw_rows (3, 'nahi json')")
        .is_err());
    // Day 54: document modify ab partial update hai (baaki fields waise hi)
    e.ok("kw_chg posts kw_set n == 1 kw_when id == 1");
    assert_eq!(
        e.rows("kw_get title, n kw_from posts kw_when id == 1"),
        vec![vec![t("hi"), i(1)]]
    );
    assert_eq!(
        e.ok("kw_del kw_from posts kw_when n < 6"),
        QueryResult::Affected(1)
    );
    assert_eq!(e.rows("kw_get kw_all kw_from posts").len(), 1);
}

fn items(e: &mut Env) {
    e.ok("kw_make kw_tbl items ( id t_int, cat t_text, emb t_vec(2) ) kw_key ( id )");
    e.ok("kw_make kw_idx items.cat");
    // 40 points line par: id n -> (n, 0); cat = even/odd
    let rows: Vec<String> = (0..40)
        .map(|n| {
            format!(
                "({n}, '{}', [{n}, 0])",
                if n % 2 == 0 { "even" } else { "odd" }
            )
        })
        .collect();
    e.ok(&format!(
        "kw_put items ( id, cat, emb ) kw_rows {}",
        rows.join(", ")
    ));
}

fn ids(r: QueryResult) -> Vec<i64> {
    match r {
        QueryResult::Scored { rows, .. } => rows
            .iter()
            .map(|(row, _)| match row[0] {
                Datum::Int(n) => n,
                _ => panic!(),
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn nearest_exact_ann_and_hybrid_agree() {
    let mut e = env();
    items(&mut e);
    let exact = ids(e.ok("kw_near 3 kw_in items.emb kw_to [10.2, 0]"));
    assert_eq!(exact, vec![10, 11, 9]);
    let exact_f = ids(e.ok("kw_near 3 kw_in items.emb kw_to [10.2, 0] kw_when cat == 'odd'"));
    assert_eq!(exact_f, vec![11, 9, 13]);
    let exact_expr =
        ids(e.ok("kw_near 2 kw_in items.emb kw_to [10.2, 0] kw_when id > 20 kw_and cat == 'even'"));
    assert_eq!(exact_expr, vec![22, 24]);
    // ANN chalu karo: nateeje wahi (chhota data, ef bada)
    e.ok("kw_make kw_ann items.emb kw_m 16 kw_ef 100");
    assert_eq!(
        ids(e.ok("kw_near 3 kw_in items.emb kw_to [10.2, 0]")),
        exact
    );
    assert_eq!(
        ids(e.ok("kw_near 3 kw_in items.emb kw_to [10.2, 0] kw_when cat == 'odd'")),
        exact_f
    );
    assert_eq!(
        ids(e.ok("kw_near 2 kw_in items.emb kw_to [10.2, 0] kw_when id > 20 kw_and cat == 'even'")),
        exact_expr
    );
    // galat dim
    assert!(e.run("kw_near 1 kw_in items.emb kw_to [1, 2, 3]").is_err());
    assert!(matches!(
        e.run("kw_near 1 kw_in items.cat kw_to [1, 2]"),
        Err(ExecError::BadValue(_))
    ));
}

#[test]
fn transactions_commit_rollback_and_auto_commit() {
    let mut e = env();
    users(&mut e);
    e.ok("kw_begin");
    assert!(e.s.in_transaction());
    assert!(matches!(e.run("kw_begin"), Err(ExecError::TransactionOpen)));
    e.ok("kw_put users ( id, name ) kw_rows (10, 'tx')");
    // apni uncommitted write dikhti hai
    assert_eq!(e.rows("kw_get id kw_from users kw_when id == 10").len(), 1);
    e.ok("kw_rollback");
    assert!(e
        .rows("kw_get id kw_from users kw_when id == 10")
        .is_empty());
    e.ok("kw_begin");
    e.ok("kw_put users ( id, name ) kw_rows (11, 'tx')");
    e.ok("kw_commit");
    assert_eq!(e.rows("kw_get id kw_from users kw_when id == 11").len(), 1);
    assert!(matches!(e.run("kw_commit"), Err(ExecError::NoTransaction)));
    assert!(matches!(
        e.run("kw_rollback"),
        Err(ExecError::NoTransaction)
    ));
    // auto-commit: fail hone par kuch nahi likha
    assert!(e
        .run("kw_put users ( id, name ) kw_rows (20, 'a'), (1, 'dup')")
        .is_err());
    assert!(e
        .rows("kw_get id kw_from users kw_when id == 20")
        .is_empty());
}

#[test]
fn conflicting_sessions_first_committer_wins() {
    let mut e = env();
    users(&mut e);
    let mut s2 = Session::new();
    e.ok("kw_begin");
    let begin = e.lang.parse("kw_begin").unwrap();
    e.ex.execute(&mut s2, begin).unwrap();
    e.ok("kw_chg users kw_set age == 1 kw_when id == 1");
    let op = e
        .lang
        .parse("kw_chg users kw_set age == 2 kw_when id == 1")
        .unwrap();
    e.ex.execute(&mut s2, op).unwrap();
    e.ok("kw_commit");
    let commit = e.lang.parse("kw_commit").unwrap();
    assert!(e.ex.execute(&mut s2, commit).is_err()); // doosra commit conflict
    assert_eq!(
        e.rows("kw_get age kw_from users kw_when id == 1"),
        vec![vec![i(1)]]
    );
}

#[test]
fn kv_drop_and_consistency() {
    let mut e = env();
    e.ok("kw_kvput 'k' 'v'");
    assert_eq!(
        e.ok("kw_kvget 'k'"),
        QueryResult::Value(Some(b"v".to_vec()))
    );
    assert_eq!(e.ok("kw_kvget 'zz'"), QueryResult::Value(None));
    // kv aur table alag namespace
    users(&mut e);
    assert_eq!(
        e.ok("kw_kvget 'k'"),
        QueryResult::Value(Some(b"v".to_vec()))
    );
    e.ok("kw_level lv_eventual");
    assert_eq!(e.s.consistency, Some(Consistency::Eventual));
    // drop: data bhi jaata hai, naam dobara ban sakta hai (naya, khaali)
    e.ok("kw_drop kw_tbl users");
    assert!(matches!(
        e.run("kw_get kw_all kw_from users"),
        Err(ExecError::NoSuchTable(_))
    ));
    e.ok("kw_make kw_tbl users ( id t_int ) kw_key ( id )");
    assert!(e.rows("kw_get kw_all kw_from users").is_empty());
}

#[test]
fn script_runs_end_to_end() {
    let mut e = env();
    let ops = e
        .lang
        .parse_script(
            "kw_make kw_tbl t ( id t_int, v t_vec(2) ) kw_key ( id ); \
             kw_begin; kw_put t ( id, v ) kw_rows (1,[0,0]), (2,[5,5]); kw_commit; \
             kw_near 1 kw_in t.v kw_to [4,4];",
        )
        .unwrap();
    let mut last = QueryResult::Ok;
    for op in ops {
        last = e.ex.execute(&mut e.s, op).unwrap();
    }
    assert_eq!(ids(last), vec![2]);
}

// ---- Day 33: limits aur error kinds

#[test]
fn too_many_rows_is_an_error_not_a_silent_cut() {
    let mut e = env();
    e.ok("kw_make kw_tbl big ( id t_int ) kw_key ( id )");
    let rows: Vec<String> = (0..50).map(|i| format!("({i})")).collect();
    e.ok(&format!("kw_put big ( id ) kw_rows {}", rows.join(", ")));
    e.s.limits = wisedb_exec::ExecLimits {
        deadline: None,
        max_rows: Some(10),
        ..Default::default()
    };
    let err = e.run("kw_get id kw_from big").unwrap_err();
    assert!(matches!(err, ExecError::TooManyRows(50, 10)), "{err:?}");
    assert_eq!(err.kind(), wisedb_exec::ErrKind::ResourceExhausted);
    // seema ke andar ya limit ke barabar wala nateeja theek
    assert_eq!(e.rows("kw_get id kw_from big kw_cap 10").len(), 10);
    // seema hatao: poora nateeja
    e.s.limits = Default::default();
    assert_eq!(e.rows("kw_get id kw_from big").len(), 50);
}

#[test]
fn passed_deadline_stops_a_scan_midway() {
    let mut e = env();
    e.ok("kw_make kw_tbl big ( id t_int ) kw_key ( id )");
    // 1000 rows: deadline-check har 256 items par hota hai, to scan beech mein hi rukna chahiye.
    for chunk in 0..10 {
        let rows: Vec<String> = (0..100).map(|i| format!("({})", chunk * 100 + i)).collect();
        e.ok(&format!("kw_put big ( id ) kw_rows {}", rows.join(", ")));
    }
    // Deadline pehle hi nikla hua (ab): deterministic, kisi sleep par nirbhar nahi.
    e.s.limits = wisedb_exec::ExecLimits {
        deadline: Some(std::time::Instant::now()),
        max_rows: None,
        ..Default::default()
    };
    let err = e.run("kw_get id kw_from big").unwrap_err();
    assert_eq!(err.kind(), wisedb_exec::ErrKind::Timeout, "{err:?}");
    // deadline hatao: wahi query poori chalti hai (kuch bigda nahi)
    e.s.limits = Default::default();
    assert_eq!(e.rows("kw_get id kw_from big").len(), 1000);
}

#[test]
fn error_kinds() {
    use wisedb_exec::ErrKind::*;
    let mut e = env();
    assert_eq!(
        e.run("kw_get id kw_from nope").unwrap_err().kind(),
        NotFound
    );
    e.ok("kw_make kw_tbl t ( id t_int ) kw_key ( id )");
    e.ok("kw_put t ( id ) kw_rows (1)");
    // duplicate pk: client ki galti, dobara try karne se wahi hoga
    assert_eq!(
        e.run("kw_put t ( id ) kw_rows (1)").unwrap_err().kind(),
        Invalid
    );
    assert_eq!(e.run("kw_commit").unwrap_err().kind(), Invalid);
    assert_eq!(e.run("kw_get nope kw_from t").unwrap_err().kind(), Invalid);
}

// Day 60: `kw_recall` wala index DDL wale fixed `ef` ki jagah graph ka tuned `ef` use karta hai.
#[test]
fn vector_index_recall_target_picks_ef_itself() {
    let mut e = env();
    e.ok("kw_make kw_tbl pts ( id t_int, emb t_vec(8) ) kw_key ( id )");
    // Deterministic, bikhre hue points: chhote `ef` par kuch padosi chhoot-te hain.
    let point = |seed: u64| {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
        let coords: Vec<String> = (0..8)
            .map(|_| {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                format!("{}", (x >> 54) as i64 - 512)
            })
            .collect();
        format!("[{}]", coords.join(","))
    };
    for chunk in 0..6u64 {
        let rows: Vec<String> = (chunk * 500..(chunk + 1) * 500)
            .map(|i| format!("({i}, {})", point(i)))
            .collect();
        e.ok(&format!(
            "kw_put pts ( id, emb ) kw_rows {}",
            rows.join(",")
        ));
    }
    let mut answers = |ddl: &str| -> Vec<Vec<Datum>> {
        e.ok(ddl);
        (0..40u64)
            .flat_map(|q| {
                let text = format!("kw_near 10 kw_in pts.emb kw_to {}", point(1_000_000 + q));
                match e.ok(&text) {
                    QueryResult::Scored { rows, .. } => {
                        rows.into_iter().map(|r| r.0).collect::<Vec<_>>()
                    }
                    other => panic!("Scored chahiye, mila {other:?}"),
                }
            })
            .collect()
    };
    let narrow = answers("kw_make kw_ann pts.emb kw_m 4 kw_ef 10");
    let default = answers("kw_make kw_ann pts.emb kw_m 4");
    // Target 1%: tune sabse chhota beam (k = 10) chunta hai, to jawab `kw_ef 10` jaise.
    let tuned = answers("kw_make kw_ann pts.emb kw_m 4 kw_recall 1");
    assert_ne!(
        narrow, default,
        "data itna aasaan hai ki test kuch nahi bata raha"
    );
    assert_eq!(tuned, narrow);
    // Galat target, aur dono ek saath mana.
    for bad in [
        "kw_make kw_ann pts.emb kw_recall 0",
        "kw_make kw_ann pts.emb kw_recall 101",
        "kw_make kw_ann pts.emb kw_ef 20 kw_recall 90",
    ] {
        assert!(matches!(e.run(bad), Err(ExecError::BadValue(_))), "{bad}");
    }
}

// Day 62: `kw_quant` DDL se index sach mein codes rakhta hai (RAM ghatti hai), aur distance phir bhi exact.
#[test]
fn vector_index_quantization_from_ddl() {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    let mut e = Env {
        _dir: dir,
        lang: Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap(),
        ex: Executor::new(Arc::clone(&db)).with_default_metric(Metric::L2),
        s: Session::new(),
    };
    e.ok("kw_make kw_tbl pts ( id t_int, emb t_vec(32) ) kw_key ( id )");
    let point = |i: u64| {
        let x = |d: u64| (i.wrapping_mul(d * 2 + 3).wrapping_mul(0x9E37_79B9) >> 7) % 100;
        let coords: Vec<String> = (0..32).map(|d| x(d).to_string()).collect();
        format!("[{}]", coords.join(","))
    };
    for chunk in 0..3u64 {
        let rows: Vec<String> = (chunk * 500..(chunk + 1) * 500)
            .map(|i| format!("({i}, {})", point(i)))
            .collect();
        e.ok(&format!(
            "kw_put pts ( id, emb ) kw_rows {}",
            rows.join(",")
        ));
    }
    let mut bytes = Vec::new();
    for kind in ["kw_full", "kw_sq", "kw_pq", "kw_bits"] {
        e.ok(&format!("kw_make kw_ann pts.emb kw_ef 100 kw_quant {kind}"));
        let text = format!("kw_near 1 kw_in pts.emb kw_to {}", point(700));
        let QueryResult::Scored { rows, .. } = e.ok(&text) else {
            panic!("Scored chahiye")
        };
        // Apna hi vector: distance theek 0 (code ka andaaza nahi).
        assert_eq!((rows[0].0[0].clone(), rows[0].1), (i(700), 0.0), "{kind}");
        db.wait_ann_indexed();
        bytes.push(db.ann_memory_bytes());
    }
    assert!(bytes[1..].iter().all(|&b| b < bytes[0]), "{bytes:?}");
}
