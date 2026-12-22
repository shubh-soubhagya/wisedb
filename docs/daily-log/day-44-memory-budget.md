# Day 44: Memory budget, work_mem, max txn size

Faisle aur seemayein: [decisions/0034](../decisions/0034-memory-budget.md).

## Kya bana
- `MemoryAccountant` + `Reservation` + `WorkMem` (naya `wisedb-storage/src/memory.rs`), block cache ki capacity ab
  chalte-chalte ghat/badh sakti hai, `Db::memory_usage()`.
- `--memory-budget`, `--work-mem`, `--max-txn-bytes` flags (`64M`, `2G` jaise).
- `ExecError::WorkMemExceeded`, `ExecError::TxnTooLarge` (rollback ke saath).
- Budget ke paas: pehle cache shrink, phir `RESOURCE_EXHAUSTED`; khuli txn wali session ko chhoot.
- `ShowMemory` statement (`{{KW_MEMORY_STATS}}` tum bharoge; test language mein `kw_memstats`).

## Tests
`wisedb-exec/tests/memory.rs`, `wisedb-server/tests/memory.rs`,
`wisedb-server/tests/cluster.rs::an_oversized_transaction_is_refused_before_raft`, aur cache/accountant/flag parsing ke
unit tests.

## Benchmark
`cargo run --release -p wisedb-bench --bin bench_memory` (numbers abhi record nahi kiye: machine par load tha).
