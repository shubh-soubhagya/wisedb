//! Decision 0042 benchmark: commit par schema guard ka kharcha (guard ke bina vs ek hi table guard par kai threads).
//! `cargo run --release -p wisedb-bench --bin bench_guard`. Numbers machine par nirbhar hain.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_storage::MvccDb;
use wisedb_txn::{Durability, TxnManager};

type Failure = Box<dyn std::error::Error + Send + Sync>;

const PER_THREAD: usize = 5_000;

// `threads` writers, har ek alag keys; `guarded` ho to sab ek hi schema guard par nirbhar. Commits/sec lautata hai.
fn run(threads: usize, guarded: bool) -> Result<f64, Failure> {
    let dir = TempDir::new()?;
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path())?))?;
    // Async: fsync hata do, taaki commit path (locks) ka kharcha dikhe.
    mgr.set_default_durability(Durability::Async);
    let started = Instant::now();
    std::thread::scope(|scope| -> Result<(), Failure> {
        let workers: Vec<_> = (0..threads)
            .map(|worker| {
                let mgr = &mgr;
                scope.spawn(move || -> Result<(), Failure> {
                    for i in 0..PER_THREAD {
                        let mut txn = mgr.begin();
                        if guarded {
                            txn.guard_shared(b"schema/t");
                        }
                        txn.put(format!("k{worker}/{i}").as_bytes(), b"value")?;
                        txn.commit()?;
                    }
                    Ok(())
                })
            })
            .collect();
        for w in workers {
            w.join().map_err(|_| "worker thread panic")??;
        }
        Ok(())
    })?;
    Ok((threads * PER_THREAD) as f64 / started.elapsed().as_secs_f64())
}

fn main() -> Result<(), Failure> {
    println!("threads | bina guard (commits/s) | guard ke saath (commits/s)");
    for threads in [1, 8, 64] {
        let plain = run(threads, false)?;
        let guarded = run(threads, true)?;
        println!("{threads:>7} | {plain:>22.0} | {guarded:>26.0}");
    }
    Ok(())
}
