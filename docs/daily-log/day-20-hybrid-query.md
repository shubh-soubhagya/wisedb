# Day 20: Hybrid query (filter + vector)

**Goal:** `docs(id, category, embedding)`: "category = X aur query ke nearest k", dono strategies, FlatIndex / naive se compare, ek snapshot par.

**Banaya:** `hybrid.rs` (`Filter`, `HybridStrategy`, `HybridOptions`, `HybridHit`, `HybridResult`, `ModelTxn::hybrid_search`), `ModelStore::index_lookup_pks`.

**Tests (`tests/hybrid.rs`, 7):** PreFilter exact (4 selectivity) aur graph nahi banta; FilteredAnn filter maanta hai aur recall >= 0.9 (naap: sab 1.0); ef=1 se bhi k nateeje, k > matching; Auto ka chunav; `Filter::None` aur `PkIn` (duplicates, maujood nahi); errors (galat index / value type / dim / column); same snapshot: apni insert, rollback, snapshot isolation, category badalna, delete, dono strategies par.

**Mutation:** FilteredAnn ka filter closure tod diya (hamesha true) -> 3 tests fail. (Pehli koshish mein string match nahi hua, mutation laga hi nahi tha; "pass" ko sabit na maana, sahi pattern se dobara kiya.)

**Naap:** docs/concepts/hybrid-query.md (crossover ~ 1000 matching).

**Agle din (21):** pluggable command layer: `Op` enum (fixed capabilities), language TOML (**aap** command words bharenge), generic parser. Koi keyword hard-code nahi.
