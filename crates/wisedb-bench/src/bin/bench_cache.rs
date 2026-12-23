//! Block cache ke multi-threaded reads (Day 45): hot-key, uniform (sab hit) aur churn (cache se bada data).
//!
//! Baad (clock cache): `cargo run --release -p wisedb-bench --bin bench_cache`
//! Pehle (LRU):        `cargo run --release -p wisedb-bench --features cache-lru --bin bench_cache`
//!
//! Sirf `new`/`get`/`insert` use hota hai, isliye ye file Day 45 se pehle ke code par bhi compile hoti hai.

use std::hint::black_box;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use wisedb_storage::BlockCache;

// Asli data block jitna.
const BLOCK: usize = 4096;
// Uniform workload ki keys (sab cache mein aati hain).
const KEYS: usize = 4096;
// Har thread itne reads karta hai.
const OPS: usize = 1_000_000;
// p99 ke liye har itne-ve read ka waqt (har read par ghadi padhna khud bojh hai).
const SAMPLE: usize = 64;

// Kis tarah ke reads.
#[derive(Clone, Copy)]
enum Workload {
    // Sab threads ek hi block padhein.
    Hot,
    // Random key, sab cache mein.
    Uniform,
    // Random key, data cache se 2 guna: miss par insert (eviction chalti rehti hai).
    Churn,
}

// `threads` readers; (ops/s, p99) lautata hai.
fn run(workload: Workload, threads: usize) -> (f64, Duration) {
    // Thodi extra jagah, taaki uniform mein saari keys tik sakein (LRU shards mein bata hota hai).
    let cache = Arc::new(BlockCache::new(2 * KEYS * BLOCK));
    let block = Arc::new(vec![7u8; BLOCK]);
    let keys = match workload {
        Workload::Hot => 1,
        Workload::Uniform => KEYS,
        Workload::Churn => 4 * KEYS,
    };
    for i in 0..keys.min(KEYS) {
        cache.insert(1, i, Arc::clone(&block));
    }
    // Sab threads ek saath shuru hon (+1 main thread ki ghadi ke liye).
    let start = Arc::new(Barrier::new(threads + 1));
    let handles: Vec<_> = (0..threads)
        .map(|t| {
            let (cache, block, start) =
                (Arc::clone(&cache), Arc::clone(&block), Arc::clone(&start));
            std::thread::spawn(move || {
                // Har thread ka alag seed.
                let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ (t as u64 + 1);
                let mut samples = Vec::with_capacity(OPS / SAMPLE + 1);
                start.wait();
                for n in 0..OPS {
                    // xorshift.
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let i = (x % keys as u64) as usize;
                    let timer = (n % SAMPLE == 0).then(Instant::now);
                    match cache.get(1, i) {
                        Some(found) => {
                            black_box(found);
                        }
                        None => cache.insert(1, i, Arc::clone(&block)),
                    }
                    if let Some(timer) = timer {
                        samples.push(timer.elapsed());
                    }
                }
                samples
            })
        })
        .collect();
    start.wait();
    let began = Instant::now();
    let mut samples = Vec::new();
    for h in handles {
        samples.extend(h.join().expect("reader thread"));
    }
    let took = began.elapsed();
    samples.sort();
    let p99 = samples[samples.len() * 99 / 100];
    ((threads * OPS) as f64 / took.as_secs_f64(), p99)
}

fn main() {
    // Sirf label: purane code par ye feature hota hi nahi.
    #[allow(unexpected_cfgs)]
    let variant = if cfg!(feature = "cache-lru") {
        "lru"
    } else {
        "default"
    };
    println!("block cache = {variant}, {OPS} reads per thread");
    for (name, workload) in [
        ("hot-key", Workload::Hot),
        ("uniform", Workload::Uniform),
        ("churn", Workload::Churn),
    ] {
        for threads in [1, 8, 32] {
            let (ops, p99) = run(workload, threads);
            println!("{name:<8} threads={threads:<3} ops/s={ops:>12.0} p99={p99:?}");
        }
    }
}
