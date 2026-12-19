//! Engine benchmarks: sequential put, random put, random get (warm), scan 1000.
//!
//! Chalane ke liye (PowerShell): `cargo bench -p wisedb-storage`
//! Put benchmarks `SyncMode::EveryN(1000)` par chalte hain (har write par fsync nahi), jaisa plan ke target mein hai.

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use std::hint::black_box;
use tempfile::tempdir;
use wisedb_storage::{Db, DbOptions, Engine, SyncMode};

// Tez, repeatable pseudo-random (xorshift): benchmark ke liye rand crate nahi chahiye.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn key(i: u64) -> bytes::Bytes {
    bytes::Bytes::from(format!("key{i:012}"))
}

fn value() -> bytes::Bytes {
    bytes::Bytes::from_static(&[b'v'; 100])
}

fn options() -> DbOptions {
    DbOptions {
        sync_mode: SyncMode::EveryN(1000),
        ..DbOptions::default()
    }
}

fn put_sequential(c: &mut Criterion) {
    let dir = tempdir().unwrap();
    let db = Db::open_with_options(dir.path(), options()).unwrap();
    let mut group = c.benchmark_group("put");
    group.throughput(Throughput::Elements(1));
    let mut i = 0u64;
    group.bench_function("sequential", |b| {
        b.iter(|| {
            db.put(key(i), value()).unwrap();
            i += 1;
        })
    });
    group.finish();
}

fn put_random(c: &mut Criterion) {
    let dir = tempdir().unwrap();
    let db = Db::open_with_options(dir.path(), options()).unwrap();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut group = c.benchmark_group("put");
    group.throughput(Throughput::Elements(1));
    group.bench_function("random", |b| {
        b.iter(|| {
            db.put(key(rng.next() % 1_000_000), value()).unwrap();
        })
    });
    group.finish();
}

// 200k keys, flush + compaction ke baad (data SSTable mein), phir random get: "warm" = OS page cache garam.
fn preloaded() -> (tempfile::TempDir, Db) {
    let dir = tempdir().unwrap();
    let db = Db::open_with_options(dir.path(), options()).unwrap();
    for i in 0..200_000u64 {
        db.put(key(i), value()).unwrap();
    }
    db.flush().unwrap();
    db.compact().unwrap();
    (dir, db)
}

fn get_random(c: &mut Criterion) {
    let (_dir, db) = preloaded();
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let mut group = c.benchmark_group("get");
    group.throughput(Throughput::Elements(1));
    group.bench_function("random_warm", |b| {
        b.iter(|| {
            let found = db.get(&key(rng.next() % 200_000)).unwrap();
            black_box(found);
        })
    });
    group.finish();
}

fn scan_1000(c: &mut Criterion) {
    let (_dir, db) = preloaded();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let mut group = c.benchmark_group("scan");
    group.throughput(Throughput::Elements(1000));
    group.bench_function("1000_keys", |b| {
        b.iter(|| {
            let start = key(rng.next() % 199_000);
            let end = key(u64::MAX % 1_000_000_000_000);
            let n = db.scan(&start, &end).unwrap().take(1000).count();
            assert_eq!(n, 1000);
        })
    });
    group.finish();
}

// EveryWrite (har ack par fsync): 200 writes 1 thread se vs 8 threads se. Group commit se 8 threads mein fsync baante jaate hain.
fn durable_put(c: &mut Criterion) {
    let dir = tempdir().unwrap();
    let db = std::sync::Arc::new(
        Db::open_with_options(
            dir.path(),
            DbOptions {
                sync_mode: SyncMode::EveryWrite,
                ..DbOptions::default()
            },
        )
        .unwrap(),
    );
    let mut group = c.benchmark_group("durable_put_every_write");
    group.sample_size(10);
    group.throughput(Throughput::Elements(200));
    let counter = std::sync::atomic::AtomicU64::new(0);
    for threads in [1usize, 8] {
        group.bench_function(format!("{threads}_threads_200_writes"), |b| {
            b.iter(|| {
                let base = counter.fetch_add(200, std::sync::atomic::Ordering::Relaxed);
                let per = 200 / threads as u64;
                std::thread::scope(|scope| {
                    for t in 0..threads as u64 {
                        let db = &db;
                        scope.spawn(move || {
                            for i in 0..per {
                                db.put(key(base + t * per + i), value()).unwrap();
                            }
                        });
                    }
                });
            })
        });
    }
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(20)
        .measurement_time(std::time::Duration::from_secs(5));
    targets = put_sequential, put_random, get_random, scan_1000, durable_put
}
criterion_main!(benches);
