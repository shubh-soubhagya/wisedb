# 0012: Storage API freeze (Day 14)

Plan: Week 2 ke baad `wisedb-storage` aur `wisedb-txn` ka public API mat badlo, sirf bug fix.

## Stable (freeze)
**wisedb-storage:** `Db` (`open`, `open_with`, `open_with_options`, `sync`, `flush`, `compact`, `compact_all`, `stats`, `metrics`, `set_compaction_filter`), `Engine` trait (`put`, `get`, `delete`, `scan`, `write_batch`), `DbOptions` (fields + `from_toml_str`, `from_toml_file`, `validate`), `DbStats`, `MetricsSnapshot`, `SyncMode`, `SsTableOptions`, `WriteBatch`, `BatchOp`, `Entry`, `Key`, `Value`, `ScanIter`, `Result`, `StorageError`, `MvccDb`, `MvccEngine` (`get_at`, `scan_at`, `write_batch_at`), `Ts`, `encode_key`, `decode_key`, `CompactionFilter`, `CompactionSession`.

**wisedb-txn:** `TxnManager` (`open`, `begin`, `snapshot`, `engine`, `stats`, `last_committed`), `Txn` (`read_ts`, `get`, `put`, `delete`, `commit`, `rollback`), `Snapshot` (`read_ts`, `get`, `scan`), `SnapshotScan`, `TxnStats`, `TxnError`, `TxnResult`.

## Internal (`#[doc(hidden)]`, badal sakte hain)
WAL (`Wal`, `WalRecord`, `replay*`, `encode_record`, `decode_record`...), SSTable (`SsTable`, `SsTableIter`, `SsTableBuilder`, `write_memtable*`, constants), `MemTable`, `MemTableCursor`, `Bloom`, `BlockCache`, `MergeIterator`, `EntryResult`, `TxnManager::tracked_keys`.
Ye pub isliye hain ki tools/tests/benchmarks inhe use kar sakein, par upar ki layers ko inpar nirbhar nahi hona chahiye.

## Kya freeze ke baad bhi theek hai
- Bug fix.
- Naye methods jodna (breaking nahi).
- Error enums aur `SyncMode` `#[non_exhaustive]` hain: naye variants jodna breaking nahi.
- `DbOptions`/`DbStats`/`MetricsSnapshot`/`TxnStats` mein naya field **struct literal todta hai**, isliye wo freeze mein "breaking" hai. Naya setting chahiye to alag mechanism (builder/naya struct) sochna padega. Guard test (`tests/api_surface.rs`) isi par compile-time fail karta hai.
- On-disk format (WAL, SSTable v2, manifest) bhi badalna ho to version bump aur migration.

## Guard
Dono crates mein `tests/api_surface.rs`: signatures function pointers mein pakke, struct literals exhaustive. API badalni ho to ye test jaan-boojhkar badlo (aur yahan likho kyun).

## Jo freeze mein nahi gina
Behaviour ki seemayein (GC lazy, EveryN buffering, SI not serializable) docs mein hain; unhe sudharna API tod nahi.
