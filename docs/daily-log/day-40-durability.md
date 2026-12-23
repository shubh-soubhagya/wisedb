# Day 40: Durability levels

Faisle: `docs/decisions/0037-durability.md`.

## Kya bana

- Storage: `Durability { Strict, Async }`, `write_batch_with` / `write_batch_deferred_with`, `wisedb-walsync` thread, `DbOptions::async_sync_ms` (`--async-sync-ms`), naye metrics.
- Txn: `Txn::set_durability`, `note_table_durability`, `durability`; `TxnManager::set_default_durability` (`--durability strict|periodic`).
- Schema: `TableSchema.durability` (catalog format v2, v1 padha jaata hai).
- Language: `Op::SetDurability`, `CreateTable` ka optional level.
- Server: `ExecuteRequest.durability` (Execute aur ExecuteStream).
- Benchmark: `cargo run --release -p wisedb-bench --bin bench_durability`.

## Bharne wale placeholders (`lang/wisedb.lang.toml`)

`{{KW_DURABILITY}}` (table option ka word), `{{KW_SET_DURABILITY}}` (session command), `{{KW_STRICT}}`, `{{KW_ASYNC}}` (level words).

## Crash test kaise

`crates/wisedb-txn/tests/durability.rs` apne hi test binary ko child process banata hai: chaar commits (Strict, Async, Strict, Async) ke baad `std::process::exit` (koi destructor nahi). Parent dobara khol kar dekhta hai: dono Strict aur beech wala Async bache, aakhri Async gaya.
