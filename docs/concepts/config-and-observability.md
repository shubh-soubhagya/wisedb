# Config aur observability

## Config (TOML)
`DbOptions` serde se TOML mein padha jaata hai ([wisedb.example.toml](../../wisedb.example.toml)).
- Saari keys optional: na likho to default (`#[serde(default)]`).
- **Anjaani key error** (`deny_unknown_fields`): `memtable_size_limt` jaisi typo chupchaap ignore hoti to galat settings par DB chalta rehta.
- `validate()`: memtable > 0, `max_immutables >= 1`, `l0_compaction_trigger >= 1`, `target_file_size > 0`, `block_size` 64 B..16 MiB, `bloom_bits_per_key <= 64`. `Db::open_with_options` bhi isse chalata hai, to code se banayi options bhi check hoti hain.
- `sync_mode`: `"every_write"`, `"os_decides"`, ya `{ every_n = 1000 }`.

## Logs (`tracing`)
Library sirf events nikalti hai (open, flush, compaction `info`; background error `error`; txn conflict `debug`); subscriber lagana application ka kaam. Structured fields (`table_id`, `entries`, `bytes`, `elapsed_ms`) hain, sirf text nahi.

## Counters
`Db::metrics()` -> `MetricsSnapshot`: puts, deletes, batches, batch_ops, gets, get_hits, scans, flushes, compactions, `bloom_checks` / `bloom_skips` (filter ne kitni baar disk read bacha), block cache hits/misses, group syncs. Do snapshots ka farq = "is dauran kya hua". `TxnManager::stats()`: begun, commits, read_only_commits, conflicts, rollbacks.
Counters `AtomicU64` `Relaxed`: sirf ginti, kisi data ka order inpar nirbhar nahi, aur hot path mein sasta.
