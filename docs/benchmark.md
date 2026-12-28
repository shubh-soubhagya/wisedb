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

## Days 39-52: merged code par (Dec 2026)
Sab release build, ek-ek karke, us waqt koi aur build/test nahi. Zyadatar ek hi run; laptop hai, to 10-20% farak shor maano.

### Day 39: commit pipeline (`bench_pipeline`, 3 runs; "pehle" = bd4e97b)
| scenario | pehle txn/s | baad txn/s | fsync/txn pehle -> baad |
|---|---|---|---|
| 1 client, sequential | 125*, 336, 347 | 330, 327, 328 | 1.000 -> 1.000 |
| 1 client, pipelined (100 per Execute) | 356, 357, 268 | 5584, 5675, 5692 | 1.000 -> 0.010 |
| 64 threads, alag keys | 10490, 10253, 10395 | 10415, 10748, 10680 | 0.031-0.033 -> 0.031 |

\* pehla run outlier tha. Fayda sirf pipelined client ko (~16x); sequential aur 64-thread jaise the.

### Day 40: durability (`bench_durability`, writes/s)
| threads | Strict | Async | Async max lag |
|---|---|---|---|
| 1 | 382 | 108,120 | 28 ms |
| 16 | 1,388 | 36,111 | **401 ms** |
| 64 | 7,850 | 29,952 | 36 ms |

**Dhyan:** `--async-sync-ms 10` hone par bhi lag 401 ms tak gaya, to crash mein jaane wali window 10 ms se badi ho sakti hai. Wajah abhi nahi pata.

### Day 41: ek hot row, 64 threads, 6400 increments (`bench_merge`)
| tareeka | txn/s | conflicts |
|---|---|---|
| read-modify-write (turant retry, koi backoff nahi) | 33 | 6,291,597 |
| merge | 8,660 | 0 |

### Day 44: memory accounting overhead (`bench_memory`)
100k rows scan: 296.6 ms bina seema, 293.0 ms seema ke saath. 1000 inserts ki txn: 73.1 / 71.7 ms. Overhead shor ke andar. `memory_pressure()` 141 ns.

### Day 45: block cache, ops/s (p99) (`bench_cache`)
| load, threads | LRU (pehle) | clock (baad) |
|---|---|---|
| hot-key, 1 | 5.7M (400 ns) | 18.3M (200 ns) |
| hot-key, 32 | 1.9M (132 us) | 8.5M (5.4 us) |
| uniform, 32 | 3.3M (209 us) | 19.9M (2.8 us) |
| churn, 32 | 2.2M (275 us) | 2.9M (28 us) |

### Day 46: 1M random overwrites (`bench_compaction`)
| | writes/s | put p99 | put max | aakhir mein L0 |
|---|---|---|---|---|
| pehle (bd4e97b, 1 run) | 70,330 | 35 us | 495 ms | 2 |
| baad, default (2 runs) | 73,643 / 75,416 | 41 / 31 us | 192 / 80 ms | 7 |
| baad, rate limit 32 MiB/s | 72,666 / 71,731 | 47 / 33 us | 105 / 88 ms | 7 |

Throughput lagbhag same, sabse bura stall kam. Par naya compaction aakhir mein L0 mein zyada files chhodta hai (7 vs 2): reads par asar napa nahi.

### Day 52: 100k rows, 100 users (`bench_range`, median)
| query | index nahi | (user, at desc) |
|---|---|---|
| user == + order by at desc + limit 10 | 266 ms (100k rows padhi) | 0.47 ms (10) |
| user == + at range | 232 ms (100k) | 4.1 ms (100) |

## Days 42-57: merged code (68ba8c1) par
Release build, ek-ek karke, us waqt koi aur build/test nahi. Har ek 1 run (families 2 run). Laptop hai: 10-20% farak shor maano.

### Day 42: ek hot row, 64 threads, 6400 increments (`bench_locks`)
| tareeka | txn/s | conflicts |
|---|---|---|
| optimistic (turant retry) | 45 | 3,291,162 |
| row lock | 253 | 0 |

Lock ~5.6x tez aur koi retry nahi. 253 txn/s phir bhi kam hai: andaaza ye ki har locker pichhle commit ke fsync ka intezaar karta hai (decision 0040), to ek hot row par group commit ka fayda nahi milta. Profile se verify nahi kiya. Aisi row ke liye merge operator (Day 41) behtar hai.

