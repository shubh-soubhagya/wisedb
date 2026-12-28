//! Durability benchmark (Day 40, Phase P): `cargo run --release -p wisedb-bench --bin bench_durability`.
//! Txn layer par Strict vs Async commits/s; saath mein commit latency (p50 / p99 / max), fsyncs aur async lag.
//!
//! Options (saare marzi ke): `--threads 1,4,16,64  --levels strict,async  --secs 3  --guard` (`--guard`: har txn ek
//! schema guard bhi maange). `--features write-timers` ke saath banao to har commit ka waqt jagah-jagah baant kar
//! dikhta hai. Numbers machine par nirbhar hain (`docs/benchmark.md`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_storage::{Db, DbOptions, MvccDb};
use wisedb_txn::{Durability, TxnManager};

// Command line ki settings.
struct Config {
    threads: Vec<usize>,
    levels: Vec<Durability>,
    // Har config itni der chalta hai (kul commits ki jagah waqt: Strict aur Async ki raftaar bahut alag hai).
    run: Duration,
    guard: bool,
}

// `--naam value` jode padho; galat option par panic (benchmark hai, chupchaap galat cheez naapna bura).
fn config() -> Config {
    let mut c = Config {
        threads: vec![1, 4, 16, 64],
        levels: vec![Durability::Strict, Durability::Async],
        run: Duration::from_secs(3),
        guard: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        if name == "--guard" {
            c.guard = true;
            continue;
        }
        let value = args.next().expect("option ki value");
        match name.as_str() {
            "--threads" => {
                c.threads = value
                    .split(',')
                    .map(|v| v.parse().expect("threads"))
                    .collect();
            }
            "--levels" => {
                c.levels = value
                    .split(',')
                    .map(|v| match v {
                        "strict" => Durability::Strict,
                        "async" => Durability::Async,
                        other => panic!("anjaan level {other}"),
                    })
                    .collect();
            }
            "--secs" => c.run = Duration::from_secs_f64(value.parse().expect("secs")),
            other => panic!("anjaan option {other}"),
        }
    }
    c
}

// `threads` writers, har ek lagataar single-key commits `level` par.
fn run(threads: usize, level: Durability, c: &Config) {
    let dir = TempDir::new().expect("dir");
    // `ASYNC_MAX_LATE_MS` se backpressure ki seema badlo (0 = band), tulna ke liye.
    let mut options = DbOptions::default();
    if let Some(v) = std::env::var("ASYNC_MAX_LATE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        options.async_max_late_ms = v;
    }
    // `COMMIT_DELAY_US` / `COMMIT_SIBLINGS`: group commit delay ki A/B tulna (decision 0062).
    let env = |name: &str| std::env::var(name).ok().and_then(|v| v.parse().ok());
    if let Some(v) = env("COMMIT_DELAY_US") {
        options.commit_delay_us = v;
    }
    if let Some(v) = env("COMMIT_SIBLINGS") {
        options.commit_siblings = v;
    }
    let db = Db::open_with_options(dir.path(), options).expect("open");
    let db = Arc::new(MvccDb::new(db));
    let mgr = TxnManager::open(db).expect("txn");
    let started = Instant::now();
    let (length, guard) = (c.run, c.guard);
    let writers: Vec<_> = (0..threads)
        .map(|t| {
            let mgr = Arc::clone(&mgr);
            std::thread::spawn(move || {
                // Har commit ki latency (ns).
                let mut took: Vec<u64> = Vec::with_capacity(1 << 16);
                let mut n = 0u64;
                let mut last = Instant::now();
                while started.elapsed() < length {
                    let mut txn = mgr.begin();
                    if guard {
                        txn.guard_shared(b"schema/t");
                    }
                    // Har thread ki apni keys: conflict nahi, sirf commit ka raasta naapna hai.
                    txn.put(format!("k{t}-{n}").as_bytes(), &[7u8; 100])
                        .expect("put");
                    txn.set_durability(Some(level));
                    txn.commit().expect("commit");
                    n += 1;
                    let now = Instant::now();
                    took.push((now - last).as_nanos() as u64);
                    last = now;
                }
                took
            })
        })
        .collect();
    let mut took: Vec<u64> = Vec::new();
    for w in writers {
        took.extend(w.join().expect("thread"));
    }
    let secs = started.elapsed().as_secs_f64();
    took.sort_unstable();
    let commits = took.len();
    // q-wa percentile, microseconds.
    let pct = |q: f64| took[((commits - 1) as f64 * q) as usize] as f64 / 1000.0;
    let m = mgr.engine().inner().metrics();
    println!(
        "{level:?} threads={threads:>2}: {:>9.0} writes/s, p50={:>8.1}us p99={:>8.1}us max={:>9.1}us, {:>6.0} fsyncs/s ({:.4}/txn), async_lag_max_ms={}, backpressured={}, stall_ms={}",
        commits as f64 / secs,
        pct(0.5),
        pct(0.99),
        pct(1.0),
        m.group_syncs as f64 / secs,
        m.group_syncs as f64 / commits as f64,
        m.async_lag_max_ms,
        m.async_backpressure,
        m.stall_micros / 1000
    );
    drop(mgr);
    #[cfg(feature = "write-timers")]
    breakdown(commits as f64, took.iter().sum::<u64>() as f64);
}

