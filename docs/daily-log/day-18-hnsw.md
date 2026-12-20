# Day 18: HNSW (algorithm)

**Goal:** HNSW insert/search/soft-delete, `FlatIndex` ground truth, recall naapna. (Plan ka Day 18-19: aaj algorithm, kal storage integration + 100k checkpoint.)

**Banaya:** `hnsw.rs`: `Hnsw`, `HnswParams`, `FlatIndex`. `tests/hnsw.rs` (10 tests).

**Tests:** recall@10 (L2/Cosine/Dot) >= floor, ef badhne par recall kam nahi hota, empty/single/k edges, delete/update/reinsert, sab delete phir reuse, filter, seed determinism, duplicate vectors, proptest: chhote graph (n<=13) **exact** FlatIndex ke barabar (deletes samet), bade graph par nateeje well-formed (sorted, unique, deleted nahi, distance sahi), `check_invariants` (degree limit, links valid, entry sabse oonche layer par).

**Mutation:** backlink banana band kiya -> 7/10 tests fail. Restore -> pass.

**Naap:** release recall@10: L2 0.998, Cosine 0.994, Dot 0.996 (3000 x 32d, ef=64).

**Gotcha:** debug build mein recall tests 48 s lagte the -> debug mein size /4 (8 s).

**Agle din (19):** `HnswIndex` wrapper (`RwLock<Hnsw>`), vector pk <-> u64 node id, startup par vectors se rebuild, commit ke baad insert, 100k x 128d checkpoint (recall > 0.9, latency ~1 ms).
