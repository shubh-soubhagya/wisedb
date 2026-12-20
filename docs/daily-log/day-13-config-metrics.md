# Day 13: Config + metrics

## Goal
Options TOML se, `tracing` logs, simple counters.

## Kya banaya
- [config.rs](../../crates/wisedb-storage/src/config.rs): `DbOptions::from_toml_str/from_toml_file/validate`, [wisedb.example.toml](../../wisedb.example.toml).
- [metrics.rs](../../crates/wisedb-storage/src/metrics.rs): counters, `Db::metrics()`, `MetricsSnapshot` (Display).
- `tracing` events (open, flush, compaction, error). `tests/logging.rs` sach mein events pakadta hai.
- `TxnManager::stats()` (commits, conflicts, rollbacks...).
- `StorageError::InvalidConfig`.

## Tests
- Config: default, saari keys, partial, typo/galat type/galat sync_mode reject, seema se bahar values, file se load.
- Metrics: har operation ki ginti, flush/compaction, Bloom skips (>150/200), block cache hits/misses.
- `open` galat options par Err; TOML options se Db chalta hai.
- Logging integration test, txn stats test.

## Dhyan rakhne ki baatein
- Counters restart par reset.
- Linux/CI abhi bhi nahi dekha.

## Day 14 ke liye
Buffer + Week 2 review: proptest transactions + random crashes ke saath, benchmark numbers recorded (ho chuka), **storage API freeze**.
