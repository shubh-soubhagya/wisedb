//! Range / ORDER BY benchmark (Day 52): `cargo run --release -p wisedb-bench --bin bench_range`.
//! Wahi data aur wahi queries do baar: bina index (full scan + sort) aur `(user, at desc)` composite index ke saath.
//! "range" wali query purani grammar ki hai, to use purane code par bhi chala sakte ho.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const ROWS: usize = 100_000;
const USERS: usize = 100;

fn main() {
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml")).expect("lang");
    println!("| query ({ROWS} rows, {USERS} users) | index | median | rows padhi |");
    println!("|---|---|---|---|");
    for indexed in [false, true] {
        let dir = TempDir::new().expect("dir");
        let engine = Arc::new(MvccDb::open(dir.path()).expect("engine"));
        let exec = Executor::new(ModelDb::new(TxnManager::open(engine).expect("txn")));
        let mut s = Session::new();
        let mut run = |text: &str| {
            let op = lang.parse(text).expect("parse");
            exec.execute(&mut s, op).expect("execute")
        };
        run("kw_make kw_tbl p ( id t_int, user t_int, at t_int, pad t_text ) kw_key ( id )");
        if indexed {
            run("kw_make kw_idx p . user , at kw_desc");
        }
        let pad = "x".repeat(60);
        for start in (0..ROWS).step_by(1000) {
            let rows: Vec<String> = (start..start + 1000)
                .map(|i| format!("({i},{},{i},'{pad}')", i % USERS))
                .collect();
            run(&format!(
                "kw_put p ( id, user, at, pad ) kw_rows {}",
                rows.join(",")
            ));
        }
        for (name, q, expect) in [
            (
                "feed: user == + order by at desc + limit 10",
                "kw_get id kw_from p kw_when user == 7 kw_sort at kw_desc kw_cap 10",
                10,
            ),
            (
                "range: user == + at > + at <",
                "kw_get id kw_from p kw_when user == 7 kw_and at > 1000 kw_and at < 11000",
                100,
            ),
        ] {
            let mut times = Vec::new();
            let before = exec.rows_scanned();
            for _ in 0..9 {
                let t = Instant::now();
                let QueryResult::Rows { rows, .. } = run(q) else {
                    panic!("rows chahiye");
                };
                times.push(t.elapsed());
                assert_eq!(rows.len(), expect, "{name}");
            }
            times.sort();
            let scanned = (exec.rows_scanned() - before) / 9;
            let index = if indexed { "(user, at desc)" } else { "nahi" };
            println!(
                "| {name} | {index} | {:?} | {scanned} |",
                times[times.len() / 2]
            );
        }
    }
}
