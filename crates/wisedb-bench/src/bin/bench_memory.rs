//! Memory accounting ka overhead (Day 44): `cargo run --release -p wisedb-bench --bin bench_memory`.
//! Wahi kaam bina seema aur seema ke saath (work_mem, max_txn_bytes), aur har admission par chalne wale
//! `memory_pressure()` ki keemat.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{ExecLimits, Executor, Session};
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_storage::{MemoryAccountant, MvccDb, SyncMode};
use wisedb_txn::TxnManager;

const ROWS: usize = 100_000;

// `f` ko `runs` baar chalakar median.
fn median(runs: usize, mut f: impl FnMut()) -> std::time::Duration {
    let mut times: Vec<_> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect();
    times.sort();
    times[runs / 2]
}

fn main() {
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml")).expect("lang");
    let dir = TempDir::new().expect("dir");
    // Disk sync ka shor hatao: yahan CPU ka overhead naapna hai.
    let engine = MvccDb::open_with(dir.path(), SyncMode::OsDecides).expect("engine");
    let db = ModelDb::new(TxnManager::open(Arc::new(engine)).expect("txn"));
    let exec = Executor::new(Arc::clone(&db)).with_memory(Arc::new(MemoryAccountant::new(1 << 33)));
    let limited = ExecLimits {
        work_mem: Some(1 << 30),
        max_txn_bytes: Some(1 << 30),
        ..Default::default()
    };
    let mut s = Session::new();
    let mut run = |limits: ExecLimits, text: &str| {
        s.limits = limits;
        let op = lang.parse(text).expect("parse");
        exec.execute(&mut s, op).expect("execute")
    };
    run(
        Default::default(),
        "kw_make kw_tbl t ( id t_int, v t_int, pad t_text ) kw_key ( id )",
    );
    let pad = "x".repeat(60);
    for start in (0..ROWS).step_by(1000) {
        let rows: Vec<String> = (start..start + 1000)
            .map(|i| format!("({i},{},'{pad}')", i % 10))
            .collect();
        run(
            Default::default(),
            &format!("kw_put t ( id, v, pad ) kw_rows {}", rows.join(",")),
        );
    }
    println!("| kaam | bina seema | seema ke saath |");
    println!("|---|---|---|");
    // Poora scan: har row par `work_mem` charge.
    let q = "kw_get kw_all kw_from t";
    let plain = median(9, || drop(run(Default::default(), q)));
    let with = median(9, || drop(run(limited, q)));
    println!("| poora scan ({ROWS} rows) | {plain:?} | {with:?} |");
    // 1000 rows ki transaction (rollback): har put par write set ka hisaab.
    let rows: Vec<String> = (ROWS..ROWS + 1000)
        .map(|i| format!("({i},1,'{pad}')"))
        .collect();
    let put = format!("kw_put t ( id, v, pad ) kw_rows {}", rows.join(","));
    let mut txn = |limits: ExecLimits| {
        run(limits, "kw_begin");
        run(limits, &put);
        run(limits, "kw_rollback");
    };
    let plain = median(21, || txn(Default::default()));
    let with = median(21, || txn(limited));
    println!("| txn mein 1000 inserts | {plain:?} | {with:?} |");
    // Admission par check: gauges taaza karna + faisla.
    let n = 100_000u32;
    let t = Instant::now();
    for _ in 0..n {
        assert!(exec.memory_pressure().is_none());
    }
    println!("memory_pressure(): {:?} per call", t.elapsed() / n);
    println!("usage: {}", exec.memory_usage());
}
