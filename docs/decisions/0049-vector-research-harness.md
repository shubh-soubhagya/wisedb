# 0049: Vector research harness (Day 58)

## Faisla
- Alag crate `wisedb-vecbench` (bin `vecbench`): `rayon` / `plotters` jaisi dependencies database crates mein na aayein.
- Datasets HDF5 / parquet se `scripts/vecbench/convert.py` `.fvecs` / `.ivecs` mein badalta hai; Rust sirf ye do format
  padhta hai. `hdf5` crate C library (cmake) maangta hai, Windows par jhanjhat.
- `VectorIndex` trait + registry: naya variant = ek `match` arm. Jo nahi bana wo `n/a`.
- Recall **id-based** hai (ann-benchmarks distance-threshold wala). Duplicate vectors wale data par hamara recall thoda
  kam dikh sakta hai.
- Flat (brute force) sirf 100 queries par: 1M vectors par ek query ~170 ms.
- Full `M x ef_construction` grid 1M par ek thread se ghanton leta (SIFT1M ka ek build 41 minute). Isliye grid
  **100k subsets** par, aur 1M par sirf `M=16, ef_construction=200`.
- QPS ek thread aur saare threads, 3 run ka median; recall / counters ek run se (deterministic).
- Numbers ki CSV aur SVG `docs/vector-results/` mein commit; datasets kabhi nahi.

## Jo nahi hua
- 768d text-embedding set: ann-benchmarks jaisa 768d HDF5 jo mila (cohere-768) 3.08 GB ka tha, 2 GB ki seema se upar.
  Uski jagah DBpedia OpenAI ada-002 **1536d, 100k** (parquet, 0.6 GB).
- hnswlib reference nahi (Windows par compiler chahiye); FAISS `HNSWFlat` (pip wheel) liya, alag venv mein.
