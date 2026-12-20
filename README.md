# WiseDB

Rust mein bana ek hybrid multi-model database (learning project). Abhi storage engine (LSM tree) ban raha hai.

## Status (Day 27)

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
| Data model (`wisedb-model`) | Key encoding, schemas, catalog; `ModelStore`: relational (+ secondary index), wide-column, document, sab transaction mein; vectors + exact top-k search; HNSW graph (`Hnsw`, `FlatIndex`), `ModelDb`/`ModelTxn` se transactional ANN search, hybrid (filter + vector) query |
| Command layer (`wisedb-lang`) | `Op` enum, language TOML (command words tum bharte ho), generic parser |
| Executor (`wisedb-exec`) | `Executor::execute(session, op)`: auto-commit ya `Begin`/`Commit`, planner, exact/ANN/hybrid `Nearest` |
| Server + CLI (`wisedb-server`, `wisedb-cli`) | gRPC `Execute(text)`, sessions, REPL: `wisedb-server --data d1 --lang <file>`, `wisedb-cli --lang <file>` |
| Replication (`wisedb-raft`) | openraft: 3-node cluster (`--id N --peers ...`), writes majority commit, leader failover, snapshot catch-up, atomic transactions, tunable consistency (STRONG linearizable / EVENTUAL) |
| Compaction | L0 -> L1 (sorted, non-overlapping), tombstones drop, atomic manifest edit |

Query layer aage ke hisse hain.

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
