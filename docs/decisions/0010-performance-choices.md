# 0010: Performance ke faisle

1. **`EveryN` mein WAL buffered.** Faida 2x put; kimat: process crash par bhi ~N-1 writes ja sakte hain. Default mode (`EveryWrite`) aur `OsDecides` par asar nahi. Doc `SyncMode::EveryN` mein likha hai.
2. **Block cache sharded LRU, default 32 MiB.** Compaction/verify bypass. Stale entries ke liye invalidation nahi (ids unique, LRU nikaal deta hai). Plan ne "simple LRU" kaha tha; shards isliye ki kai reader threads ek lock par na ruken.
3. **Group commit `pending` buffer + leader.** File mein seedha append karke alag sync karna Windows par batching nahi deta (measure karke dekha). Writer ko write lock ke baad bhi tab tak ruka rehna padta hai jab tak uska record durable na ho (ack = disk par).
4. **Group commit sirf `EveryWrite` mein.** `EveryN`/`OsDecides` mein koi writer fsync ka intezaar nahi karta.
5. **Memtable size abhi tune nahi kiya.** Default 4 MiB; random put bench noisy hai (background flush/compaction). Zaroorat padi to Day 14 mein.
6. **Targets:** random put 100k+ (EveryN): ~120k, noisy. random get 200k+: ~280k. Dono is laptop par pure.

## Seemayein
- Fsync-bound ek-thread durable put ~365 ops/s: hardware ki seema.
- Txn commit lock serialize karta hai; group commit ka fayda wahan nahi.
- Benchmarks sirf Windows laptop par; Linux nahi dekha.
