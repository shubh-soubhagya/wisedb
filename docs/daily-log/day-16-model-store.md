# Day 16: ModelStore (relational, wide-column, document)

**Goal:** teeno data models transaction ke andar, secondary index usi txn mein.

**Banaya:** `Txn::scan` (wisedb-txn), `wisedb-model::store` (`ModelStore`, `WideRow`), schema mein `IndexDef`/`indexes`/`clustering_desc`, error variants `RowExists`, `NotFound`, `WrongModel`.

**Tests:** txn: `txn_scan_matches_model` proptest + unit test (19). model/store: 6 unit/integration + proptest `relational_with_index_matches_model` (rows aur index dono model se, rollback samet). Mutation: upsert mein purani index entry hatana band kiya -> 2 tests fail; restore -> pass.

**Gotchas:** (1) `BTreeMap::range` start>end par panic karta hai: `Txn::scan` pehle `start >= end` guard karta hai. (2) Index value khaali `b""` engine mein theek chali.

**Agle din (17):** vector type: `Datum::Vector` storage, distance functions (cosine/L2/dot), brute-force search; HNSW baad mein.
