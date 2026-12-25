//! Day 51: TTL text se ant tak: parse -> execute, nakli ghadi.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

#[test]
fn ttl_from_text_for_tables_collections_and_inserts() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let ex = Executor::new(ModelDb::new(mgr));
    let clock = Arc::new(AtomicU64::new(1000));
    let c = Arc::clone(&clock);
    ex.db()
        .manager()
        .engine()
        .set_clock(Arc::new(move || c.load(Ordering::SeqCst)));
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let run = |text: &str| {
        ex.execute(&mut Session::new(), lang.parse(text).unwrap())
            .unwrap_or_else(|e| panic!("`{text}`: {e}"))
    };
    let count = |table: &str| match run(&format!("kw_get id kw_from {table}")) {
        QueryResult::Rows { rows, .. } => rows.len(),
        other => panic!("{other:?}"),
    };
    // Day 57: bare count(*) sirf keys ginta hai (rows decode nahi), wo bhi expired ko na gine.
    let counted = |table: &str| match run(&format!("kw_get f_count(kw_all) kw_from {table}")) {
        QueryResult::Rows { rows, .. } => format!("{:?}", rows[0][0]),
        other => panic!("{other:?}"),
    };
    run("kw_make kw_tbl t ( id t_int ) kw_key ( id ) kw_ttl 100");
    run("kw_put t ( id ) kw_rows ( 1 )");
    run("kw_put t ( id ) kw_rows ( 2 ) kw_ttl 10");
    run("kw_make kw_doc d");
    run(r#"kw_put d ( id, doc ) kw_rows ( 1, "{}" ) kw_ttl 10"#);
    run(r#"kw_put d ( id, doc ) kw_rows ( 2, "{}" )"#);
    assert_eq!((count("t"), count("d")), (2, 2));
    assert_eq!(
        (counted("t"), counted("d")),
        ("Int(2)".into(), "Int(2)".into())
    );
    clock.store(1010, Ordering::SeqCst);
    assert_eq!((count("t"), count("d")), (1, 1));
    assert_eq!(
        (counted("t"), counted("d")),
        ("Int(1)".into(), "Int(1)".into())
    );
    clock.store(1100, Ordering::SeqCst);
    assert_eq!((count("t"), count("d")), (0, 1));
    assert_eq!(
        (counted("t"), counted("d")),
        ("Int(0)".into(), "Int(1)".into())
    );
}