### Day 47-48: leveled compaction, 1M random overwrites (`bench_compaction`)
| | writes/s | put p99 | put max | write amp | space amp |
|---|---|---|---|---|---|
| leveled L0..L6 (default) | 82,666 | 29 us | 30 ms | 3.36 | 1.19 |
| purana do-level | 87,561 | 28 us | 33 ms | 3.28 | 1.19 |
| brake off | 85,332 | 28 us | 337 ms | 3.36 | 1.19 |
| rate limit 32 MiB/s | 62,067 | 51 us | 127 ms | 3.46 | 1.11 |

Itne data (~100 MB) par leveled aur do-level mein asli farak nahi; 2 GB+ (`-- 20000000`) abhi nahi chalaya.

### Decision 0042: schema guard ka kharcha (`bench_guard`, commits/s)
| threads | guard ke bina | guard ke saath |
|---|---|---|
| 1 | 117,546 | 92,324 |
| 8 | 45,417 | 46,045 |
| 64 | 23,953 | 24,599 |

Sirf single thread par ~21% kharcha; 8+ threads par shor ke andar.

### Day 49-50: compaction strategy, 1M writes, 300k keys (`bench_families`, 2 runs)
| strategy | writes/s | write amp | space amp | get |
|---|---|---|---|---|
| leveled | 60k-74k | 4.3 | 1.4-1.5 | 9.6 us |
| size-tiered | 75k-77k | 2.9 | 2.3 | 8.9 us |
| time-window | 68k-70k | 3.1 | 2.0 | 8.6-10.2 us |

Space amp = SSTable bytes / zinda data bytes.

### Day 54: nested JSON paths, 20k documents, bina index (`bench_json`)
| operation | ms/op |
|---|---|
| top-level filter | 110 |
| nested filter | 96 |
| contains filter | 92 |
| nested projection | 152 |
| partial update (by id) | 2.7 |

### Day 55: inverted index, 100k documents (`bench_inverted`)
| query | scan | index |
|---|---|---|
| rare tag (100 rows) | 346 ms | 4.7 ms |
| user == (200 rows) | 328 ms | 6.5 ms |
| rare AND common | 317 ms | 5.2 ms |
| rare OR user | 332 ms | 10.7 ms |
| common value, limit 10 | 0.36 ms | 0.87 ms |

Index build 4.6 s. Bahut common value par `limit` ke saath scan tez hai; Day 56 ka planner stats hone par scan chunta hai.

### Day 57: aggregation, 1M rows (`bench_aggregate`, median)
| query | plan | time | kam se kam work_mem |
|---|---|---|---|
| group by, 100 groups | HashAgg(SeqScan) | 2.4 s | 33 KiB |
| order by + limit 10 | TopN(SeqScan) | 2.3 s | 2 KiB |
| order by (poora sort) | Sort(SeqScan) | 4.8 s | 132 MiB |

## Async lag (decision 0056, `bench_durability`)
Windows laptop, NTFS. `async_lag_max_ms` = sabse purani bina-fsync Async write ki umar.
| haalat | lag max (ms), 1 / 16 / 64 threads |
|---|---|
| khaali machine (8+ runs) | 22-64 / 21-58 / 26-31 |
| disk par bahari load, backpressure band | 172-703 / 48-973 / 31-1132 |
| disk par bahari load, `--async-max-late-ms 100` | 36-429 / 29-424 / 96-1401 |

Load ke saath lag fsync latency hi hai (dono taraf); backpressure sirf ye pakka karta hai ki us dauran naye acks purani bina-fsync writes ke peeche na jamte jaayein. `ASYNC_MAX_LATE_MS=0` se band karke tulna.

## Hot row (decision 0055, `bench_locks -- locks`)
64 threads, 6400 increments, ek row, 3 runs.
| mode | txn/s pehle | txn/s baad | fsync/txn baad |
|---|---|---|---|
| row lock, interactive | 283-290 | 255-322 | 1.00 |
| row lock, ek script | 297-303 | 7,107-8,040 | 0.04 |
| row lock, Async | 720-795 | 3,544-3,677 | 0.02 |

## Day 59: HNSW speed flags (same graph, recall 0.95, 1 thread)

| dataset | pehle (legacy) QPS | baad (default) QPS |
|---|---|---|
| SIFT 200k, 128d L2 | 2924 | 6289 |
| DBpedia 50k, 1536d cosine | 1013 | 1686 |

Ryzen 5 5500U; poora setup aur ablation docs/vector-research.md.

## Day 60: HNSW poore dataset par (1 thread) aur parallel build

| dataset | recall | pehle (legacy) QPS | baad (default) QPS |
|---|---|---|---|
| SIFT1M, 128d L2 | 0.95 | 1607 | 4794 |
| DBpedia 100k, 1536d cosine | 0.95 | 980 | 1939 |
| GloVe-100 1.18M, 100d | 0.90 | 279 | 733 |

