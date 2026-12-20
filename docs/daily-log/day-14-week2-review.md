# Day 14: Buffer + Week 2 review

## Week 2 checkpoint
| Checkpoint | Haal |
|---|---|
| Proptest transactions + random crashes | Haan: SI model proptest (64 cases) mein ab `Restart` (saaf crash) aur `TornCommit` (commit ka WAL record beech se kata). Torn commit poora gayab hona chahiye, ts peeche aana chahiye. Mutation se dekha: torn truncation hata do to test fail. |
| Benchmarks recorded | Haan: README mein (Day 12), Day 13 ke baad dobara naape, koi saaf regression nahi. |
| Storage API freeze | Haan: [decisions/0012](../decisions/0012-api-freeze.md), `tests/api_surface.rs` dono crates mein. |

## Kya badla
- Txn proptest: `Restart`, `TornCommit(slot, cut)`.
- Public API ko stable vs internal mein baanta: internals `#[doc(hidden)]`.
- `StorageError`, `TxnError`, `SyncMode` `#[non_exhaustive]`.
- API guard tests (7 storage + 2 txn).
- Ek rustdoc warning (`Box<dyn ...>` backtick) theek.

## Week 2 ke khule sawaal (honest list)
- **CI/Linux abhi tak kabhi nahi dekhi**: `#[cfg(unix)]` code (`sync_dir`, `read_exact_at`) kabhi compile nahi hua. Week 3 se pehle ek baar GitHub Actions ka result dekhna chahiye.
- `EveryN` WAL buffered: process crash par aakhri ~N-1 writes ja sakte hain (decision 0010).
- Txn commit lock commits ko serialize karta hai; group commit ka fayda transactions ko nahi.
- Snapshot Isolation, serializable nahi (write skew).
- GC lazy (compaction mein aayi files par); poori safai `compact_all`.
- Crash testing "saaf drop + WAL tail kaatna" hai; asli power-fail (fsync reorder) simulate nahi hota.

## Week 3 ke liye
Day 15: key encoding + catalog (order-preserving encoding; `MvccDb` ke upar). `encode_key`/`decode_key` ka escaping scheme yahan bhi kaam aayega.
