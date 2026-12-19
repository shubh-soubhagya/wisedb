# Day 12: Performance pass

## Goal
Benchmarks banao, bottleneck dhoondho, group commit aur block cache lagao, numbers README mein.

## Kya banaya
- [benches/engine.rs](../../crates/wisedb-storage/benches/engine.rs): criterion (sequential/random put, random get warm, scan 1000, durable put 1 vs 8 threads).
- `EveryN` WAL buffering (syscall bachat).
- `BlockCache` ([cache.rs](../../crates/wisedb-storage/src/cache.rs)), `SsTable::open_cached`, `DbOptions::block_cache_bytes`.
- Group commit (`EveryWrite`): `Group` state, leader/follower, `DbStats::group_syncs`.

## Numbers (pehle -> ab)
put seq 76k -> 150k; put random 59k -> ~120k; get warm 63k -> ~280k; scan 1M -> 2.1M keys/s; durable put 8 threads 345 -> 1,430 ops/s.

## Tests
- Cache: LRU eviction, capacity/zero, double insert, cached table ek block disk se ek baar, `iter()` cache nahi bharta.
- Group commit: 8 threads par syncs < writes/2, sab data restart ke baad; rotation ke saath; cache band ke saath Db.
- WAL: `EveryN` file mein N-wen append par jaata hai.
- Pehle ke saare proptests (ab cache + group commit ke saath chalte hain).

## Seekha / dhyan rakhne ki baat
- Pehla group commit design (file mein seedha likho, alag sync) Windows par kaam nahi aaya: fsync ke dauran appends bhi ruk gaye. Measure karke pata chala, `pending` buffer se theek hua.
- `EveryN` ab process crash par bhi kuch writes kho sakta hai.

## Day 13 ke liye
Config (TOML) + tracing + counters. DbOptions ke naye fields (`block_cache_bytes`, `l0_compaction_trigger`, `target_file_size`) bhi config mein.
