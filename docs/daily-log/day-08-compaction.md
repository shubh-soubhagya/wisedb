# Day 8: Compaction

## Goal
L0 tables ka bhaav rokna: L0 + overlapping L1 ko merge karke naye sorted, non-overlapping L1 tables, ek atomic manifest edit ke saath. Checkpoint: 5M overwrites ke baad disk bounded.

## Kya banaya
- `LsmState.l1`, `DbOptions::{l0_compaction_trigger, target_file_size}`, `DbStats::l1_table_ids`.
- `Inner::compact`, `Db::compact()`; flusher loop flush ke baad compaction check karta hai.
- Reads: `get` L1 mein binary search; `scan` mein overlapping L1 tables sources banti hain.
- Open: manifest se L0 aur L1 dono, L1 validation.
- `SsTableBuilder::estimated_size`, `entry_count`.
- **Bug fix:** `update_state` (state ka read-modify-write ek lock mein). Pehle rotate/flush ek dusre ka badlav mita sakte the.

## Tests
- Naye: manual compact, tombstone drop + reopen, khula scan compaction ke baad bhi chale, background compaction bounded, orphan cleanup.
- Model proptest mein `Compact` op (Put/Delete/Batch/Flush/Reopen/Compact/Get/Scan).
- 94 passed, 2 ignored; 3 baar repeat stable. fmt/clippy clean.
- Checkpoint (release): `five_million_overwrites_keep_disk_bounded` pass, ~67s. 100k keys par 5M overwrite ke baad final < 20 MB, peak < 80 MB.

## Dhyan rakhne ki baatein
- CI/Linux abhi bhi nahi dekha.
- Compaction MVCC-aware nahi (Day 11 mein watermark).

## Day 9 ke liye
MVCC key encoding: `user_key` length-prefixed + `(u64::MAX - ts)`; `get_at`, `scan_at`, `write_batch_at`. Compaction ko baad mein versions samajhne honge.
