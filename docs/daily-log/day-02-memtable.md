# Day 2: MemTable

**Goal:** `crates/wisedb-storage/src/memtable.rs` mein in-memory sorted `MemTable` (LSM tree ka pehla hissa).
**Status:** Done. Tests pass, clippy clean.

## Steps

### 1. Pehle ka code padha
Day 1 ka `Engine` trait aur `WriteBatch` repo mein mile hi nahi. Sirf khaali `crates/storage` tha. MemTable inpe depend nahi karta aur Engine se jodna bhi mana tha, isliye aage badhe. Dekho [decisions/0001](../decisions/0001-crate-name-wisedb-storage.md).

### 2. Crate rename aur dependencies
```powershell
git mv crates/storage crates/wisedb-storage
cargo add -p wisedb-storage bytes crossbeam-skiplist
cargo add -p wisedb-storage --dev proptest
```
`workspace members` aur package name bhi `wisedb-storage` kiya.

### 3. `memtable.rs` likha
| Item | Kaam |
|---|---|
| `Entry { Put(Bytes), Delete }` | Value ya tombstone. Dekho [skiplist-and-tombstone](../concepts/skiplist-and-tombstone.md). |
| `MemTable { map: SkipMap, approx_size: AtomicUsize }` | Sorted lock-free map aur size ka andaaza. |
| `new`, `put`, `delete`, `get`, `range`, `approx_size`, `is_empty`, `len` | Sab `&self` lete hain, to `Arc<MemTable>` threads mein share hota hai. |

### 4. `lib.rs` mein wiring
```rust
mod memtable;
pub use memtable::{Entry, MemTable};
```

### 5. Tests (memtable.rs ke andar)
| # | Test | Kya check karta hai |
|---|---|---|
| 1 | `put_then_get` | put ke baad get wahi value de |
| 2 | `overwrite_returns_last_value` | aakhri value jeete, `len` 1 |
| 3 | `delete_leaves_tombstone` | delete ke baad `Some(Entry::Delete)` |
| 4 | `missing_key_is_none` | na-likhi key par `None` |
| 5 | `range_is_sorted_and_end_exclusive` | sorted order, end exclusive, ulti range khaali |
| 6 | `approx_size_grows_and_new_is_empty` | naya khaali, size 8 phir 11 |
| 7 | `concurrent_puts_from_many_threads` | 8 threads x 1000 keys, sab 8000 mile |
| 8 | `matches_btreemap_model` (proptest) | random put/delete ke baad `BTreeMap` model se match |

## Ek compile error aur uska fix
`self.map.range::<[u8], _>(start..end)` compile nahi hua: `Range<&[u8]>` ka `RangeBounds<[u8]>` impl sirf Sized type ke liye hota hai, aur `[u8]` unsized hai.
**Fix:** `(Bound::Included(start), Bound::Excluded(end))` tuple. Detail: [bytes-and-lifetimes](../concepts/bytes-and-lifetimes.md).

## Signature mein ek chhota badlav
Spec mein `range(&self, ...) -> impl Iterator + '_` tha. Iterator `start`/`end` slices ko bhi borrow karta hai, isliye explicit lifetime `'a` lagaya: `range<'a>(&'a self, start: &'a [u8], end: &'a [u8]) -> impl Iterator<...> + 'a`. Calling code mein koi farak nahi padta.

## Verify (PowerShell)
```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p wisedb-storage
```
Natija: fmt ok, clippy clean, `8 passed; 0 failed`. `cargo build --workspace` aur `cargo test --workspace` bhi pass.

## Day 3 (WAL) ke liye dhyan rakhne wali baatein
1. **Pehle WAL, phir MemTable:** write ko pehle WAL mein likh kar fsync karo, tabhi MemTable mein daalo. Warna crash par RAM ka data kho jaata hai.
2. **Tombstone WAL mein bhi likhna hai:** replay par `Delete` records bhi wapas aane chahiye, warna delete hui keys zinda ho jaayengi.
3. **Replay mein order aur partial record:** records usi order mein chalao jisme likhe gaye the. Aakhri record crash mein adhoora ho sakta hai, to checksum/length se pakdo aur use ignore karo.
4. **`approx_size` replay ke baad:** replay bhi `put`/`delete` se hi chalao, taaki size sahi ginta rahe. Overwrite par size ghatta nahi, ye jaanbujh kar hai.
5. **`MemTable` ko `Engine` se jodna** WAL ke baad hi hoga.
