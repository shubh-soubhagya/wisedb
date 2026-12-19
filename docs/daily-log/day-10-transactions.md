# Day 10: Transactions

## Goal
Snapshot Isolation, optimistic conflict check, atomic commit.

## Kya banaya
- Naya crate [wisedb-txn](../../crates/wisedb-txn/src/lib.rs): `TxnManager`, `Txn` (`get`, `put`, `delete`, `commit`, `rollback`), `TxnError {Conflict, ReservedKey, Storage}`.
- Root `Cargo.toml` mein `wisedb-storage` workspace dependency.

## Tests (12)
- Read-your-writes, snapshot ignores later commits, same key par second writer `Conflict`, alag keys dono commit, delete conflict, read-only commit, rollback/drop, reserved keys.
- Restart: data aur ts.
- Conflict history pruning.
- 4 threads x 50 counter increments, retry par: koi lost update nahi.
- Torn WAL (commit record beech se kata): poora transaction gayab, `safe` key bachi, ts peeche.
- Proptest: 3 slots ke random interleaving ka SI model (commits, conflicts, har get, restart ke baad state).

## Dhyan rakhne ki baatein
- SI hai, serializable nahi (write skew).
- Commit serialized hai.
- Linux/CI abhi bhi nahi dekha.

## Day 11 ke liye
Snapshots aur GC watermark: sabse purana active `read_ts` = watermark; usse purane versions jo kisi ko nahi dikhte unhe compaction mein hatao (Day 8 ki tombstone/old-version drop ko MVCC-aware banao).
