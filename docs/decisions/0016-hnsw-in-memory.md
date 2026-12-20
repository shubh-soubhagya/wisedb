# 0016: HNSW memory mein, algorithm pehle alag

1. **Plan ke mutabik graph memory mein**, vectors storage mein source of truth (Day 19: startup par rebuild, commit ke baad insert). Graph ko `0x07` keys mein persist karna optional stretch hai.
2. **Algorithm alag module, storage-agnostic** (`u64` ids): reproducible tests (seeded), `FlatIndex` se seedha compare, aur integration ka risk alag.
3. **`rand` crate nahi**: splitmix64 (10 line). Dependency kam, determinism pakki.
4. **Soft delete**, graph repair v2 mein. Cost: bahut deletes ke baad graph mein "bhoot" nodes; rebuild se saaf.
5. **Locking nahi andar**: `&mut self` insert. Upar `RwLock<Hnsw>` lagega (Day 19): search parallel, insert exclusive. Plan ka per-node lock design zyada complex aur is scale par fayda kam.
6. **Heuristic + keep-pruned** (paper ka Algorithm 4): recall behtar, thodi zyada compute.
7. **Debug builds mein recall tests chhote** (`cfg!(debug_assertions)`): workspace `cargo test` tez rahe; `--release` par poora size.
