//! Durability benchmark (Day 40): `cargo run --release -p wisedb-bench --bin bench_durability`.
//! Txn layer par Strict vs Async commits/s, 1 / 16 / 64 threads; saath mein fsyncs aur sabse bada async lag.
//! Numbers machine par nirbhar hain (`docs/benchmark.md`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_storage::{Db, DbOptions, MvccDb};
use wisedb_txn::{Durability, TxnManager};

// Har config itni der chalta hai (kul commits ki jagah waqt: Strict aur Async ki raftaar bahut alag hai).
const RUN: Duration = Duration::from_secs(3);

// `threads` writers, har ek lagataar single-key commits `level` par.
fn run(threads: usize, level: Durability) {
    let dir = TempDir::new().expect("dir");
    // `ASYNC_MAX_LATE_MS` se backpressure ki seema badlo (0 = band), tulna ke liye.
    let mut options = DbOptions::default();
    if let Some(v) = std::env::var("ASYNC_MAX_LATE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        options.async_max_late_ms = v;
    }
    let db = Db::open_with_options(dir.path(), options).expect("open");
    let db = Arc::new(MvccDb::new(db));
    let mgr = TxnManager::open(db).expect("txn");
    let started = Instant::now();
    let writers: Vec<_> = (0..threads)
        .map(|t| {
            let mgr = Arc::clone(&mgr);
            std::thread::spawn(move || {
                let mut n = 0u64;
                while started.elapsed() < RUN {
                    let mut txn = mgr.begin();
                    // Har thread ki apni keys: conflict nahi, sirf commit ka raasta naapna hai.
                    txn.put(format!("k{t}-{n}").as_bytes(), &[7u8; 100])
                        .expect("put");
                    txn.set_durability(Some(level));
                    txn.commit().expect("commit");
                    n += 1;
                }
                n
            })
        })
        .collect();
    let commits: u64 = writers.into_iter().map(|w| w.join().expect("thread")).sum();
    let secs = started.elapsed().as_secs_f64();
    let m = mgr.engine().inner().metrics();
    println!(
        "{level:?} threads={threads:>2}: {:>9.0} writes/s, {:>6.0} fsyncs/s, async_lag_max_ms={}, backpressured={}",
        commits as f64 / secs,
        m.group_syncs as f64 / secs,
        m.async_lag_max_ms,
        m.async_backpressure
    );
}

fn main() {
    for threads in [1, 16, 64] {
        for level in [Durability::Strict, Durability::Async] {
            run(threads, level);
        }
    }
}
