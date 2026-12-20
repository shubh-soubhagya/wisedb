# Day 17: Vectors + brute-force search

**Goal:** vector column, distance functions, exact top-k.

**Banaya:** `vector.rs` (distance, encode/decode, is_finite), `VectorColDef.index_id` (+ catalog allocation), vector key space maintenance in `ModelStore` (insert/upsert/delete), `ModelStore::vector_search` -> `VectorHit`.

**Tests:** `tests/vector.rs`: distance basics, bytes roundtrip/bad length, ties/k edge cases/nulls/dim/NaN query, bad vectors rejected, update/delete/rollback/restart, proptest vs naive sort (3 metrics, 64 cases). Mutation: upsert mein purana vector na hatane par test fail.

**Naap:** 10k x 128d top-10 ~28 ms (release, `--ignored`).

**Agle din (18):** HNSW graph (key kind 0x07), recall brute-force se naapna.
