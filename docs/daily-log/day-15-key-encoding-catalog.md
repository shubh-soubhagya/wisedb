# Day 15: Key encoding + catalog

**Goal:** naya crate `wisedb-model`; saare data models ke liye ek key scheme; schema types; transaction ke andar catalog.

**Kya bana:** `datum.rs` (Datum + Ord), `encoding.rs`, `keys.rs`, `schema.rs` (validate, check_row), `catalog.rs` (create_table, get_table), `error.rs`.

**Checkpoint (plan):** proptest `a < b => enc(a) < enc(b)`: `tests/encoding_props.rs`, 2000 cases, ordering **dono taraf** (cmp equality), Desc, composite, roundtrip, hostile/truncated input, prefix_end.

**Tests:** model 6 catalog + 12 props. Poora workspace 3 baar green (storage 124, txn 17, api guards).

**Gotchas:** (1) clippy `as_chunks` lint; (2) `TxnManager::open` already `Arc` lautata hai.

**Agle din (16):** `ModelStore`: relational/wide/document ops transaction mein; `Txn::scan` (local writes + snapshot merge) chahiye; secondary index usi txn mein.
