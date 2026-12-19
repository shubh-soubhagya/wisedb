# Day 11: Snapshots aur GC watermark

## Goal
Lambi padhai ke dauran compaction chale to snapshot ko apne versions milen; snapshot khatam hone par purane versions hat sakein.

## Kya banaya
- Storage: [filter.rs](../../crates/wisedb-storage/src/filter.rs) (`CompactionFilter`, `CompactionSession`), `Db::set_compaction_filter`, `Db::compact_all`.
- Storage: `MvccDb` watermark (`set_gc_watermark`, `gc_watermark`) aur `MvccGc` (expand_range + keep niyam).
- Txn: watermark ko chalte transactions ke min `read_ts` par rakhna, `TxnManager::snapshot()` / `Snapshot` (`get`, `scan`), `TxnManager::engine()`.

## Tests
- Checkpoint: lambi snapshot ke dauran 10 rounds overwrite/delete + flush/compact, snapshot ko apni purani poori duniya (20 keys, sab v0).
- GC: snapshot drop ke baad `compact_all` se har key ka ek version bachta hai.
- Tombstone GC bina purana Put zinda kiye (kai L1 files), restart ke baad bhi.
- Boundary test (`target_file_size = 1`): `expand_range` hatao to test fail hota hai (mutation se dekha).
- SI proptest mein ab `Compact` op: chalte transactions ke snapshot compaction ke beech bhi sahi.

## Dhyan rakhne ki baatein
- GC lazy hai; `compact_all` mehnga.
- Linux/CI abhi bhi nahi dekha.

## Day 12 ke liye
Performance: criterion benchmarks, WAL group commit, block cache. Day 10 ka commit lock (har commit ka alag fsync) aur `get_at` ka scan-per-call dono ko dekhna.
