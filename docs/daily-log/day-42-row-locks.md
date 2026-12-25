# Day 42: row locks (lock-for-update)

## Kya bana
- `wisedb-txn/src/locks.rs`: sharded lock table, FIFO waiters, wait-for graph, lock wait timeout, `LockStats`.
- `Txn::lock_key` (pinned current read), commit par bina lock wale writers ka intezaar, `set_lock_wait`.
- `Op::LockRows`, `ModelTxn::lock_row` / `lock_doc`, auto-commit statement ka lock ke baad khud dobara chalna.
- Server: `--lock-wait-ms`, lock holder admission bypass (`Gate::admit_holder`).
- Benchmark: `cargo run --release -p wisedb-bench --bin bench_locks` (numbers record nahi).

Faisle: `docs/decisions/0040-row-locks.md`.

## Seekha
- Snapshot ke andar lock lena kaafi nahi: locked key ko dobara padhna aur conflict check ka ts badalna padta hai, index keys samet.
- Lock waiters server ki admission seema bhar dein to lock holder khud andar nahi aa pata.

## Bharne wala placeholder (`lang/wisedb.lang.toml`)
`KW_LOCK_ROWS`
