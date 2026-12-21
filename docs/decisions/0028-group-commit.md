# 0028: Group commit (txn layer) + Raft apply batching

**Faisle:**
1. **Commit teen phase mein** (`wisedb-txn`): (1) lock ke andar: conflict check, `commit_ts` allot, keys `recent`/`log` mein *pending* ke taur par, (2) lock ke BAHAR: `write_batch_at` (fsync), (3) lock ke andar: ts durable mark, `last_committed` sirf tab aage badhta hai jab uss ts tak SAB commits durable hon (prefix rule), phir condvar par `last_committed >= commit_ts` ka intezaar. Isliye ts 7 pehle durable ho jaye to bhi ts 6 ke landing tak kisi ko dikhta nahi (koi "hole" snapshot nahi). Pending keys `recent` mein hone se baad wala writer unse conflict karta hai (test `a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key`).
2. **Write fail ho to fail-stop:** manager poisoned (`TxnError::Poisoned`), us ke baad koi commit ack nahi hota. Wajah: ts allot ho chuka hai aur baad ke commits uspar tike ho sakte hain; use "undo" karna aur ts ka hole bharna safe nahi. `ExecError::is_node_local` mein Poisoned, to cluster mein Raft apply fail-stop bhi chalta hai.
3. **Crash ke baad:** jo commit durable hua par ack nahi gaya wo restart par dikh sakta hai (client ko "pata nahi" wala jawab). Ack kabhi durable prefix se aage nahi jaata.
4. **Raft apply batching** (`sm.rs`): jitni entries turant ready hon (max `DEFAULT_APPLY_BATCH=256`, `now_or_never` se) ek batch; har entry apni atomic transaction (data + marker) aur apna result; **ek `sync()` poore batch ke baad, ack uske BAAD**. Logical error wali entry kuch likhti nahi, sirf apna error result deti hai. Node-local error par poora `apply` Err (kisi ko ack nahi) = fail-stop; restart par marker se baaki entries ek hi baar apply hoti hain.
5. **State-machine WAL sync:** cluster mein default `--apply-sync batch` (`SyncMode::OsDecides` + batch ke baad `sync()`); Raft log khud durable hai, isliye crash par marker se entries dobara chalti hain (test: WAL tail kaat kar restart, data identical). `--apply-sync every` purana har-write fsync. Bina cluster ke hamesha `every`.

**Format:** WAL/SSTable/manifest nahi badla, version byte nahi badla.

**Sachchai/limits:** akele sequential client ko txn-level speedup nahi (har commit ka apna fsync); fayda concurrency mein (`docs/benchmark.md`). Raft 1-node par gain chhota: Raft log ka apna fsync bhi proposal-par hai.
