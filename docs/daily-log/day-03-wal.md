# Day 3: Write-Ahead Log (WAL)

**Goal:** crash-safe writes: pehle disk par log, phir MemTable. Crash ke baad log replay karke MemTable wapas.
**Status:** Done. fmt clean, clippy `-D warnings` clean, `cargo test --workspace` 34 tests pass (Windows par chalaya). CI Windows + Ubuntu ke liye likhi hai, par abhi push nahi hui, isliye wo green hai ya nahi ye abhi pata nahi.

## Part A: Day 1 ke chhoote hue kaam

### 1. Workspace dependencies
Root [Cargo.toml](../../Cargo.toml): `members = ["crates/*"]` aur `[workspace.dependencies]` mein `bytes`, `crossbeam-skiplist`, `proptest`, `thiserror`, `crc32fast`, `tempfile`. Versions `cargo search` se liye. Crate ab `bytes.workspace = true` likhta hai.

```powershell
cargo search thiserror --limit 1
cargo search crc32fast --limit 1
cargo search tempfile --limit 1
```

### 2. Root config files
| File | Kaam |
|---|---|
| `rust-toolchain.toml` | `stable` + rustfmt + clippy, taaki sab ke paas wahi toolchain ho |
| `rustfmt.toml` | `edition = "2021"` |
| `.gitattributes` | `* text=auto eol=lf` (line endings ek jaise), `*.pdf binary` |
| `.gitignore` | `/data/`, `*.log`, `.vscode/`, `.idea/` jode (`*.log` mein `wal.log` bhi aata hai, jo runtime ka data hai) |

### 3. CI
[.github/workflows/ci.yml](../../.github/workflows/ci.yml): `windows-latest` aur `ubuntu-latest` par `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

### 4-6. error.rs, batch.rs, engine.rs
- `StorageError { Io(#[from] io::Error), Corruption(String) }` + `Result<T>`.
- `BatchOp { Put, Delete }` aur `WriteBatch` (new, put, delete, len, is_empty, iter) + tests.
- `Engine: Send + Sync` (put, get, delete, scan, write_batch), `Key`/`Value` = `Bytes`, aur compile-time dyn-compatibility check.

### 7. memtable.rs
- `len()` ka comment theek kiya: crossbeam ka `SkipMap::len()` ek atomic counter padhta hai, to **O(1)** hai. Maine ye source mein confirm kiya (`hot_data.len.load(Relaxed)`), sirf maan nahi liya. Concurrent writes ke dauran ye sirf andaaza hai.
- `iter()` jodi: poori MemTable sorted order mein (tombstone samet). Day 4 flush ko chahiye.

## Part B: WAL

### Files
| File | Kaam |
|---|---|
| [wal.rs](../../crates/wisedb-storage/src/wal.rs) | `WalRecord`, `SyncMode`, `encode_record`/`decode_record`, `Wal` (open/append/sync), `replay`/`replay_prefix` |
| [db.rs](../../crates/wisedb-storage/src/db.rs) | `Db`: `Mutex<Wal>` + `MemTable`, `Engine` implement karta hai |

### Record format
`| crc32 (4B) | len (4B) | type (1B) | payload |`, little-endian. Poori vyakhya: [concepts/wal-and-fsync.md](../concepts/wal-and-fsync.md).

### Replay ke niyam
| Haalat | Natija |
|---|---|
| File nahi hai | Khaali (naya DB) |
| Aakhri record adhoora ya bad crc, uske baad kuch nahi | Wahin ruko, **error nahi** |
| Bad crc ke baad bhi sahi record | `Corruption` error |
| crc sahi par format galat | `Corruption` error |

### Tests (34 mein se Day 3 ke)
| Test | Kya check karta hai |
|---|---|
| `encode_decode_roundtrip_for_every_type` | Put, Delete, Batch (khaali bhi) roundtrip |
| `put_record_has_the_documented_layout` | Bytes haath se check, little-endian |
| `decode_reports_incomplete_and_bad_checksum` | Har prefix `Incomplete`, ek byte badla to `BadChecksum` |
| `crash_recovery_restores_all_keys` | 10,000 keys, delete, overwrite, drop, reopen |
| `torn_write_loses_only_the_last_record` | Aakhri 5 bytes kate, baaki mila, error nahi, aur uske baad naya write bhi reopen par theek |
| `torn_tail_at_every_cut_point_keeps_earlier_records` | Aakhri record ko **har** jagah se kaata |
| `mid_file_corruption_is_an_error` / `open_fails_on_mid_file_corruption` | Beech ka byte badla -> `Corruption` |
| `corrupt_last_record_is_treated_as_torn_tail` | Aakhri record kharab -> error nahi |
| `half_written_batch_is_dropped_entirely` | Aadha batch kata -> uski koi key nahi |
| `every_n_syncs_every_n_appends` | `EveryN(3)` par sync count 0, 1, 1, 2, 3 |
| `concurrent_writes_survive_reopen` | 4 threads, ek shared key, reopen par wahi value |
| `reopened_db_matches_model` (proptest) | Random put/delete/batch, reopen, `BTreeMap` model se match |

## Dikkatein aur seekh
- **Test mein galat byte:** `open_fails_on_mid_file_corruption` mein pehle `data[25]` badla, jo asal mein `len` field mein pad raha tha (payload mein nahi). `len` badalne par record "adhoora" jaisa dikhta aur error nahi aata. Payload ka byte (`28`) badla.
- **Torn tukde ko kaatna:** sirf replay kaafi nahi tha. Dekho [decisions/0002](../decisions/0002-wal-design-choices.md).
- **`BufWriter` ka asli fayda kam hai** kyunki har append ke baad `flush()` hota hai. Ye jaanbujh kar hai.
- **Windows:** reopen se pehle `Db`/`Wal` ko `drop` kiya aur `TempDir` test ke end tak zinda rakha.

## Verify (PowerShell)
```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Day 4 (SSTable) ke liye notes
1. **Flush ka trigger:** `MemTable::approx_size()` ek limit paar kare to `MemTable::iter()` se sorted data (tombstone samet) SSTable mein likho. Tombstone **skip mat karna**, warna neeche ki purani SSTable ki value wapas dikhegi.
2. **WAL ko tabhi mitao jab SSTable poori disk par ho:** pehle SSTable likho aur `sync_all` karo, **phir** naya WAL shuru karo / purana hatao. Ulta kiya to beech mein crash par data kho jaayega. Windows par purani WAL ko hatane se pehle uska `Wal` handle drop karna hoga.
3. **`Db::get` / `scan` badlenge:** abhi `None` ka matlab "nahi mila" hai. SSTable ke baad `None` ka matlab "neeche dekho" hoga, aur `Some(Delete)` ka matlab "ruk jao". `Db::scan` ko MemTable aur SSTables ko merge karna hoga (naya data purane ko dabaye).