// Per-commit waqt ka batwara aur fsync chakkaron ka saar.
#[cfg(feature = "write-timers")]
fn breakdown(commits: f64, total_nanos: f64) {
    // Index se enum nahi banta, isliye saare spots ki list yahan.
    use wisedb_storage::timers::{take, Spot::*};
    let names = [
        ActiveWait,
        ActiveHold,
        PinTime,
        Prep,
        ShardWait,
        ShardHold,
        Prune,
        BuildBatch,
        SlowCheck,
        WsWait,
        StallCheck,
        StallWait,
        Encode,
        GroupWait,
        GroupHold,
        MemInsert,
        FreezePlan,
        Rotate,
        WsUnlock,
        Applied,
        PendingWait,
        PendingHold,
        Advance,
        ProgressSleep,
        FollowWait,
        LeadWrite,
        LeadSync,
        LeadPublish,
    ];
    let (totals, cycles) = take();
    let explained: f64 = totals.iter().map(|t| t.nanos as f64).sum();
    println!(
        "  per commit {:.2} us; timers ne samjhaya {:.1}%, bacha {:.2} us",
        total_nanos / commits / 1000.0,
        explained * 100.0 / total_nanos,
        (total_nanos - explained) / commits / 1000.0
    );
    let mut rows: Vec<_> = names.iter().map(|s| (s, totals[*s as usize])).collect();
    rows.sort_by_key(|(_, t)| std::cmp::Reverse(t.nanos));
    for (spot, t) in rows.iter().filter(|(_, t)| t.hits > 0) {
        println!(
            "    {:<14} {:>9.2} us/commit {:>5.1}%  hits/commit {:>5.2}  avg {:>9.2} us  max {:>9.0} us",
            format!("{spot:?}"),
            t.nanos as f64 / commits / 1000.0,
            t.nanos as f64 * 100.0 / total_nanos,
            t.hits as f64 / commits,
            t.nanos as f64 / t.hits as f64 / 1000.0,
            t.max_nanos as f64 / 1000.0
        );
    }
    if cycles.is_empty() {
        return;
    }
    // Lag = umar (syncer ki neend + pichhle fsync ka intezaar) + write + fsync + lock wapas.
    let line = |what: &str, pick: &dyn Fn(&wisedb_storage::timers::SyncCycle) -> u64| {
        let mut v: Vec<u64> = cycles.iter().map(pick).collect();
        v.sort_unstable();
        let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
        println!(
            "    {what:<10} p50 {:>8} p90 {:>8} p99 {:>8} max {:>8}",
            at(0.5),
            at(0.9),
            at(0.99),
            at(1.0)
        );
    };
    let background = cycles.iter().filter(|c| c.background).count();
    println!(
        "  fsync chakkar {} (background {background}), us / bytes mein:",
        cycles.len()
    );
    line("age", &|c| c.age_us);
    line("write", &|c| c.write_us);
    line("fsync", &|c| c.fsync_us);
    line("relock", &|c| c.relock_us);
    line("bytes", &|c| c.bytes);
    let lag = |c: &wisedb_storage::timers::SyncCycle| {
        if c.age_us == 0 {
            0
        } else {
            c.age_us + c.write_us + c.fsync_us + c.relock_us
        }
    };
    line("lag", &lag);
    // Umar ka wo hissa jo pichhle chakkar ke I/O se nahi samjha: syncer khud kitna late tha (neend ka tick, scheduling).
    // `lag` bada ho par ye nahi, to deri disk ki hai, WiseDB ki nahi.
    let mut own: Vec<u64> = cycles
        .windows(2)
        .map(|w| {
            let before = w[0].write_us + w[0].fsync_us + w[0].relock_us;
            w[1].age_us.saturating_sub(before)
        })
        .collect();
    own.sort_unstable();
    if let (Some(max), Some(p99)) = (own.last(), own.get(own.len().saturating_sub(1) * 99 / 100)) {
        println!("    syncer ki apni deri (umar - pichhla I/O): p99 {p99} max {max}");
    }
    // Sabse bure 3 chakkar poore: spike kis hisse se aaya.
    let mut worst: Vec<_> = cycles.iter().enumerate().collect();
    worst.sort_by_key(|(_, c)| std::cmp::Reverse(lag(c)));
    for (i, c) in worst.iter().take(3) {
        println!("    bura chakkar #{i}: lag {} {c:?}", lag(c));
    }
}

fn main() {
    let c = config();
    for &threads in &c.threads {
        for &level in &c.levels {
            run(threads, level, &c);
        }
    }
}
