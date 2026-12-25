# Day 51: TTL aur tombstone-heavy compaction

## Bana
- `wisedb-storage`: TTL value format, expiry horizon (pins + ceiling), SSTable v3 properties, drop / tombstone compaction
  jobs, naye metrics.
- `wisedb-txn` / `wisedb-model`: transaction ka fixed "abhi"; table default TTL, per-insert TTL; index, inverted, vector
  entries saath expire.
- `wisedb-lang` / `wisedb-exec`: optional `ttl` slot (create table / wide table / collection, insert).
- `wisedb-raft`: leader ki ghadi log entry mein; snapshot mein expiries.
- `wisedb-server`: `--tombstone-ratio`, `--tombstone-min-age-secs`.
- Tests: `wisedb-storage/src/ttl_tests.rs`, `wisedb-model/tests/ttl.rs`, `wisedb-exec/tests/ttl.rs`,
  `wisedb-raft/tests/ttl.rs`, `sm.rs` unit tests.

## Naya placeholder (`lang/wisedb.lang.toml`)
`{{KW_TTL}}`.

## Example (dummy words, `lang/test.lang.toml`)
```
kw_make kw_tbl sessions ( id t_int ) kw_key ( id ) kw_ttl 3600;
kw_put sessions ( id ) kw_rows ( 1 ) kw_ttl 60;
```

Faisle aur seemayein: `docs/decisions/0046-ttl-tombstone-compaction.md`.
