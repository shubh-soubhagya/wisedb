//! Day 41 benchmark: "likes" counter, 64 threads, ek hi row: read-modify-write (conflict par retry) vs merge.
//! `cargo run --release -p wisedb-bench --bin bench_merge`. Numbers machine par nirbhar hain.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{ErrKind, Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

type Failure = Box<dyn std::error::Error + Send + Sync>;

const THREADS: usize = 64;
const PER_THREAD: usize = 100;

// Ek increment, read-modify-write wale txn mein. `Ok(false)` = conflict (retry).
fn rmw(
    ex: &Executor,
    s: &mut Session,
    begin: &Op,
    get: &Op,
    lang: &Language,
) -> Result<bool, Failure> {
    ex.execute(s, begin.clone())?;
    let n = match ex.execute(s, get.clone())? {
        QueryResult::Rows { rows, .. } => match rows.first().and_then(|r| r.first()) {
            Some(Datum::Int(n)) => *n,
            _ => return Err("counter row nahi mili".into()),
        },
        _ => return Err("rows chahiye the".into()),
    };
    let set = lang.parse(&format!("kw_chg t kw_set n == {} kw_when id == 1", n + 1))?;
    ex.execute(s, set)?;
    match ex.execute(s, Op::Commit) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrKind::Conflict => Ok(false),
        Err(e) => Err(e.into()),
    }
}

// Ek mode chalao aur line chhapo.
fn run(name: &str, merge: bool) -> Result<(), Failure> {
    let dir = TempDir::new()?;
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path())?))?;
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml"))?;
    let ex = Executor::new(ModelDb::new(Arc::clone(&mgr)));
    let mut s = Session::new();
    for text in [
        "kw_make kw_tbl t ( id t_int, n t_int ) kw_key ( id )",
        "kw_put t ( id, n ) kw_rows (1, 0)",
    ] {
        ex.execute(&mut s, lang.parse(text)?)?;
    }
    let add = lang.parse("kw_chg t kw_set n kw_add 1 kw_when id == 1")?;
    let get = lang.parse("kw_get n kw_from t kw_when id == 1")?;
    let begin = lang.parse("kw_begin")?;
    let retries = AtomicU64::new(0);
    let started = Instant::now();
    std::thread::scope(|scope| -> Result<(), Failure> {
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                scope.spawn(|| -> Result<(), Failure> {
                    let mut s = Session::new();
                    for _ in 0..PER_THREAD {
                        if merge {
                            ex.execute(&mut s, add.clone())?;
                        } else {
                            while !rmw(&ex, &mut s, &begin, &get, &lang)? {
                                retries.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        for w in workers {
            w.join().map_err(|_| "worker panic")??;
        }
        Ok(())
    })?;
    let secs = started.elapsed().as_secs_f64();
    let total = THREADS * PER_THREAD;
    match ex.execute(&mut Session::new(), get.clone())? {
        QueryResult::Rows { rows, .. } if rows == vec![vec![Datum::Int(total as i64)]] => {}
        other => return Err(format!("galat jod: {other:?}").into()),
    }
    println!(
        "| {name} | {total} | {:.0} | {} | {} |",
        total as f64 / secs,
        mgr.stats().conflicts,
        retries.load(Ordering::Relaxed)
    );
    Ok(())
}

fn main() -> Result<(), Failure> {
    println!("| mode ({THREADS} threads, 1 hot row) | increments | txn/s | conflicts | retries |");
    println!("|---|---|---|---|---|");
    run("read-modify-write", false)?;
    run("merge", true)?;
    Ok(())
}
