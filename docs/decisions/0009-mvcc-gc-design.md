# 0009: MVCC GC

## Faisle
1. **`CompactionFilter` hook `Db` mein, MVCC ka niyam `MvccDb` mein.** `Db` version-unaware rehta hai; sirf do sawaal puchta hai: "range failao" aur "ye entry rakhun?".
2. **Watermark `MvccDb` ke andar `AtomicU64`, `TxnManager` use set karta hai** (state lock ke andar, monotonic). Default 0 = kuch nahi hatta (surakshit).
3. **`expand_range`**: boundary key ke saare versions ek compaction mein (decision ki wajah: tombstone drop se purana Put wapas zinda hona; mutation test se confirm hua).
4. **`Db::compact_all()`**: L1 bhi dobara likhta hai. GC lazy hai; ye explicit safai ka tareeka.
5. **`TxnManager::snapshot()` = read-only transaction** (`get`, `scan`), reserved keys filter hoti hain.

## Seemayein
- GC sirf compaction mein aayi files par; poori safai `compact_all` se.
- Watermark ke neeche `get_at` / `scan_at` (jaise bina manager ke `MvccDb` seedha use karna) adhoora jawab de sakta hai.
- `Txn` mein `scan` abhi nahi (sirf `Snapshot` mein).
- Do `TxnManager` ek `MvccDb` par mat chalao: dono watermark set karenge.
