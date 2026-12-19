# WiseDB

Rust mein bana ek hybrid multi-model database (learning project). Abhi storage engine (LSM tree) ban raha hai.

## Status (Day 11)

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
| Compaction | L0 -> L1 (sorted, non-overlapping), tombstones drop, atomic manifest edit |

Query layer aage ke hisse hain.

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

## Docs

Sab kuch [docs/](docs/README.md) mein hai (setup, concepts, daily-log, decisions). Har file ka kaam [FILES.md](FILES.md) mein.
