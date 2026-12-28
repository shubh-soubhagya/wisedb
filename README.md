# WiseDB

Rust mein bana ek hybrid multi-model database (learning project): LSM storage + MVCC transactions + relational / wide-column / document / key-value + vector search (HNSW) + hybrid queries + gRPC server aur CLI + Raft replication. Query language ke shabd aap khud tay karte hain (`lang/wisedb.lang.toml`).

## Status (Day 29, 1-month plan ka lagbhag poora)

| Hissa | Kya hai |
|---|---|
| MemTable | Lock-free skiplist, tombstone deletes |
| WAL | crc32 records, crash-safe replay, `SyncMode` |
| SSTable | Checksummed blocks, index, Bloom filter, footer |
| Engine (`Db`) | put/get/delete/batch, background flush, manifest, recovery |
| Scan | Lazy k-way merge (`MergeIterator`) over MemTables + SSTables |
| MVCC | `MvccDb`: versioned keys, `get_at` / `scan_at` / `write_batch_at` |
| Transactions (`wisedb-txn`) | Snapshot isolation, optimistic write-write conflict check, atomic commit |
| Snapshots + GC | `TxnManager::snapshot()`, watermark se purane versions compaction mein hatte hain |
| Performance | Group commit, block cache, EveryN buffering, criterion benchmarks |
| Config + metrics | `DbOptions` TOML se (`wisedb.example.toml`), `tracing` logs, `Db::metrics()` counters |
| Data model (`wisedb-model`) | Key encoding, schemas, catalog; `ModelStore`: relational (+ secondary index), wide-column, document, sab transaction mein; vectors + exact top-k search; HNSW graph (`Hnsw`, `FlatIndex`) ya IVF lists (`Ivf`, Day 64) ya disk par Vamana graph (`DiskIndex`, Day 65), `ModelDb`/`ModelTxn` se transactional ANN search, hybrid (filter + vector) query |
| Command layer (`wisedb-lang`) | `Op` enum, language TOML (command words tum bharte ho), generic parser |
| Executor (`wisedb-exec`) | `Executor::execute(session, op)`: auto-commit ya `Begin`/`Commit`, planner, exact/ANN/hybrid `Nearest` |
| Server + CLI (`wisedb-server`, `wisedb-cli`) | gRPC `Execute(text)`, sessions, REPL: `wisedb-server --data d1 --lang <file>`, `wisedb-cli --lang <file>` |
| Replication (`wisedb-raft`) | openraft: 3-node cluster (`--id N --peers ...`), writes majority commit, leader failover, snapshot catch-up (files, tukdon mein, apne connection par), atomic transactions, tunable consistency (STRONG linearizable / EVENTUAL) |
| Compaction | L0 -> L1 (sorted, non-overlapping), tombstones drop, atomic manifest edit |
| Bench + demo (`wisedb-bench`) | `bench` (8 scenarios), `demo` (articles app); numbers [docs/benchmark.md](docs/benchmark.md) mein |

## Jaldi shuru karo (PowerShell)

Aapki language file `lang/wisedb.lang.toml` ek khaali template hai (42 `{{...}}` bharne hain); jab tak bharti nahi, server/CLI start nahi honge. Tab tak test language (dummy words `kw_*`) se aazma sakte ho:

```powershell
# demo app (in-process) aur benchmark
cargo run --release -p wisedb-bench --bin demo
cargo run --release -p wisedb-bench --bin bench

# server + CLI (do terminal); optional: --session-idle-secs 300 --txn-max-secs 300
#   limits: --request-timeout-secs 30 --max-result-rows 100000 --max-inflight (cores*4) --drain-secs 10
cargo run --release -p wisedb-server -- --data data1 --lang lang/test.lang.toml
cargo run --release -p wisedb-cli -- --lang lang/test.lang.toml            # REPL; script: -f file

# security (token + TLS): dekho docs/concepts/security.md
#   server: --auth-token-file token.txt --tls-cert srv.pem --tls-key srv.key
#   cli:    --addr https://127.0.0.1:7878 --ca-file ca.pem --token-file token.txt
# bina token ke server sirf 127.0.0.1 par chalta hai (non-loopback par --insecure chahiye)

# 3-node cluster (teen terminal, lowest id cluster initialize karta hai); node address = peer#client
cargo run --release -p wisedb-server -- --data d1 --lang lang/test.lang.toml --id 1 --addr 127.0.0.1:7801 --peer-addr 127.0.0.1:7901 --peers 1=127.0.0.1:7901#127.0.0.1:7801,2=127.0.0.1:7902#127.0.0.1:7802,3=127.0.0.1:7903#127.0.0.1:7803
# naya node: khaali --data ke saath --id 4 --addr .. --peer-addr .. --join <kisi node ka peer addr>
# optional: --apply-sync none|batch|every (default batch; none: state-machine WAL band, Raft log hi WAL), peer mTLS: --peer-tls-cert/--peer-tls-key/--peer-tls-ca
# streaming/cursors: --stream-chunk-rows 1000 --stream-chunk-bytes 1048576 --stream-buffer-chunks 4 --stream-timeout-secs 600
#   --stream-idle-secs 30 --cursor-idle-secs 60 --max-cursors 8 --max-fetch-rows 100000 (CLI khud streaming use karta hai)
# prepared statements: language file mein [meta] param set karo; CLI: --param int:5 --param text:abc (script mode); --max-prepared 256
# admission: --max-inflight (default cores*4) --max-inflight-reads/-writes --max-queued (inflight*4) --queue-timeout-ms 50; bhara ho to BUSY
# memory: --memory-budget (RAM ka 50%) --work-mem 64M --max-txn-bytes 64M; stats statement {{KW_MEMORY_STATS}}
# storage: --max-wal-age-secs 300 --max-wal-bytes 67108864 --compaction-threads 1 --l0-compaction-trigger 4 --l0-slowdown-trigger 12 --l0-stop-trigger 20 --compaction-rate-mb 0 --max-manifest-mb 4
# levels: --max-levels 7 --l1-bytes 67108864 --level-multiplier 10 (data L2+ tak pahunchne ke baad purana binary nahi khol sakta: manifest v3)
# JSON paths: filter (==, <, >, contains, exists), projection aur partial update; placeholders {{PATH_SEP}} {{OP_CONTAINS}} {{OP_EXISTS}}
# inverted index: JSON paths aur array elements par == aur contains bina full scan; placeholder {{KW_CREATE_INVERTED_INDEX}}
# planner: table stats + cost-based access path, EXPLAIN; placeholders {{KW_ANALYZE}} {{KW_EXPLAIN}}
# TTL: table default ya per-insert; expired data har read path se gayab, compaction baad mein hataati hai; --tombstone-ratio --tombstone-min-age-secs; placeholder {{KW_TTL}}
# aggregation: group by, having, count / sum / avg / min / max, order by (top-n), limit, offset; placeholders {{KW_GROUP_BY}} {{KW_HAVING}} {{KW_OFFSET}} {{KW_AS}} {{FN_COUNT}} {{FN_SUM}} {{FN_AVG}} {{FN_MIN}} {{FN_MAX}}
# Column families: har table apni compaction strategy chun sakti hai (leveled / size-tiered / time-window); server flag --twcs-window. placeholders {{KW_COMPACTION}} {{KW_WINDOW}} {{KW_LEVELED}} {{KW_SIZE_TIERED}} {{KW_TIME_WINDOW}}
# durability: --durability strict|periodic --async-sync-ms 10 (table/session/request level: Strict ya Async)
# row locks: transaction ke andar {{KW_LOCK_ROWS}}; --lock-wait-ms 5000. Cluster mode mein nahi.
# vector indexer: --ann-max-delta 1000 (isse zyada badlav graph mein lagne baaki hon to vector commits dheere)
```

