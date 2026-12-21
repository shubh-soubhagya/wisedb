# Day 35: group commit + Raft apply batching

- `wisedb-txn`: commit lock ke bahar fsync (3 phase), `last_committed` durable prefix par, `Poisoned` fail-stop. Test hooks: `inject_write_failure`, `set_before_write_hook`, `waiting_commits`, `poisoned`.
- Tests (`wisedb-txn/tests/group_commit.rs`, 5): 16 threads + consistent snapshots + ts order; baad ka ts pehle durable (deterministic); write fail -> poison; restart ke baad ts continue; pending key par conflict.
- Mutations (confirmed APPLIED): "hole" (`last_committed` max se jaldi) -> 2 deterministic tests fail, par **16-thread random stress test nahi pakadta** (isliye deterministic tests hain); pending keys `recent` mein na daalna -> 3 tests fail.
- `wisedb-raft/sm.rs`: batch apply, ek `sync()` per batch, `ApplyStats`, `NodeOptions.apply_batch`. Tests: `batch_apply.rs` (2: concurrent proposals batch mein + WAL tail loss; mid-batch failure -> restart -> exactly-once), `cluster.rs::concurrent_writes_with_batch_apply_leave_three_nodes_identical`.
- Mutations (APPLIED): `max_batch: 1` -> `batch_apply` test fail; logical error ko `error: None` -> fail.
- `--apply-sync batch|every` server flag, `MvccDb::open_with`.
- Benchmark `bench_commit` (`docs/benchmark.md`): txn 16 threads 330 -> 2725 ops/s; Raft 1-node 16 proposers 190 -> 270.
- Decision: [0028](../decisions/0028-group-commit.md). Mid-batch "crash" simulated hai (dir copy + WAL tail cut, applier failure injection), asli process kill nahi.