Build (SIFT 200k subset): 1 thread 118.9 s, 4 threads 37.7 s, 12 threads 17.8 s. Ryzen 5 5500U; setup, reorder, `ef`
auto-tune aur grid docs/vector-research.md "Day 60".

## Day 61: HNSW checkpoint file (`bench_ann_load`, SIFT 100k, 128d L2)

| | waqt | recall@10 (ef 64) |
|---|---|---|
| restart, file nahi: poora build | 11.52 s | 0.9935 |
| restart, file se (3 runs) | 0.29 / 0.36 / 0.35 s | 0.9935 |
| checkpoint likhna (67.2 MB) | 0.46 s; us dauran sabse lambi search 3.4 ms | - |
| 30% delete: log lagana + cleanup | 7.75 s; graph 81.8 -> 57.3 MB | 0.9910 -> 0.9935 |

Waqt = restart ke baad pehli search. Build aur cleanup ka ek-ek run. Ryzen 5 5500U, battery par (31%), OS page cache garam.

## Day 62: vector quantization (`docs/vector-research.md` "Day 62")

Graph + RAM wale f32 se rerank, 1 thread, recall 0.95 (GloVe 0.90). Bracket mein graph bytes/vector (rerank ke f32 alag).

| dataset | f32 | sq8 x4 | pq beam | binary beam |
|---|---|---|---|---|
| SIFT1M, 128d L2 | 3772 (689) | 4910 (305) | 4604 (209) | 699 (201) |
| DBpedia 100k, 1536d cosine | 1914 (6321) | >=2653 (1717) | 1379 (581) | 4239 (382) |
| GloVe-100 1.18M, 100d | 766 (625) | 999 (281) | 807 (206) | 0.90 nahi mila (205) |

DB ke andar rerank storage se hota hai: 100k rows, `ef` 160 par f32 -> sq8: SIFT 347 -> 1433 QPS (817 -> 433 bytes/vector RAM),
DBpedia 112 -> 333 QPS (6449 -> 1845). Recall barabar. Ryzen 5 5500U, charger par, cache garam.

## Day 63: filter ke saath vector search (`docs/vector-research.md` "Day 63")

DB ke andar, SIFT 100k f32, 1 thread, `k` 10, recall >= 0.95, indexed column par `==`. "Pehle" = Day 56-62 ka planner jo raasta
chunta (10,119 matching rows tak exact, warna filtered graph); "ab" = Day 63 ka planner. Dono QPS isi run ke hain: chune hue raaste ki
raftaar, parser / executor ke bina (poore statement ka end-to-end waqt alag se naapa nahi).

| filter (bejod) | pehle | ab | partition column ke saath |
|---|---|---|---|
| 0.1% | 293 (exact) | 293 (exact) | 5988 |
| 1% | 34 (exact) | 157 (filtered graph) | 3663 |
| 5% | 7.2 (exact) | 166 (nazdeeki rows par filter) | 2717 |
| 20% | 25 (filtered graph) | 515 (nazdeeki rows par filter) | 3436 |
| 50% | 10 (filtered graph) | 1894 (nazdeeki rows par filter) | 3226 |

Partition ki RAM +8 bytes/vector (817 -> 825). Bina filter ki search ki raftaar wahi: SIFT 200k, `ef` 80, teen runs 4159 / 4113 / 4189
-> 4184 / 4163 / 4191 QPS, recall 0.9908 dono. Ryzen 5 5500U, charger par, cache garam.

## Day 64: IVF-Flat vs HNSW (`docs/vector-research.md` "Day 64")

Sirf index, 1 thread QPS (p99 ms):

| dataset | index | build s | bytes/vector | recall 0.90 | 0.95 | 0.99 |
|---|---|---|---|---|---|---|
| SIFT1M | ivf (nlist 4000) | 33 | 558 | 1242 (1.4) | 857 (1.9) | 425 (3.7) |
| SIFT1M | hnsw f32 | 177 | 689 | 5816 (0.3) | 3760 (0.4) | 1764 (0.8) |
| SIFT1M | hnsw sq8 x4 | 177 | 305 | - | 4937 (0.3) | 2353 (0.7) |
| DBpedia 50k | ivf (nlist 894) | 10 | 6290 | 924 (1.6) | 451 (3.1) | - |
| DBpedia 50k | hnsw f32 | 36.5 | 6321 | 3162 (0.6) | 2046 (0.8) | 772 (2.1) |

