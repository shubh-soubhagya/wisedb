# Day 59: HNSW low-level speed

- `simd.rs` (portable, AVX2+FMA, AVX-512F, NEON, prefetch), `hnsw_store.rs` (aligned flat vectors, fixed-slot layer-0
  links), thread-local scratch (visited epoch, heaps), `HnswOptions`, `Hnsw::relayout`.
- `vecbench run --base <spec>`: ek graph, kai layouts, baari-baari (A/B).
- Tests: `hnsw_speed.rs` (kernels vs seedha loop, flags jawab nahi badalte, epoch wrap, cosine zero vector, relayout,
  f16), `hnsw_alloc.rs` (warm search = sirf jawab ka allocation).
- Mutation checks (har ek par test fail hua): epoch wrap ka `fill(0)` hataya; portable aur AVX2 tail hataya; `out.clone()`
  se extra allocation; flat links mein ek slot kam; zero-vector normalize guard hataya; relayout mein deleted flags hataye.
- Prefetch ka koi behaviour test nahi ho sakta (sirf hint); uska asar benchmark mein hai.
- Nateeje: `docs/vector-research.md`.