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
| hybrid nearest 10 + `cat` filter (10%), `cat` par index nahi | 100 | 30 | 31.2 ms | 86.7 ms |
| hybrid nearest 10 + `cat` filter (10%), `cat` par index | 100 | 102 | 9.5 ms | 14.0 ms |

- HNSW recall@10 vs exact: **99.0%** (100 random queries).
- `make ann` statement 0.07 s, par graph **pehli query par** banta hai: 4.4 s (10k x 32d, m=16, ef=100). Pehli baar bench ne ye 4.4 s HNSW ke p99 mein jod diya tha aur "build 0.1 s" dikhaya, jo galat tha; ab pehli query alag naapi jaati hai.

## Kya samajh aata hai
- **fsync hi single-write ka bottleneck hai**: ~2.9 ms/write (339/s) vs batch mein ~15k rows/s. Cluster mein ~43 writes/s (3 nodes fsync + network).
- **Index ka fayda**: 46 ms (scan) -> 2.7 ms (index), ~17x. Index lookup phir bhi 400 rows decode karta hai.
- **HNSW**: exact se ~10x tez (1.6 vs 15 ms) 99% recall par; keemat build time (4.4 s, 10k vectors) aur graph persist nahi hota (restart par dobara).
- **Hybrid: filter column par index ho to 3x tez (31 -> 9.5 ms)**. Index na ho to executor ka `plan_filter` poori table scan (10k rows decode) karta hai, aur wahi kharch hybrid ko exact (15 ms) se bhi dheema bana deta hai. Pehle maine isse galat samjha tha ("prefilter ka kharch"); asal wajah bench mein `cat` par index na hona tha. Index ke saath bhi 9.5 ms HNSW ke 1.6 ms se zyada hai (1000 matching rows par exact-prefilter chalta hai); is par tuning nahi ki.
- Limits: 20k rows / 10k vectors chhota scale hai; ek client thread; concurrent throughput naapa nahi; network gRPC overhead alag.

## Day 35: group commit + Raft apply batching (`bench_commit`)
`cargo run --release -p wisedb-bench --bin bench_commit` (Windows 11 laptop, ek hi machine, har run ek baar; numbers shor wale hain). Day 34 ka koi benchmark nahi (N/A: membership/port ka throughput se wasta nahi).

| scenario | threads | pehle (ops/s) | baad (ops/s) |
|---|---|---|---|
| txn layer: autocommit insert | 1 | 348 | 319 |
| txn layer: autocommit insert | 4 | 334 | 743 |
| txn layer: autocommit insert | 16 | 330 | **2725** |
| raft 1-node: propose insert | 1 | 116 | 111 |
| raft 1-node: propose insert | 16 | 190 | **270** |

- Concurrency par txn ~8x (16 threads): fsync ab lock ke bahar hai aur ek fsync kai commits ko cover karta hai. 1 thread par koi fayda nahi (~8% kam, run-to-run noise ke andar ya thoda overhead; maine alag se nahi naapa).
- Raft 1-node par sirf ~1.4x: Raft log ka fsync alag hai aur proposal par hi lagta hai; apply batching sirf state-machine wala fsync bachata hai. 3-node cluster ka writes/s alag naapa nahi gaya.

## Day 43: lazy pipeline (`bench_scan`)
`cargo run --release -p wisedb-bench --bin bench_scan`: 200k rows, `Executor::execute`, ek hi machine, median. "Pehle" = commit `8f60e19`.

| query | pehle | baad |
|---|---|---|
| `limit 10` | 607 ms | 0.14 ms |
| filter + `limit 10` | 638 ms | 0.41 ms |
| poora scan | 645 ms | 682 ms |

- `limit` ab scan rokta hai. Poora scan is ek run mein ~6% dheema; ye noise hai ya lazy pipeline (boxed iterators) ka kharch, maine alag se nahi naapa.
- Streaming memory (release, alag processes, ~200 MB nateeja, client padhna band): server +15 MB tak, client 8-9 MB. Dekho decision 0029.

## Day 36: async HNSW indexing (`bench_ann`)
`cargo run --release -p wisedb-bench --bin bench_ann`: 100k vectors x 32d, 16 writers (1 row per commit), 4 searchers (har search ke baad 5 ms ruk kar). Windows 11 laptop, ek run har ek ka (aakhri jodi, dono ek ke baad ek). "Pehle" = commit `8d0ac76`.

| naap | pehle | baad |
|---|---|---|
| ingest | 864 txn/s | 879 txn/s |
| search p50, ingest ke dauran | 8.3 ms | 6.0 ms |
| search p99, ingest ke dauran | 58.7 ms | 17.6 ms |
| search max, ingest ke dauran | 122 ms | 200 ms |
| recall@10 | 0.958 | 0.958 |
| search p50, ingest ke turant baad | 3.0 ms | 4.8 ms |
| search p50, full compaction ke baad | 3.7 ms | 3.0 ms |

- Faayda search p99 ka hai. Ingest nahi badha: dono mein graph insert hi seema hai (baad mein backpressure se).
- Run-to-run shor bada hai: "pehle" ke do aur runs mein ingest 901 txn/s, p99 39 ms, p50 5.9 ms, max 82 ms tha.
- Max (outlier) behtar nahi hua; wajah pata nahi (decision 0030).
- "Turant baad" wala dheemapan storage reads (verify) mein hai, compaction ke baad nahi rehta.

## Day 37: prepared statements (`bench_prepared`)
`cargo run --release -p wisedb-bench --bin bench_prepared`: process ke andar (gRPC/network nahi), ek run, 3 rows ki table.

| kaam | text ops/s | prepared ops/s |
|---|---|---|
| sirf parse / bind (point query) | 12,207 | 105,699 |
| parse / bind + execute | 10,321 | 43,086 |
| 1536-d vector query: sirf parse / bind | 53 | 115,403 |

- Vector: text 18,481 bytes, binary 6,144 bytes.
- Fayda itna bada isliye bhi ki text path dheema hai (decision 0031). Network ke saath end-to-end farq chhota hoga; wo naapa nahi.

## Day 38: admission control (`bench_admission`)
`cargo run --release -p wisedb-server --example bench_admission <clients> <seconds>`: gRPC, 80% filtered scan (2,000 rows) + 20% insert, client aur server ek hi process, process 4 logical CPUs par pin (12 mein se), 15 s, ek run. "attempt" = safal koshish; "total" = BUSY retries samet.

| inflight | clients | ok req/s | attempt p50 / p99 ms | total p50 / p99 ms | BUSY |
|---|---|---|---|---|---|
| 16 | 64 | 2251 | 25 / 98 | 25 / 98 | 0 |
| 256 | 64 | 2454 | 17 / 177 | 17 / 177 | 0 |
| 16 | 256 | 1896 | 56 / 177 | 88 / 656 | 25,087 |
| 256 | 256 | 2371 | 92 / 400 | 92 / 400 | 0 |

- 64 clients: chhota inflight p99 aadha karta hai, throughput ~8% kam.
- 256 clients: queue (64) chhoti padti hai, bahut BUSY; retries samet p99 bade inflight se kharab aur throughput ~20% kam. Fayda sirf tab hai jab client doosre node par ja sake.