DB ke andar SIFT 50k par (ek run) ulta: recall ~0.96 par IVF 3755 QPS, HNSW f32 ~2600, kyunki HNSW saare `ef` candidates storage se
jaanchta hai. Drift (SIFT1M, aadha data naye clusters ka): recall wahi, QPS 4-5 guna kam, retrain 31 s mein theek. Ryzen 5 5500U; SIFT1M
charger par, baaki battery par.

## Phase P, Kaam B: Async commit threads ke saath (`bench_durability`, decision 0061)

Machine: Ryzen 5 5500U (6C/12T), 16 GB, NVMe MTFDKBA512TFK, Windows 11, charger par. 100 byte values, 1.5 s per config, 3 runs baari-baari
se (pehle / ab / ab / pehle ...), khaali machine. Median [min-max].

| threads | pehle writes/s | ab writes/s | p50 us | p99 us |
|---|---|---|---|---|
| 1 | 115,119 [108,329-117,619] | 134,033 [125,690-134,366] | 7.6 -> 6.6 | 22.2 -> 18.0 |
| 4 | 71,524 [69,839-75,496] | 228,340 [220,740-238,828] | 51.2 -> 13.4 | 168 -> 98 |
| 16 | 37,197 [36,383-38,382] | 199,261 [195,749-220,595] | 418 -> 28.6 | 936 -> 376 |
| 64 | 36,526 [34,462-36,610] | 205,122 [190,871-210,000] | 1733 -> 145 | 3697 -> 1373 |

Pehle threads badhane par raftaar girti thi; ab 4 threads ke baad ~200k par tikti hai. 4 se aage ab bhi nahi badhti: `write` lock (seq + WAL
order) ek hi hai, aur flush likhne walon se dheema hai.

**Keemat:** sabse lambi ek commit 16 / 64 threads par 4-8 ms se 65-180 ms (writers flush ka intezaar karte hain; pehle itna tez likhte hi nahi the).

**Khula sawaal: Async lag ka spike. Wajah abhi naapi nahi.** Screening ke ek run mein (machine par kisi aur ka test bhi chal raha tha) naye
code ka `async_lag_max_ms` 1 / 4 / 16 threads par 330 / **588** / 347 aur raftaar 46k / 53k / 53k rahi; us dauran sirf 6-13 fsync/s hue
(aam taur par ~63). Usi binary ke baaki do runs 31-67 ms par. Upar wale khaali-machine runs ka sabse bada lag:

| threads | 1 | 4 | 16 | 64 |
|---|---|---|---|---|
| pehle (ms) | 46 | 40 | 138 | 28 |
| ab (ms) | 34 | 31 | 34 | 202 |

Purana `write` lock wala code bhi 535 ms tak gaya (sirf naya wakeup, usi screening mein), isliye shak dheemi disk par hai; par disk ka
waqt aur syncer ki apni deri alag-alag naapna baaki hai (`write-timers` build ab dono chhaapta hai). Tab tak "loss window lambi nahi hui"
saabit nahi maana jaaye. Loss window ka code (0056) nahi badla.

## Day 68: naya node snapshot se (`scripts/snapshot/join.py`)

Do alag `wisedb-server` processes, gRPC loopback, release build, 6500 Raft entries (leader ka log kat chuka). Waqt = naye process ke
start se voter banne tak. RAM = is dauran sabse zyada working set. "Pehle" = Day 63 ka binary (poora JSON).

| data | binary | juda | leader RAM | naye node ki RAM |
|---|---|---|---|---|
| 20 MB (19,500 rows) | pehle | 9.4 s | 465 MB | 390 MB |
| 20 MB | ab | 1.0 s | 18 MB | 16 MB |
| 52 MB (52,000 rows) | pehle | nahi juda (75 s baad roka) | 1247 MB | 14 MB |
| 520 MB (520,000 rows) | ab | 12.2 s | 32 MB | 28 MB |

Join se pehle leader ki RAM 13-58 MB thi. Har case ka ek hi run, Ryzen 5 5500U, battery par (18%), tukda 1 MiB. Asli network par
naapa nahi: tukde ek ke baad ek jaate hain, isliye RTT badhne par waqt badhega.

## Non-improved items: diagnosis + fix

### Kaam C: poore table ka scan (`bench_full_scan`, decision 0058)

Windows 11 Home, Ryzen 5 5500U (6 core / 12 thread), 16 GB, NVMe SSD (Micron MTFDKBA512TFK). Saare numbers **ns/row**: 3 alag process
ke median ka median, bracket mein min-max. "base" = commit 7373766. Row: `id`, `v`, 60 byte ka text; 20 columns mein baaki int / text /
float. Query: `count(*)`, `sum(v)`, `v = 3` (10% rows, bina index), poori rows, `group by v`.

