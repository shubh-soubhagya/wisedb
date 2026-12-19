# WiseDB

Rust mein bana ek hybrid multi-model database (learning project). Abhi storage engine (LSM tree) ban raha hai.

## Status (Week 1 poora)

| Hissa | Kya hai |
|---|---|
| MemTable | Lock-free skiplist, tombstone deletes |
| WAL | crc32 records, crash-safe replay, `SyncMode` |
| SSTable | Checksummed blocks, index, Bloom filter, footer |
| Engine (`Db`) | put/get/delete/batch, background flush, manifest, recovery |
| Scan | Lazy k-way merge (`MergeIterator`) over MemTables + SSTables |

Compaction, MVCC aur query layer aage ke hisse hain.

## Build aur test (Windows PowerShell)

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Dheema 1 million-key test:

```powershell
cargo test --release -p wisedb-storage one_million -- --ignored
```

## Docs

Sab kuch [docs/](docs/README.md) mein hai (setup, concepts, daily-log, decisions). Har file ka kaam [FILES.md](FILES.md) mein.
