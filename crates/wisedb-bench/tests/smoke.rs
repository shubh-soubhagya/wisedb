//! Smoke test: bench/demo ka saanjha `Db` helper sahi chalta hai (poore bench ko test mein chalana bahut bhaari hai).

use wisedb_bench::{vec_literal, Db};
use wisedb_exec::QueryResult;
use wisedb_model::Datum;

#[test]
fn text_to_result_roundtrip_and_vector() {
    let mut db = Db::new();
    db.run("kw_make kw_tbl t ( id t_int, e t_vec(2) ) kw_key ( id )");
    db.run(&format!(
        "kw_put t ( id, e ) kw_rows (1, {}), (2, {})",
        vec_literal(&[1.0, 0.0]),
        vec_literal(&[0.0, 1.0])
    ));
    match db.run("kw_near 1 kw_in t.e kw_to [0.9, 0.1]") {
        QueryResult::Scored { rows, .. } => assert_eq!(rows[0].0[0], Datum::Int(1)),
        other => panic!("{other:?}"),
    }
}