Phir REPL mein, jaise: `kw_make kw_tbl users ( id t_int, name t_text ) kw_key ( id );`

## Maloom limits

- Production se pehle ka kaam: [docs/production-gaps.md](docs/production-gaps.md) (P0 ho chuka: apply fail-stop, parser depth limit, session expiry).
- Auth sirf ek shared token (user/role nahi), mTLS nahi, `session_id` client banata hai; Raft RPC client wale port par (token se protected).
- Cluster membership fixed (node jodna/hatana nahi); cluster mode mein transaction ke andar read sirf writes se pehle (commit par jaanch, decision 0057).
- Cluster mein ~43 sequential writes/s (3 nodes par fsync); single node ~340 autocommit writes/s, ~15k rows/s batch mein.
- HNSW graph `<data>/ann/*.hnsw` mein checkpoint hota hai (50k badlav ya 5 minute). Pehle checkpoint se pehle, ya file kharab ho to, restart ke baad pehli query par poora build.
- Vector index quantization (`sq8` / `pq` / `binary`): f32 sirf disk par rehta hai, RAM mein codes. Build aur retrain ke dauran poore f32 thodi der RAM mein aate hain.
- Bina index wale filter par poori table scan hoti hai. Vector search mein stats hon aur filter ~0.1% se bada ho to nahi: nazdeeki rows par seedha filter (decision 0054).
- Vector index ka partition column (`{{KW_PARTITION_BY}}`) sirf `column == value` par tez hai; bina us shart ki search har partition ke graph mein chalti hai.
- IVF vector index (`{{KW_IVF}}`, decision 0059) mein partition column aur quantization nahi. Bahut purani transaction (uske baad 4,096+ vector badlav) ki search poori table par exact chalti hai: sahi, par dheemi.
- DiskANN vector index (`{{KW_DISKANN}}`, decision 0065): graph aur f32 vectors disk par, RAM mein PQ codes. Naye vectors 20% (kam se kam 2,000) hote hi poori file dobara banti hai; partition column, quantization aur recall target nahi.
- `EveryN` WAL mode mein process crash par ~N-1 acknowledged writes kho sakte hain.

## Performance (laptop, Windows 11, release bench)

`cargo bench -p wisedb-storage` (100-byte values; put `SyncMode::EveryN(1000)`):

| Kaam | Pehle | Ab |
|---|---|---|
| put, sequential | ~76k ops/s | ~150k ops/s |
| put, random | ~59k ops/s | ~120k ops/s (noisy: background flush/compaction) |
| get, random, warm | ~63k ops/s | ~280k ops/s |
| scan 1000 keys | ~1.0M keys/s | ~2.1M keys/s |
| durable put (`EveryWrite`), 1 thread | ~365 ops/s | ~365 ops/s (fsync-bound) |
| durable put (`EveryWrite`), 8 threads | ~345 ops/s | ~1,430 ops/s (group commit) |

Numbers machine/SSD par nirbhar hain; sirf andaaza.

## Build aur test (Windows PowerShell)

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Dheema checkpoint tests (1M puts, 5M overwrites):

```powershell
cargo test --release -p wisedb-storage -- --ignored
```

## Config, logs, metrics

```rust
let options = DbOptions::from_toml_file("wisedb.toml")?;   // namuna: wisedb.example.toml
let db = Db::open_with_options("data", options)?;
println!("{}", db.metrics());                               // puts, gets, flushes, bloom skips, cache hits...
```

Logs `tracing` se nikalte hain (open, flush, compaction, errors). Dekhne ke liye apne binary mein koi subscriber lagao
(jaise `tracing_subscriber::fmt().init()`); library khud kuch print nahi karti.

## Docs

Sab kuch [docs/](docs/README.md) mein hai (setup, concepts, daily-log, decisions). Har file ka kaam [FILES.md](FILES.md) mein.
