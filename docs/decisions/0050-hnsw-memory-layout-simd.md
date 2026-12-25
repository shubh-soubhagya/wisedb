# 0050: HNSW memory layout, SIMD aur speed flags (Day 59)

## Faisla
- Har speed change `HnswOptions` ka ek flag; `HnswOptions::legacy()` purana raasta. Public API (`Hnsw::new`) same.
- Default on: flat aligned vectors, flat layer-0 links, thread-local visited pool, AVX2/AVX-512/NEON kernels (runtime
  detect), cosine normalize + dot, prefetch. Default off: sorted small-ef queue, f16 (feature `vec-f16`).
- Kernels `simd.rs` mein, ek baar detect, phir function pointer. Unsafe sirf wahin aur `hnsw_store.rs` mein.
- Flat buffer 16-float blocks (64 byte aligned) mein pad hota hai par kernel ko sirf `dim` floats milte hain: warna jodne
  ka kram nested layout se alag hota aur jawab last bit mein badalte.
- L2 andar squared rehta hai, `sqrt` sirf bahar jaate waqt.

## Nateeje
`docs/vector-research.md` "Day 59": sab flags ke saath recall 0.95 par QPS SIFT-200k mein 2.15x, DBpedia-50k (1536d) mein
1.66x.

## Dhyan dene wali baatein
- SIMD / normalize se distances 1-2 ULP alag: purane do tests jo `==` se `FlatIndex` se milate the ab 1e-5 tolerance se
  milate hain. DB ka search distance waise bhi storage ke vector se dobara nikalta hai.
- `vector::distance` (Flat search, delta, verify) bhi ab SIMD kernel use karta hai.
- Visited pool har thread par `2 bytes x sabse bade graph ke nodes` pakde rehta hai; ye memory budget mein nahi ginta.