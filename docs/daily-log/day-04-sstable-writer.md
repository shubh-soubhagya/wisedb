# Day 4: SSTable writer

> **Dhyan:** Day 5 mein ye format badal gaya (v2: checksums, `last_key`, 36-byte footer, magic `WISEDBS2`). Neeche Day 4 ke din ka record hai; abhi ka format [concepts/sstable-layout.md](../concepts/sstable-layout.md) mein hai.

**Goal (plan se):** MemTable ke sorted data ko disk par SSTable file mein likhna. Layout: data blocks (~4 KB), index block, bloom block, footer.
**Status:** Done. fmt clean, clippy `-D warnings` clean, `cargo test --workspace` 42 tests pass (Windows). Linux/CI par chalaya nahi.

## Kya banaya
[sstable.rs](../../crates/wisedb-storage/src/sstable.rs):

| Item | Kaam |
|---|---|
| `SsTableBuilder::add(key, &Entry)` | Entry encode karke current block mein jodta hai; keys strictly increasing hone chahiye warna error |
| `SsTableBuilder::finish(path)` | Aakhri block band, index + (khaali) bloom + footer likhta hai; `.tmp` -> `sync_all` -> rename |
| `BlockMeta { first_key, offset, len }` | Index ka ek record |
| `SsTableInfo { entries, blocks, file_size }` | `finish` ka nateeja |
| `write_memtable(&MemTable, path)` | `MemTable::iter()` se poori table (tombstone samet) likhta hai |
| `BLOCK_SIZE` (4096), `FOOTER_LEN` (24), `MAGIC` | Format ke constants |

Layout ki vyakhya: [concepts/sstable-layout.md](../concepts/sstable-layout.md).

## Checkpoint (plan se)
"100k sorted keys likho, file size sensible ho, footer magic sahi ho."
Test `hundred_thousand_keys_roundtrip_with_sensible_size`:
- 100,000 keys likhi, ek test-only decoder se wapas padhi: sab entries barabar.
- Footer ka `magic` sahi, blocks contiguous, har block `4096` se zyada se zyada ek entry bada.
- File size: data se badi (har entry par 9 bytes overhead) par data ke 2x se kam.

## Tests
| Test | Kya check karta hai |
|---|---|
| `hundred_thousand_keys_roundtrip_with_sensible_size` | Upar wala checkpoint |
| `tombstones_and_empty_values_roundtrip` | Delete (tag 2) aur khaali value |
| `out_of_order_and_duplicate_keys_are_rejected` | Unsorted/duplicate key par error |
| `empty_table_is_valid` | Khaali file: index mein sirf count, footer sahi |
| `huge_entry_gets_its_own_block` | 12 KB ki entry do blocks mein nahi bantti |
| `finish_leaves_no_tmp_file_and_replaces_existing` | `.tmp` nahi bachti; purani file par rename Windows par bhi chala |
| `write_memtable_includes_tombstones` | MemTable flush me tombstone aaye |
| `random_tables_roundtrip` (proptest) | Random sorted keys, put/delete mix, roundtrip |

## Plan se jo alag hai
1. **Bloom block khaali hai.** Plan me Bloom Day 5 ka kaam hai. Footer me `bloom_offset` hai par block ki length 0. Day 5 me ise bharna hoga; format wahi rahega. Plan ke `bloom_keys` field ko maine Day 5 tak chhod diya.
2. **Block par checksum nahi.** Plan ke format me nahi tha, isliye nahi joda. Disk ki kharabi abhi pakadi nahi jaayegi (WAL me crc hai, yahan nahi). Dekhna hai ki Day 5/6 me jodna hai ya nahi.
3. **Asli reader nahi.** Test ke andar ek chhota decoder hai jo sirf format verify karta hai. `SsTable::open` / `get` Day 5 me.
4. `memtable_size_limit` aur flush ka trigger abhi Db se nahi jude (Day 6).

## Verify (PowerShell)
```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Day 5 ke liye notes
1. **Reader**: `SsTable::open(path)` pehle footer (aakhri 24 bytes) padhe, `magic` check kare, phir index load kare. `magic` galat ho to `Corruption`.
2. **Index par binary search**: sabse badi `first_key <= key` wala block; key us block ki `first_key` se chhoti ho to pakka nahi hai.
3. **Bloom**: `bloom_offset..file_len - 24` ka hissa bharna hai. Key ka 64-bit hash chahiye (double hashing `h1 + i*h2`). Checkpoint: 100k absent keys par false positive 2% se kam.