**Diagnosis:** waqt heap allocation mein ja raha tha (ek row par key ki kai copies, value, `Vec<Datum>`, har text column). 200k x 3 columns par
`Db::scan` 377, + MVCC 899, + Txn 940 ns/row; baaki decode aur executor.

**Pehle / baad (charger par; "baad" = saare rakhe hue options, A/B binary mein flags se):**

| table | | count | sum | filter | poori row | group by |
|---|---|---|---|---|---|---|
| 3 col, 25k, garam | pehle | 1133 (1120-1187) | 2303 (2284-2545) | 2224 (2195-2279) | 2232 (2183-3597) | 2832 (2779-3061) |
| 3 col, 25k, garam | baad | 380 (369-416) | 631 (615-660) | 684 (668-801) | 896 (882-1154) | 819 (800-1312) |
| 3 col, 200k, garam | pehle | 927 (909-930) | 2237 (2042-2539) | 2286 (2005-2495) | 2101 (2004-2471) | 2577 (2553-2633) |
| 3 col, 200k, garam | baad | 251 (250-323) | 511 (494-561) | 597 (543-668) | 823 (777-835) | 710 (688-861) |
| 20 col, 200k, garam | pehle | 1575 (1574-1589) | 5031 (5020-5042) | 5123 (5104-5198) | 5207 (5186-5264) | 5612 (5552-5622) |
| 20 col, 200k, garam | baad | 558 (555-577) | 1182 (1156-1197) | 1263 (1253-1291) | 2430 (2424-2474) | 1370 (1356-1399) |
| 3 col, 1000k, garam | pehle | 1187 (1186-1245) | 2372 (2355-2388) | 2328 (2316-2356) | 2312 (2298-2323) | 2873 (2855-2919) |
| 3 col, 1000k, garam | baad | 403 (397-409) | 660 (659-665) | 703 (699-735) | 942 (921-951) | 849 (845-853) |
| 20 col, 1000k, garam | pehle * | 1740 (1740-1761) | 5499 (5470-6089) | 5705 (5550-5955) | 5864 (5731-6213) | 6438 (6360-6451) |
| 20 col, 1000k, garam | baad | 694 (663-867) | 1324 (1314-1512) | 1433 (1417-1475) | 3158 (3096-3643) | 1573 (1542-1738) |
| 3 col, 1000k, thanda | pehle * | 1221 (1221-1263) | 2527 (2493-2690) | 2433 (2393-2464) | 2410 (2375-2416) | 2952 (2948-3010) |
| 3 col, 1000k, thanda | baad | 437 (435-437) | 687 (685-694) | 748 (740-750) | 1009 (1003-1020) | 875 (870-891) |
| 20 col, 1000k, thanda | pehle * | - | 6017 (5818-6068) | - | 5719 (5622-6197) | - |
| 20 col, 1000k, thanda | baad | - | 1410 (1382-1523) | - | 3092 (3086-3241) | - |

`*` = A/B binary, saare flags band (asli base se ~0-18% dheemi ho sakti hai). 25k rows memtable mein, baaki ek SSTable level mein. "Thanda" = DB dobara
khola aur SSTables OS cache se nikaali (Windows par unbuffered open se; disk tak pahuncha ya nahi, alag se verify nahi kiya).

**Aakhri code (main 29a7eeb par), base 29a7eeb ke saamne:**

Do round, dono binaries baari-baari; round 1 battery par (BatteryStatus 1, 48%), round 2 charger par: isliye min-max chaude hain.

| table | | count | sum | filter | poori row | group by |
|---|---|---|---|---|---|---|
| 3 col, 1000k, garam | pehle | 2067 (1448-2687) | 3000 (2916-3085) | 3987 (3159-4816) | 3093 (2433-3753) | 3779 (3013-4546) |
| 3 col, 1000k, garam | baad | 464 (448-480) | 752 (719-785) | 738 (695-782) | 1304 (1198-1411) | 1082 (1064-1100) |
| 20 col, 1000k, garam | pehle | 2884 (1910-3859) | 7120 (5154-9086) | 7461 (5252-9670) | 7712 (5513-9911) | 7006 (5697-8315) |
| 20 col, 1000k, garam | baad | 669 (645-694) | 1364 (1265-1463) | 1692 (1331-2054) | 2826 (2779-2874) | 1418 (1417-1420) |

**Pehle wale do round (dono battery par), base 7373766; tab ka code aakhri jaisa hi tha:**

