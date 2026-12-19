# Day 9: MVCC key versions

## Goal
Har key ke kai versions, `get_at` / `scan_at` / `write_batch_at`.

## Kya banaya
- [mvcc.rs](../../crates/wisedb-storage/src/mvcc.rs): `Ts`, `MvccEngine`, `MvccDb`, `encode_key` / `decode_key`.
- Starvation fix: flusher har flush ke baad `compact(false)` chalata hai (L0 <= trigger + 1). Naya test `compaction_is_not_starved_by_continuous_writes`. (Ye Day 8 ke baad Windows CI par mili failure se aaya.)

## Tests
- Checkpoint: ts=5 aur ts=10 par likho, `get_at(7)` purani, `get_at(12)` nayi.
- Delete version, padosi keys (`a`, `a\0`, `a\0\0`, `ab`), scan har ts par, batch atomic, flush/compact/reopen ke baad versions.
- Proptest: key roundtrip, internal order, aur poora model (random Put/Delete/Flush/Compact/Reopen, har ts par `get_at` aur `scan_at`).

## Dhyan rakhne ki baatein
- Plan ne length-prefix kaha tha; order bachane ke liye escape use kiya (decision 0007).
- Versions abhi GC nahi hote.
- CI/Linux abhi bhi nahi dekha.

## Day 10 ke liye
`wisedb-txn` crate: `TxnManager`, `Txn` (snapshot isolation + optimistic conflict check), commit = conflict check -> `write_batch_at`.
