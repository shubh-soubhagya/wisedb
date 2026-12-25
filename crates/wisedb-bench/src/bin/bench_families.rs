//! Day 50 benchmark: ek hi workload teeno compaction strategies par.
//!
//! - Write-heavy: random keys ka overwrite; har strategy ka write amplification aur space amplification.
//! - Read-heavy: uske baad random point gets; har get ka average time.
//!
//! Chalane ka tareeka: `cargo run --release -p wisedb-bench --bin bench_families -- [writes] [keys]`

use std::time::Instant;

use bytes::Bytes;
use wisedb_bench::Rng;
use wisedb_storage::{CompactionStrategy, Db, DbOptions, Engine, SyncMode};

/// Ek strategy par poora daur.
fn run(name: &str, strategy: CompactionStrategy, writes: u64, keys: u64) {
    let dir = tempfile::TempDir::new().expect("temp dir");
    // Chhoti levels, taaki chhote data par bhi compaction gehrai tak jaaye. Fsync nahi: compaction naapni hai.
    let db = Db::open_with_options(
        dir.path(),
        DbOptions {
            sync_mode: SyncMode::OsDecides,
            memtable_size_limit: 1024 * 1024,
            target_file_size: 2 * 1024 * 1024,
            l1_bytes: 4 * 1024 * 1024,
            level_multiplier: 4,
            ..DbOptions::default()
        },
    )
    .expect("open");
    db.declare_family(&[b"k/".to_vec()], strategy)
        .expect("declare")
        .expect("family");
    let value = Bytes::from(vec![b'v'; 100]);
    let key = |n: u64| Bytes::from(format!("k/{n:012}"));
    let mut rng = Rng(0x5EED);

    let started = Instant::now();
    // Kaunsi keys sach mein likhi gayin: space amp inke data ke muqable naapna hai.
    let mut live = vec![false; keys as usize];
    for _ in 0..writes {
        let n = rng.next_u64() % keys;
        live[n as usize] = true;
        db.put(key(n), value.clone()).expect("put");
    }
    db.flush().expect("flush");
    let write_secs = started.elapsed().as_secs_f64();

    let reads = writes / 10;
    let started = Instant::now();
    for _ in 0..reads {
        db.get(&key(rng.next_u64() % keys)).expect("get");
    }
    let read_micros = started.elapsed().as_secs_f64() * 1e6 / reads.max(1) as f64;

    let stats = db.family_stats();
    let family = &stats[1];
    let files: usize = family.level_table_ids.iter().map(Vec::len).sum();
    // Space amp = disk par saari SSTables / zinda key+value bytes. Teeno strategies par ek hi paimana
    // (`FamilyStats::space_amp` sirf andaaza hai).
    let live_keys = live.iter().filter(|&&l| l).count() as u64;
    let live_bytes = live_keys * (key(0).len() + value.len()) as u64;
    let space_amp = family.level_bytes.iter().sum::<u64>() as f64 / live_bytes.max(1) as f64;
    println!(
        "{name:12} writes/s {:>10.0}  write-amp {:>5.2}  space-amp {:>5.2}  files {files:>4}  get us {read_micros:>7.2}",
        writes as f64 / write_secs,
        family.write_amp(),
        space_amp,
    );
}

fn main() {
    let args: Vec<u64> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let writes = args.first().copied().unwrap_or(1_000_000);
    let keys = args.get(1).copied().unwrap_or(300_000);
    println!("writes {writes}, keys {keys}");
    run("leveled", CompactionStrategy::Leveled, writes, keys);
    run("size_tiered", CompactionStrategy::SizeTiered, writes, keys);
    run(
        "time_window",
        CompactionStrategy::TimeWindow { window_secs: 10 },
        writes,
        keys,
    );
}
