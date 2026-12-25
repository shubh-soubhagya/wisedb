//! Day 46 benchmark: lagataar random overwrites ke dauran write latency aur stall, alag-alag compaction settings par.
//!
//! Chalane ke liye: `cargo run --release -p wisedb-bench --bin bench_compaction -- [writes]` (default 1_000_000).
//! Latency `put` ke bahar se napi jaati hai; sync `OsDecides` (fsync ka shor nahi, sirf flush/compaction ka asar).
//!
//! Day 47-48: har run ke baad compaction ke thamne ka intezaar karke amplification bhi chhapta hai:
//! - write amp = (flush + compaction ke disk bytes) / user ke key+value bytes (WAL isme nahi).
//! - space amp = saari SSTables ke bytes / zinda keys ke key+value bytes.
//! - read amp = ek `get` par kitni tables ke Bloom filter dekhne pade (aur L0 + bhari levels ki ginti).
//!
//! "do level" wala run purana L0/L1 bartaav hai (tulna ke liye). ~2 GB ke liye: `-- 20000000`.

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
    // Writes rukte hi L0 ki haalat (compaction abhi peeche ho sakti hai).
    let l0_at_end = db.stats().l0_table_ids.len();
    latencies.sort_unstable();
    let at = |p: f64| latencies[((latencies.len() - 1) as f64 * p) as usize].as_micros();
    let m = db.metrics();
    println!(
        "{label}: {:.0} writes/s | put us p50={} p99={} p99.9={} max={} | stall_ms={} slowdowns={} stops={} | \
         flushes={} compactions={} compaction_mb={} throttle_ms={} l0_at_end={}",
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
        l0_at_end,
    );
    amplification(&db, &options, writes, value.len() as u64);
}

// Koi level apne lakshya se upar hai? (Picker wala hi niyam: L0 files > trigger, Ln bytes > lakshya.)
fn over_target(db: &Db, options: &DbOptions) -> bool {
    let stats = db.stats();
    if stats.l0_table_ids.len() > options.l0_compaction_trigger {
        return true;
    }
    let mut target = options.l1_bytes;
    // Aakhri configured level ka lakshya nahi hota.
    for &bytes in stats
        .level_bytes
        .iter()
        .take(options.max_levels - 1)
        .skip(1)
    {
        if bytes > target {
            return true;
        }
        target = target.saturating_mul(options.level_multiplier);
    }
    false
}

// Background compaction ke thamne ka intezaar: koi level bhari na ho aur 3 s tak levels na badlein. Sirf counters
// dekhna kaafi nahi: bina rate limit ke wo compaction khatam hone par hi badhte hain.
fn settle(db: &Db, options: &DbOptions) {
    let look = || (db.stats().level_table_ids, db.metrics().compactions);
    let mut last = look();
    let mut same = 0;
    while same < 6 {
        std::thread::sleep(Duration::from_millis(500));
        let now = look();
        same = if now == last && !over_target(db, options) {
            same + 1
        } else {
            0
        };
        last = now;
    }
}

// Write, space aur read amplification (dekho module doc).
fn amplification(db: &Db, options: &DbOptions, writes: u64, value_len: u64) {
    db.flush().expect("flush");
    settle(db, options);
    let m = db.metrics();
    let stats = db.stats();
    // "key" + 12 digit.
    let entry = 15 + value_len;
    let user_bytes = (writes * entry).max(1);
    let written = m.flush_bytes_written + m.compaction_bytes_written;
    let live = db.scan(b"", b"z").expect("scan").count() as u64;
    let on_disk: u64 = stats.level_bytes.iter().sum();
    // Random gets (maujood aur gayab dono keys).
    let gets = writes.clamp(1, 100_000);
    let mut seed = 0x1234_5678_9ABC_DEF1u64;
    for _ in 0..gets {
        let key = format!("key{:012}", next(&mut seed) % writes.max(1));
        db.get(key.as_bytes()).expect("get");
    }
    let checks = db.metrics().bloom_checks - m.bloom_checks;
    let sorted_runs =
        stats.l0_table_ids.len() + stats.level_bytes.iter().skip(1).filter(|&&b| b > 0).count();
    let shape: Vec<String> = stats
        .level_table_ids
        .iter()
        .zip(&stats.level_bytes)
        .map(|(ids, bytes)| format!("{}:{}MB", ids.len(), bytes / (1024 * 1024)))
        .collect();
    println!(
        "  write_amp={:.2} space_amp={:.2} bloom_checks_per_get={:.2} sorted_runs={sorted_runs} trivial_moves={} \
         levels[files:size]={shape:?}",
        written as f64 / user_bytes as f64,
        on_disk as f64 / (live * entry).max(1) as f64,
        checks as f64 / gets as f64,
        m.trivial_moves,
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
    run("default (leveled L0..L6)", writes, base);
    run(
        "do level (purana L0/L1)",
        writes,
        DbOptions {
            max_levels: 2,
            ..base
        },
    );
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
