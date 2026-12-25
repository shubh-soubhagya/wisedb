//! Day 42 benchmark: ek hot counter row, 64 threads: optimistic read-modify-write (conflict par retry) vs row lock.
//! Lock ke do aur roop (decision 0055): poori transaction ek hi request/script mein, aur session `Async`.
//! `cargo run --release -p wisedb-bench --bin bench_locks` (`-- locks` = dheema optimistic chhodo).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{ErrKind, Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::Durability;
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

// Ek mode kaise chalta hai.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    // Bina lock, conflict par retry.
    Optimistic,
    // Lock, har statement alag (client beech mein value dekhta hai).
    Locked,
    // Lock, chaaron statement ek hi script mein (jawab aakhir mein).
    Script,
    // `Locked`, session ki durability `Async`.
    Async,
}

// Ek mode chalao aur line chhapo.
fn run(name: &str, mode: Mode) -> Result<(), Failure> {
    let locked = mode != Mode::Optimistic;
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
    // Row lock padhta bhi hai, to `get` ki jagah wahi statement.
    let hold = lang.parse("kw_hold n kw_from t kw_when id == 1")?;
    let get = lang.parse("kw_get n kw_from t kw_when id == 1")?;
    let begin = lang.parse("kw_begin")?;
    // Script literal hi likh sakta hai (padhi value se jod nahi), to yahan sirf throughput naapte hain.
    let script = [
        begin.clone(),
        hold.clone(),
        lang.parse("kw_chg t kw_set n == 1 kw_when id == 1")?,
        Op::Commit,
    ];
    let retries = AtomicU64::new(0);
    let started = Instant::now();
    std::thread::scope(|scope| -> Result<(), Failure> {
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                scope.spawn(|| -> Result<(), Failure> {
                    let mut s = Session::new();
                    if mode == Mode::Async {
                        s.durability = Some(Durability::Async);
                    }
                    for _ in 0..PER_THREAD {
                        if mode == Mode::Script {
                            if let (_, Some(e)) = ex.execute_script(&mut s, script.to_vec()) {
                                return Err(e.into());
                            }
                            continue;
                        }
                        let read = if locked { &hold } else { &get };
                        while !rmw(&ex, &mut s, &begin, read, &lang)? {
                            retries.fetch_add(1, Ordering::Relaxed);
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
    let want = if mode == Mode::Script {
        1
    } else {
        total as i64
    };
    match ex.execute(&mut Session::new(), get.clone())? {
        QueryResult::Rows { rows, .. } if rows == vec![vec![Datum::Int(want)]] => {}
        other => return Err(format!("galat jod: {other:?}").into()),
    }
    println!(
        "| {name} | {total} | {:.0} | {} | {} | {:.2} |",
        total as f64 / secs,
        mgr.stats().conflicts,
        retries.load(Ordering::Relaxed),
        mgr.engine().inner().metrics().group_syncs as f64 / total as f64
    );
    Ok(())
}

fn main() -> Result<(), Failure> {
    println!("| mode ({THREADS} threads, 1 hot row) | increments | txn/s | conflicts | retries | fsync/txn |");
    println!("|---|---|---|---|---|---|");
    if !std::env::args().any(|a| a == "locks") {
        run("optimistic (retry)", Mode::Optimistic)?;
    }
    run("row lock", Mode::Locked)?;
    run("row lock, ek script", Mode::Script)?;
    run("row lock, Async", Mode::Async)?;
    Ok(())
}
