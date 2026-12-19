# 0005: Lazy scan ke faisle

## Faisle
1. **`Engine::scan` ke items `Result<(Key, Value)>`.** Scan ke beech disk block kharab nikle to chup-chaap data gayab karne se behtar error dena. (API change, Day 6 ka eager scan `Vec` banata tha.)
2. **Owned iterators.** `SsTableIter<T: Borrow<SsTable>>`, `SsTable::range_owned`, `MemTableCursor`. Iterator `Arc` pakadta hai, isliye flush/state swap se nahi tootta aur `Db` ko borrow nahi karta.
3. **Snapshot isolation nahi.** MemTable cursor live hai: scan chalte waqt hui nayi writes dikh sakti hain. Har key ke liye value ek consistent purani/nayi hoti hai, par poora scan ek point-in-time nahi. MVCC Week 2 mein.
4. **Tombstone merge ke baad filter.** `MergeIterator` generic rahe, taaki compaction ise dobara use kare.
5. **Flusher panic guard.** `catch_unwind` + `set_error`, warna backpressure mein ruke writers hamesha wait karte.

## Kya chhoda
- Eager `BTreeMap` merge: simple par poori range memory mein.
- Snapshot ke liye sequence numbers abhi nahi: format badalna padta.
