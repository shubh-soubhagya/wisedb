# Day 58: vector research harness + baseline

- Naya crate `wisedb-vecbench`: `VectorIndex` trait, variants ki registry (jo nahi bane wo `n/a`), sweep, CSV, SVG chart.
- `Hnsw::search_with_stats`: distance computations, nodes visited, heap ops (`SearchStats`).
- Datasets SIFT1M, GloVe-100, DBpedia-1536d-100k (768d nahi mila jo 2 GB se chhota ho).
- Baseline aur FAISS reference: `docs/vector-research.md`.
- Tests: `wisedb-vecbench/tests/harness.rs` (10k synthetic end-to-end, recall, fvecs). Mutation: recall mein `take(k)`
  hataya to test fail hua.
- Nahi hua: full `M x efC` grid 1M par (ek build 41 minute); Day 60 mein 100k subsets par.