| table | | count | sum | filter | poori row | group by |
|---|---|---|---|---|---|---|
| 3 col, 25k, garam | pehle | 1392 (1166-1698) | 2599 (2467-3344) | 3124 (2374-3582) | 3115 (2407-3853) | 3661 (3111-4125) |
| 3 col, 25k, garam | baad | 446 (384-524) | 719 (621-866) | 754 (658-877) | 931 (894-1359) | 948 (817-1154) |
| 3 col, 200k, garam | pehle | 1199 (1010-1248) | 2623 (2466-2760) | 2640 (2230-2660) | 2486 (2282-2589) | 3206 (2949-3222) |
| 3 col, 200k, garam | baad | 272 (251-284) | 552 (514-559) | 640 (553-704) | 942 (793-1084) | 898 (749-976) |
| 20 col, 200k, garam | pehle | 1858 (1847-1870) | 6072 (6043-6102) | 6221 (5759-6683) | 6396 (6177-6615) | 6823 (6591-7055) |
| 20 col, 200k, garam | baad | 653 (648-658) | 1403 (1381-1425) | 1585 (1508-1662) | 3220 (2886-3555) | 1626 (1624-1628) |
| 3 col, 1000k, garam | pehle | 1389 (1357-1422) | 2897 (2895-2900) | 2852 (2818-2886) | 2912 (2849-2976) | 3779 (3693-3865) |
| 3 col, 1000k, garam | baad | 482 (465-500) | 740 (727-754) | 795 (771-820) | 1054 (1048-1060) | 943 (938-949) |
| 20 col, 1000k, garam | pehle | 1806 (1763-1849) | 6047 (6017-6077) | 6113 (6109-6117) | 6535 (6410-6660) | 6666 (6642-6690) |
| 20 col, 1000k, garam | baad | 795 (787-804) | 1453 (1404-1503) | 1571 (1571-1572) | 3257 (3219-3295) | 1754 (1690-1819) |
| 3 col, 1000k, thanda | pehle | 1484 (1435-1534) | 2895 (2878-2912) | 2881 (2786-2976) | 2856 (2831-2881) | 3501 (3357-3645) |
| 3 col, 1000k, thanda | baad | 519 (496-543) | 813 (806-821) | 822 (795-849) | 1124 (1107-1141) | 1033 (1030-1037) |
| 20 col, 1000k, thanda | pehle | 1930 (1928-1932) | 6204 (6144-6265) | 6575 (6336-6814) | 6501 (6463-6539) | 7594 (7546-7642) |
| 20 col, 1000k, thanda | baad | 1043 (1038-1048) | 1624 (1557-1692) | 1656 (1624-1688) | 3485 (3445-3525) | 1860 (1829-1891) |

| 2-4 runs (battery aur charger) | pehle | baad |
|---|---|---|
| `bench_aggregate` group by, 1M | 2717 ms (2662-2771) | 1083 ms (1070-1096) |
| top-10 | 2680 ms (2674-2686) | 1660 ms (1654-1667) |
| poora sort | 5397 ms (5285-5509) | 4429 ms (4389-4469) |
| `bench_scan` poora scan, 200k | 598 ms (514-721) | 231 ms (183-413) |

`get_row` p50 / p99 (µs, 1M x 3 columns, battery): 23.7 / 88.9 -> 19.1 / 73.2.

**Chhoti queries (`bench_scan`, 200k rows, charger par, 6 baari-baari jode, kram har baar ulta; laptop garam hokar dheema hua, isliye jode
dekho):** `limit 10` 223 (198-238) -> 205 (143-211) µs, `filter + limit 10` 556 (350-608) -> 333 (217-341) µs, poora scan 849 (493-1042) ->
353 (182-380) ms. Har jode mein baad wala tez ya barabar.

**Options (charger par, 200k rows).** "Akela" = sirf ye option on (base jaisi binary par, pehli line). "Iske bina" = saare rakhe hue options, bas ye band:
jitna zyada, utna option ka hissa.

