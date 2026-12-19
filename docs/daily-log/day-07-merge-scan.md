# Day 7: Merge iterator, lazy scan, Week 1 checkpoint

## Goal
`Db::scan` ko eager `BTreeMap` merge se lazy k-way merge par le jaana, aur Week 1 ka model checkpoint.

## Kya banaya
- [merge.rs](../../crates/wisedb-storage/src/merge.rs): `MergeIterator` (heap, nayi source jeetti hai, error par band).
- `SsTableIter` generic + `SsTable::range_owned` / `iter_owned`.
- `MemTable::first_in` + `MemTableCursor`.
- `Engine::scan` ab `Result` items deta hai (`ScanIter` alias).
- Flusher thread ka panic guard.
- Top-level `README.md`.

## Tests
- merge unit tests: empty, single, disjoint, duplicates, tombstone, error, lazy (`block_reads`), proptest vs model.
- Db proptest ab Put/Delete/Batch/Flush/Reopen ke saath Get aur Scan (random bounds) bhi karta hai, 24 cases.
- Nateeja: 89 passed, 1 ignored; 3 baar repeat, stable. fmt aur clippy `-D warnings` clean.

## Dhyan rakhne ki baatein
- CI (Linux) kabhi dekhi nahi; `#[cfg(unix)]` code abhi tak compile nahi hua.
- Scan snapshot isolated nahi (decision 0005).

## Day 8 ke liye
Compaction: L0 tables ko `MergeIterator` se milakar naya table, tombstone sirf tab drop jab neeche kuch na ho. Manifest mein "add + remove tables" edit.
