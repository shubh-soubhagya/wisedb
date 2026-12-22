//! Day 46 benchmark: lagataar random overwrites ke dauran write latency aur stall, alag-alag compaction settings par.
//!
//! Chalane ke liye: `cargo run --release -p wisedb-bench --bin bench_compaction -- [writes]` (default 1_000_000).
//! Latency `put` ke bahar se napi jaati hai; sync `OsDecides` (fsync ka shor nahi, sirf flush/compaction ka asar).

use std::time::{Duration, Instant};

use bytes::Bytes;
use wisedb_storage::{Db, DbOptions, Engine, SyncMode};

// Repeatable pseudo-random (xorshift).
fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn run(label: &str, writes: u64, options: DbOptions) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open_with_options(dir.path(), options).expect("open");
    let value = Bytes::from(vec![b'v'; 100]);
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut latencies: Vec<Duration> = Vec::with_capacity(writes as usize);
    let started = Instant::now();
    for _ in 0..writes {
        let key = Bytes::from(format!("key{:012}", next(&mut seed) % writes.max(1)));
        let t = Instant::now();
        db.put(key, value.clone()).expect("put");
        latencies.push(t.elapsed());
    }
    let total = started.elapsed();
    latencies.sort_unstable();
    let at = |p: f64| latencies[((latencies.len() - 1) as f64 * p) as usize].as_micros();
    let m = db.metrics();
    println!(
        "{label}: {:.0} writes/s | put us p50={} p99={} p99.9={} max={} | stall_ms={} slowdowns={} stops={} | \
         flushes={} compactions={} compaction_mb={} throttle_ms={} l0_now={}",
        writes as f64 / total.as_secs_f64(),
        at(0.50),
        at(0.99),
        at(0.999),
        at(1.0),
        m.stall_micros / 1000,
        m.write_slowdowns,
        m.write_stops,
        m.flushes,
        m.compactions,
        m.compaction_bytes / (1024 * 1024),
        m.compaction_throttle_micros / 1000,
        db.stats().l0_table_ids.len(),
    );
}

fn main() {
    let writes: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_000_000)
        .max(1);
    let base = DbOptions {
        sync_mode: SyncMode::OsDecides,
        ..DbOptions::default()
    };
    run("default (brake on, no rate limit)", writes, base);
    run(
        "brake off (triggers bahut upar)",
        writes,
        DbOptions {
            l0_slowdown_trigger: 1_000_000,
            l0_stop_trigger: 1_000_000,
            ..base
        },
    );
    run(
        "rate limit 32 MiB/s",
        writes,
        DbOptions {
            compaction_rate_bytes: 32 * 1024 * 1024,
            ..base
        },
    );
}