| option | akela: sum, 3 col | akela: sum, 20 col | iske bina: sum, 3 col | iske bina: sum, 20 col | sabse bada farq (iske bina) | faisla |
|---|---|---|---|---|---|---|
| (kuch nahi / sab) | 2636 (2112-11766) | 5939 (5607-5994) | 511 (494-561) | 1182 (1156-1197) | - | - |
| C1 projection | 1604 (1483-1985) | 2610 (2573-2618) | 768 (749-958) | 2404 (2379-2433) | sum(v), 20 col, 200k: +103% | rakha |
| C2 text theek size + values move | 1694 (1577-2024) | 4476 (4036-4485) | 505 (497-557) | 1193 (1187-1216) | full fetch, 3 col, 200k: +69% | rakha |
| C2 zero-copy key / value | 1965 (1826-2065) | 5248 (5231-5268) | 879 (854-919) | 1573 (1554-1586) | count, 3 col, 200k: +152% | rakha |
| C2 key hi mat banao | 2272 (2011-2501) | 5901 (5514-5963) | 673 (659-768) | 1377 (1342-1397) | count, 3 col, 200k: +60% | rakha |
| C2 aggregate ke tay column + key buffer | 2477 (1996-2620) | 5914 (5427-5917) | 734 (720-805) | 1430 (1419-1475) | group by v, 3 col, 200k: +70% | rakha |
| C2 row buffer dobara (C1 ke saath) | 1716 (1491-1991) | 2720 (2593-2737) | 601 (592-1549) | 1331 (1292-1381) | filter v==3, 3 col, 200k: +22% | rakha |
| C3 memtable batches | 2441 (2104-2606) | 5889 (5591-6003) | 510 (497-563) | 1173 (1172-1224) | count, 3 col, 25k: +109% | rakha |
| C4 MVCC fast path | 2660 (2008-3182) | 6178 (5438-6191) | 949 (845-963) | 1580 (1574-1591) | count, 3 col, 200k: +150% | rakha |
| C4 merge: ek hi source | 2510 (2067-2706) | 5624 (5466-5974) | 566 (563-3528) | 1261 (1238-1267) | count, 3 col, 200k: +28% | rakha |
| C5 readahead | 2513 (2097-2601) | 5222 (5172-5231) | 529 (499-553) | 1506 (1504-1513) | count, 20 col, 200k: +59% | rakha |
| C3 executor mein 1024-row batches (sabke upar) | - | - | 794 (614-3848) | 1387 (1352-1440) | count, 3 col: 0%; sum(v), 3 col: +55% | **hataya** |
| `memchr` (sabke upar) | - | - | 581 (473-2839) | 1161 (1152-1211) | filter v==3, 3 col: -9%; sum(v), 3 col: +14% | **hataya** |

Aakhri column mein "sab on" se farq; hataye gaye options ke liye sabse achha aur sabse bura.

**Lakshya < 500 ns/row:** sirf `count` par mila (3 columns). `sum` 3 columns par 500 ke aas-paas; poori row, filter, group by aur 20 columns par nahi
mila. Bacha hua kharcha storage + MVCC + Txn (~430 ns/row) aur har maange hue text ka allocation hai; isse neeche jaane ke liye shayad columnar layout chahiye (naapa nahi).

### Kaam A: safe (Strict) writes (`bench_fsync`, `bench_durability --levels strict`, decision 0062)

Windows 11 Home, Ryzen 5 5500U (6C/12T), 16 GB, NVMe SSD (Micron MTFDKBA512TFK). 3 runs, **median** [min-max], khaali machine
(`QUIET` lock). Round 1 battery par (35%), round 2 charger par.

**Hadd (physics):** 1 client ka Strict txn/s ≈ 1 / fsync waqt. Yahan fsync ~2.7 ms, to ~365/s. Isse upar sirf tez disk ya
sasta fsync le ja sakta hai; ye bug nahi hai.

**Disk akeli (`bench_fsync`, 4 KiB x 1000):**

| raasta | Windows ops/s | p50 / p99 us | Linux (WSL2 ext4) ops/s | p50 / p99 us |
|---|---|---|---|---|
| append + `sync_all` | 365 [351-392] | 2687 / 3470 | 104 [75-107] | 9343 / 14334 |
| append + `sync_data` (A1) | 378 [377-391] | 2605 / 3252 | 108 [104-115] | 9105 / 11918 |
| preallocated + `sync_all` (A2) | 378 [365-391] | 2601 / 3117 | 119 [116-121] | 8343 / 10263 |
| preallocated + `sync_data` (A1 + A2) | 363 [357-388] | 2721 / 3356 | **288** [279-295] | 3435 / 4147 |
| append + write-through (A4) | 2690 [2441-2936] | 327 / 771 | - | - |
| preallocated + write-through (A4) | 6116 [5806-6409] | 141 / 309 | - | - |

- **A1 / A2 Windows par:** 4% se kam, nahi apnaya.
- **Linux par A1 + A2 saath mein 2.7x** (akele akele 4% aur 14%). Engine mein **nahi banaya**: WSL mein cargo nahi, to asli
  WisedB bench aur crash tests Linux par chala nahi sakte, aur WSL2 ki virtual disk asli Linux disk nahi. Khula kaam.
