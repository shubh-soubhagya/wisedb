# Day 5: SSTable reader + Bloom filter

**Goal (plan se):** `SsTable::open`, `get` (bloom pehle, phir index par binary search, sirf ek block), aur khud ka Bloom filter.
**Status:** Done. fmt clean, clippy `-D warnings` clean, `cargo test --workspace` 64 tests pass (Windows). Linux/CI par chalaya nahi.

Aapne kaha tha ki plan ko ekdum waisa hi karna zaroori nahi, best practices aur edge cases jodo. Isliye plan se aage ke kaam alag se likhe hain.

## Kya banaya
| File | Kaam |
|---|---|
| [bloom.rs](../../crates/wisedb-storage/src/bloom.rs) | `Bloom::build`, `may_contain`, `encode`/`decode`, stable `key_hash` (xxh3) |
| [sstable_reader.rs](../../crates/wisedb-storage/src/sstable_reader.rs) | `SsTable::open`, `get`, `range`, `iter`, `verify`, accessors, `block_reads` |
| [sstable.rs](../../crates/wisedb-storage/src/sstable.rs) | Writer v2: block/index/bloom/footer crc, `last_key`, `SsTableOptions` |
| [codec.rs](../../crates/wisedb-storage/src/codec.rs) | Bounds-checked `Reader`, ab WAL aur SSTable dono use karte hain |

Format ki vyakhya: [sstable-layout.md](../concepts/sstable-layout.md). Bloom ki: [bloom-filter.md](../concepts/bloom-filter.md). Faisle: [decisions/0003](../decisions/0003-sstable-format-v2.md).

## Plan ke checkpoint
| Plan | Result |
|---|---|
| 100k keys mein se random 10k gets sahi | `hundred_thousand_keys_random_gets` pass (pehli/aakhri key aur `verify()` bhi) |
| 100k absent keys par false positive 2% se kam | `absent_keys_mostly_skip_disk_reads`: bloom aur table dono par assert |

Absent keys `key000001x` jaisi banayi, jo har present key ke thik baad aati hain. Range pruning inhe nahi rokta, isliye bloom ko asli kaam karna pada. Test ye bhi assert karta hai ki disk reads bloom ke false positives se zyada nahi hue.

## Plan se aage (best practices)
1. **Checksums** har hisse par (block, index, bloom, footer). Padhte waqt har baar check.
2. **Safe reading**: kharab ya banawati file par `Corruption`, panic ya bada allocation nahi.
3. **Range pruning**: `[first_key, last_key]` ke bahar ki key par disk/bloom nahi.
4. **Stable hash**: bloom ke liye `xxh3`, `DefaultHasher` nahi (wo version ke saath badal sakta hai).
5. **Lock-free reads**: positional reads, `Arc<SsTable>` kai threads se.
6. **`range`/`iter`**: Day 7 ke merge iterator ke liye. Ek ke baad ek block padhta hai, aur start se pehle ke blocks skip karta hai.
7. **`verify()`**: poori table padhkar crc, sorted order aur entries ginti check.
8. **Settings**: `block_size`, `bloom_bits_per_key` (0 = bloom band).
9. **Atomic write**: `.tmp` -> `sync_all` -> rename (Day 4 se).

## Edge cases jo test hue
| Edge case | Test |
|---|---|
| Khaali table | `empty_table` |
| Ek entry, khaali key, khaali value | `single_entry_and_empty_key_and_value` |
| Tombstone vs missing | `tombstone_is_distinct_from_missing` |
| Range ke bahar ki keys, block ke kinaare | `keys_outside_range_and_at_block_boundaries` |
| Bahut badi value (20 KB) | `huge_values_roundtrip` |
| `range`: start/end inclusive-exclusive, ulti/khaali range, table se pehle/baad, start se pehle ke blocks skip | `iter_and_range_semantics` |
| Bloom band | `works_without_bloom` |
| 8 threads ek saath padhein | `concurrent_reads` |
| Data block kharab: sirf wahi block error de, `verify` pakde, `iter` ek hi error de | `corrupt_data_block_is_detected_only_where_it_is` |
| Index/bloom/footer/magic kharab | `corrupt_index_bloom_or_footer_fails_open` |
| File ka har prefix (kata hua) | `every_truncation_fails_cleanly` |
| **Har ek byte** alag-alag badlo | `every_single_byte_flip_is_detected` |
| crc/magic sahi par index jhootha (`count = 4 billion`, offset gap) | `hostile_index_is_rejected_without_huge_allocation` |
| Khaali/random/missing file | `non_sstable_files_are_rejected`, `open_never_panics_on_garbage` |
| Random tables + settings + gets + ranges vs `BTreeMap` | `matches_btreemap_model` (proptest) |
| Writer: unsorted/duplicate, `.tmp` saaf, purani file par rename | `writer_rejects_unsorted_and_cleans_up` |

## Dikkatein aur seekh
- **Day 4 ka format badla.** Checksums aur `last_key` jodne ke liye footer 24 se 36 bytes ka hua aur magic `WISEDBS2` bana. Day 4 ki files ab nahi khulti (unme koi asli data nahi tha).
- **Windows `seek_read`** ek baar me kam bytes de sakta hai, isliye loop me padhte hain (unix ka `read_exact_at` ye khud karta hai).
- **Footer ka `entries` check**: khaali table me 0, warna kam se kam utne jitne blocks. Isse jhoota footer pakda jaata hai bina saari entries gine.

## Abhi nahi kiya (jaanbujh kar)
- Block cache (Day 12 performance pass).
- Compression (plan ke "baad mein" me).
- Reader ko `Db`/`Engine` se jodna (Day 6).
- SSTable ko mmap karna: positional reads simple aur portable hain; mmap par file truncate hone par process crash ho sakta hai.

## Verify (PowerShell)
```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Day 6 (Engine ko jodo) ke liye notes
1. **Read path**: MemTable -> immutables -> L0 SSTables (newest first) -> levels. Pehla match jeet-ta hai. `Some(Entry::Delete)` mila to wahin ruk jao aur `None` do; `None` mila to agli layer dekho. `SsTable::get` ka yahi contract hai.
2. **Table skip**: `first_key()`/`last_key()` se ya `bloom_may_contain` se tables pehle hi chhant lo, taaki `get` tak pahunchna hi na pade.
3. **Flush ka kram**: SSTable `finish` (jo `sync_all` + rename karta hai) -> manifest me "add" likho -> tab hi purana WAL hatao. Ulta kiya to beech me crash par data kho jaayega.
4. **Open par**: manifest replay se live SSTables kholo (`SsTable::open` kharab file par `Corruption` deta hai, use sambhalna hai), phir bacha hua WAL replay.
5. **Windows**: SSTable hatane se pehle uska `Arc<SsTable>` (file handle) sab jagah se drop hona chahiye.
