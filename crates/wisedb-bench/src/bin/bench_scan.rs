//! Scan/limit benchmark (Day 43): `cargo run --release -p wisedb-bench --bin bench_scan`.
//! 200k rows ki table par `limit 10` (bina filter aur filter ke saath) aur poora scan naapta hai. Sirf `Executor::execute`
//! use karta hai (purane code par bhi chalta hai), isliye "pehle / baad" ka seedha muqabla ho sakta hai.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const ROWS: usize = 200_000;

fn main() {
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml")).expect("lang");
    let dir = TempDir::new().expect("dir");
    let engine = Arc::new(MvccDb::open(dir.path()).expect("engine"));
    let exec = Executor::new(ModelDb::new(TxnManager::open(engine).expect("txn")));
    let mut s = Session::new();
    let mut run = |text: &str| {
        let op = lang.parse(text).expect("parse");
        exec.execute(&mut s, op).expect("execute")
    };
    run("kw_make kw_tbl t ( id t_int, v t_int, pad t_text ) kw_key ( id )");
    let pad = "x".repeat(60);
    for start in (0..ROWS).step_by(1000) {
        let rows: Vec<String> = (start..start + 1000)
            .map(|i| format!("({i},{},'{pad}')", i % 10))
            .collect();
        run(&format!(
            "kw_put t ( id, v, pad ) kw_rows {}",
            rows.join(",")
        ));
    }
    println!("| query ({ROWS} rows) | runs | median |");
    println!("|---|---|---|");
    for (name, q, runs, expect) in [
        ("limit 10", "kw_get id kw_from t kw_cap 10", 15, 10),
        (
            "filter + limit 10",
            "kw_get id kw_from t kw_when v == 3 kw_cap 10",
            15,
            10,
        ),
        ("poora scan", "kw_get id kw_from t", 5, ROWS),
    ] {
        let mut times = Vec::with_capacity(runs);
        for _ in 0..runs {
            let t = Instant::now();
            let QueryResult::Rows { rows, .. } = run(q) else {
                panic!("rows chahiye");
            };
            times.push(t.elapsed());
            assert_eq!(rows.len(), expect, "{name}");
        }
        times.sort();
        println!("| {name} | {runs} | {:?} |", times[times.len() / 2]);
    }
}
