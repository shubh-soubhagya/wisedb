# Day 6: Engine ko jodo (read path + flush + manifest)

**Goal (plan se):** `Db` MemTable, immutables aur L0 SSTables par read path chalaye; background flush; manifest; restart par sab wapas.
**Status:** Done. fmt clean, clippy `-D warnings` clean, `cargo test --workspace` 79 pass (1 ignored). Concurrency wale tests 6 baar repeat par stable. Plan ka checkpoint (1 million puts, restart, sab gets) release mode me pass. Linux/CI par chalaya nahi.

## Plan ka checkpoint
"1 million puts (memtable limit chhota rakho taaki bahut flush hon), restart, sab gets sahi."
`one_million_puts_survive_restart` (`#[ignore]`, dheema): 1M puts, 1 MiB memtable, restart, **saari 1,000,000 keys** ek-ek karke sahi, aur ek likhi-na-gayi key `None`. Release mode me ~19 sec.
```powershell
cargo test --release -p wisedb-storage one_million -- --ignored
```

## Kya banaya
| File | Kaam |
|---|---|
| [db.rs](../../crates/wisedb-storage/src/db.rs) | `Db`: snapshot state, write path (backpressure, rotate), flusher thread, read path, recovery, `flush()`, `stats()`, `DbOptions` |
| [manifest.rs](../../crates/wisedb-storage/src/manifest.rs) | Append-only crc-wala manifest, atomic `VersionEdit`, torn-tail aur corruption niyam |
| [fsutil.rs](../../crates/wisedb-storage/src/fsutil.rs) | `sync_dir` (unix par directory fsync) |
| [db_tests.rs](../../crates/wisedb-storage/src/db_tests.rs) | Db ke saare tests (sirf public API se) |

Samjhaane wale docs: [concepts/lsm-read-write-path.md](../concepts/lsm-read-write-path.md), [decisions/0004](../decisions/0004-lsm-engine-design.md).

## Plan se aage (best practices)
1. **Atomic manifest edit**: "SSTable jodo + purana WAL bekaar" ek hi record.
2. **Snapshot reads**: readers bina lock ke, aur flush ke dauran data kabhi gayab nahi.
3. **Backpressure** (`max_immutables`) aur **fail-stop** (background error par writes band).
4. **Recovery safai**: orphan `.sst`, `.tmp`, bekaar WAL hatana; manifest ki gayab/kharab SSTable par open fail.
5. **`LOCK` file**: ek folder, ek Db.
6. **Directory fsync** (unix), rotation par WAL fsync.
7. **Error ko `None` nahi banana**: kharab SSTable par `get` `Err` deta hai.
8. **`DbOptions`**, `flush()`, `stats()`.
9. **Clean shutdown**: `Drop` flusher ko `join` karta hai (Windows file handles).

## Tests (Day 6 ke naye)
| Test | Kya check karta hai |
|---|---|
| `flush_moves_data_to_an_sstable` | `flush()`, stats, khaali MemTable par naya table nahi, purana WAL hata, reopen |
| `many_flushes_match_a_model_before_and_after_reopen` | 10k random put/delete, 500 keys, bahut flush, `BTreeMap` model se `get` aur `scan`, reopen ke baad bhi |
| `tombstone_shadows_older_layers` | Tombstone MemTable aur SSTable dono mein purani value dabaye, reopen par bhi |
| `orphan_sstable_and_tmp_files_are_cleaned_up` | Flush ke beech crash ka kachra |
| `stale_wal_below_min_log_is_ignored` | Bacha purana WAL replay nahi hota (puraani value wapas nahi aati) |
| `missing_sstable_fails_open`, `corrupt_sstable_surfaces_an_error_not_a_missing_key` | Gayab/kharab SSTable chupchaap nahi chhodi jaati |
| `second_open_of_same_directory_is_rejected` | `LOCK` |
| `repeated_reopens_accumulate_data` | 15 baar open/close, ids dobara use nahi |
| `concurrent_writers_with_tight_backpressure` | 4 writers, `max_immutables = 1`, deadlock nahi, sab data |
| `readers_never_see_data_vanish_during_flushes` | Writer chalta rahe, 3 readers: key kabhi gayab nahi, value peeche nahi |
| `matches_model_across_flushes_and_reopens` (proptest) | Random put/delete/batch/flush/reopen |
| `manifest::*` (5 tests) | Edit roundtrip, hostile counts, torn tail har cut par, beech ki corruption |
| Day 3 ke Db tests | Torn write, batch atomicity, corruption, crash recovery: naye engine par bhi pass |

## Dikkatein aur seekh
- **Day 3 ke tests badle**: `wal.log` ki jagah ab `NNNNNN.wal` files hain, isliye tests "sabse naya WAL" dhoondhte hain.
- **Replay ab SSTable banata hai**: restart par ek chhoti SSTable banti hai. Compaction (Day 8) inhe milaega.
- **`min_log` kam-ya-barabar hi hota hai** (snapshot purana ho sakta hai), isliye surakshit hai. Kabhi zyada nahi hona chahiye warna zinda WAL hat jaata.
- **Ek lint**: `db = None; db = Some(...)` ko compiler "never read" kehta hai; `drop(db.take())` likha.

## Jo abhi nahi hai
- **Compaction** (Day 8): L0 files badhti hain, har `get` ko zyada tables dekhni padti hain.
- **Lazy merge iterator** (Day 7): `Db::scan` abhi saari layers ki range ek map mein milata hai.
- Block cache, manifest rewrite, Windows par directory fsync.

## Verify (PowerShell)
```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Day 7 (merge iterator, scan) ke notes
1. **`MergeIterator`**: `BinaryHeap` se k sorted sources (MemTable `range`, immutables, har SSTable ka `range`) lazily merge karo. Same key aaye to **sabse nayi source jeete** (isliye heap me source ki "umar" bhi chahiye), aur tombstone skip karo.
2. **SSTable iterator `Result` deta hai**: merge iterator ko error aage dena hoga, aur pehle error ke baad ruk jaana hoga.
3. **Snapshot**: scan ke dauran flush ho sakta hai. `Arc<LsmState>` snapshot pakad ke rakhne se scan ek consistent view dekhta hai (MemTable abhi bhi badal raha ho sakta hai: ye "scan ke dauran naye writes" ka sawal hai, use tay karo).
4. **Week 1 checkpoint**: proptest jo engine aur `BTreeMap` par random put/delete/get/scan chalaye, beech me random restart. Abhi ka `matches_model_across_flushes_and_reopens` iska aadha hai; scan ko lazy banane ke baad ise har din chalana hai.