- **A4 write-through:** 7-17x, par durable tabhi jab disk ka write cache power-safe ho (aam laptop SSD par nahi maana ja
  sakta). Sirf record kiya; engine mein nahi.
- **A5 (lock ke bahar kaam):** pehle se theek. Encode `write` lock se pehle, aur leader `pending` `take` karke write + fsync
  bina kisi lock ke karta hai. Koi badlav nahi.

**A3 commit delay (`COMMIT_DELAY_US`, `commit_siblings` 4), txn/s:**

| round | threads | 0 (pehle) | 50 us | **200 us** | 500 us |
|---|---|---|---|---|---|
| 1 | 1 | 357 [45-369] | 364 [362-378] | 356 [131-360] | 351 [59-371] |
| 1 | 16 | 2870 [412-2885] | 3694 [3669-3758] | **4024** [1258-4115] | 3616 [2171-3717] |
| 1 | 64 | 10101 [2854-10472] | 11734 [10971-11764] | **11318** [11017-11580] | 12518 [12220-12673] |
| 2 | 4 | 779 [678-806] | 794 [755-831] | 812 [777-821] | - |
| 2 | 8 | 1390 [161-1394] | 1655 [1629-1730] | **1859** [1842-1912] | - |
| 2 | 16 | 2841 [2558-2880] | 3263 [2375-3284] | **3543** [3457-3561] | - |
| 2 | 64 | 10108 [10001-10189] | 10689 [1395-11089] | **11674** [11669-11876] | - |

p99 (us) aur fsync/txn, median:

| round | threads | p99: 0 / 50 / 200 / 500 | fsync/txn: 0 / 50 / 200 / 500 |
|---|---|---|---|
| 1 | 1 | 5092 / 3409 / 4151 / 4540 | 1 / 1 / 1 / 1 |
| 1 | 16 | 7289 / 6910 / 6487 / 8673 | 0.123 / 0.093 / 0.084 / 0.085 |
| 1 | 64 | 8581 / 7509 / 8882 / 8219 | 0.031 / 0.027 / 0.026 / 0.022 |
| 2 | 4 | 9362 / 7192 / 7324 / - | 0.444 / 0.450 / 0.436 / - |
| 2 | 8 | 7788 / 7440 / 6905 / - | 0.243 / 0.204 / 0.178 / - |
| 2 | 16 | 7556 / 7951 / 7745 / - | 0.123 / 0.105 / 0.092 / - |
| 2 | 64 | 8892 / 8454 / 8243 / - | 0.031 / 0.028 / 0.026 / - |

Min wale bahut chhote numbers ek-ek run ke disk stall hain (us run mein fsync/s hi gir gaya), isliye median.

**Jeeta: 200 us (naya default).** 8 / 16 / 64 threads par +34% / +25% / +15% (round 1: 16 par +40%, 64 par +12%), p99 3.5% se
zyada kharab nahi, 1 aur 4 threads par farq nahi. 50 us round 2 mein 64 par sirf +6%; 500 us par 16 threads ka p99 19%
kharab. `--commit-delay-us 0` se band. **Naapa nahi:** tez disk (fsync < 1 ms) aur Linux par commit delay.

### Kaam E: single-thread schema guard ka kharcha

Decision 0042 wala ~21% ab nahi dikhta. Wahi laptop, battery par, 3 runs median [min-max]:

| bench | threads | guard ke bina | guard ke saath | farq |
|---|---|---|---|---|
| `bench_guard` (Async) | 1 | 121,527 [119,125-133,695] | 118,234 [99,410-124,324] | -2.7% |
| `bench_guard` (Async) | 8 | 240,860 [231,785-244,621] | 232,326 [228,755-237,592] | -3.5% |
| `bench_guard` (Async) | 64 | 219,299 [215,501-220,114] | 220,800 [218,098-223,149] | +0.7% |
| `bench_durability` Strict (`--guard`) | 1 | 358 [356-381] | 366 [360-367] | shor ke andar |

Strict par p50 2681 -> 2682 us; p99 ka median 3415 -> 4284 us, par runs 3164-4593 tak hilte hain (disk). 5% ki seema ke
andar, isliye E1 / E2 ka code nahi joda. 1 thread ke Async runs khud ~20% hilte hain.

## Phase P, Kaam D: vector ingest

`cargo run --release -p wisedb-bench --bin bench_ann_ingest -- <base.fvecs> 100000 <writers>`. Indexer ab plan saath banata hai:
SIFT 100k par searchable raftaar 1.7-1.9 guna, 8 writers par lag 17.7 -> 0.5 s, recall barabar. Table aur kami: decision 0067.
