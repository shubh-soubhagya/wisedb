# Day 45: Block cache bina mutex

Faisle aur seemayein: [decisions/0036](../decisions/0036-block-cache.md).

## Kya bana
- `clock_cache.rs`: clock-sweep cache, hit par sirf atomics. `BlockCache` ka API wahi; `sstable_reader` nahi badla.
- Purana LRU `lru_cache.rs` mein, `cache-lru` feature ke peeche.
- Naye metrics: `block_cache_evictions`, `block_cache_insert_retries`.
- `loom` sirf `--cfg loom` par dev-dependency.

## Tests
Behaviour tests (dono cache), BTreeMap model test, 16-thread hot-key stress, shrink-under-load, chaar loom models.

## Benchmark
`cargo run --release -p wisedb-bench --bin bench_cache` (LRU ke liye `--features cache-lru`): 1/8/32 threads par
hot-key, uniform aur churn; ops/s aur p99. Numbers yahan record nahi kiye.
