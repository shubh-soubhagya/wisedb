# Benchmark (Day 28)

`cargo run --release -p wisedb-bench --bin bench`. In-process (network nahi), poora raasta text -> parse -> execute, test language ke dummy words. Windows 11 laptop, release build, default options (`SyncMode::EveryWrite` = har commit par fsync), temp directory. Numbers machine par nirbhar hain; ye **ek** asli run hai (do runs mein ~5% farak dikha), koi tulna (SQLite/Postgres) nahi ki gayi.

| scenario | ops | ops/s | p50 | p99 |
|---|---|---|---|---|
| insert 1 row (autocommit, fsync) | 1000 | 339 | 2.9 ms | 4.0 ms |
| insert rows in batches of 500 | 19000 rows | 15119 rows/s | 31.9 ms/batch | 49.1 ms/batch |
| point read (pk ==) | 5000 | 13420 | 67 us | 190 us |
| filter city == (full scan, 20k rows) | 20 | 22 | 46 ms | 48 ms |
| filter city == (secondary index, 400 hits) | 200 | 355 | 2.7 ms | 4.5 ms |
| nearest 10 (exact, 10k x 32d) | 100 | 64 | 15.4 ms | 25.3 ms |
| nearest 10 (HNSW) | 100 | 568 | 1.6 ms | 2.9 ms |
| hybrid nearest 10 + filter (10% rows) | 100 | 32 | 30.2 ms | 40.6 ms |

- HNSW recall@10 vs exact: **99.0%** (100 random queries).
- `make ann` statement 0.07 s, par graph **pehli query par** banta hai: 4.4 s (10k x 32d, m=16, ef=100). Pehli baar bench ne ye 4.4 s HNSW ke p99 mein jod diya tha aur "build 0.1 s" dikhaya, jo galat tha; ab pehli query alag naapi jaati hai.

## Kya samajh aata hai
- **fsync hi single-write ka bottleneck hai**: ~2.9 ms/write (339/s) vs batch mein ~15k rows/s. Cluster mein ~43 writes/s (3 nodes fsync + network).
- **Index ka fayda**: 46 ms (scan) -> 2.7 ms (index), ~17x. Index lookup phir bhi 400 rows decode karta hai.
- **HNSW**: exact se ~10x tez (1.6 vs 15 ms) 99% recall par; keemat build time (4.4 s, 10k vectors) aur graph persist nahi hota (restart par dobara).
- **Hybrid 30 ms, exact (15 ms) se bhi dheema**: 10% filter par 1000 rows prefilter-scan + decode ka kharch HNSW ke fayde se zyada hai. Ye asli kamzori hai, optimize nahi ki.
- Limits: 20k rows / 10k vectors chhota scale hai; ek client thread; concurrent throughput naapa nahi; network gRPC overhead alag.
