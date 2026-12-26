# Day 62: vector quantization + rerank

- `quant.rs` (trait `Quantizer`, `Codec`) + `quant/{sq8,pq,binary}.rs`; `hnsw/codes.rs` (graph codes par, drift ka
  hisaab); `indexer/retune.rs` (`ef` tune: codes + storage rerank). `simd.rs`: `l2sq_u8`, `bit_dot`.
- Graph f32 par banta hai, phir vectors codes ban jaate hain aur **f32 RAM se hat jaate hain**. Search codes se
  candidates laati hai, distance hamesha storage ke asli vector se.
- DDL: naye placeholders `{{KW_QUANT}}`, `{{KW_QUANT_NONE}}`, `{{KW_SQ8}}`, `{{KW_PQ}}`, `{{KW_BINARY}}`. Asli words user
  chunega.
- `AnnStats::retrains`. Graph file version 2 aur schema format 5: sirf jab quantization maangi gayi ho.
- Tests: `hnsw_quant.rs` (4), `ann_quant.rs` (8), `quant.rs` ke unit tests, exec mein DDL test, vecbench sweep test.
- Mutation checks: 13 badlav (norm, file version, quantization ka milaan, drift, held-out base, candidates, delta, retune,
  schema version, u8 kernel ki poonch, ...). Ek (codec badalne par `ef` dobara tune) pehle bach gaya: uske liye
  `a_new_codec_is_tuned_again` joda.
- Seekh: drift test ka "wahi data" LCG se bana tha, jiske numbers id ke saath sarakte hain. Codec ne sahi pakda, test ka
  data galat tha.
- Benchmark: `vecbench run --quant ...` (`scripts/vecbench/quant.ps1`) aur `bench_ann_quant` (DB ke andar).
- Faisla: `docs/decisions/0053-vector-quantization.md`. Naap: `docs/vector-research.md` "Day 62".
- Test nahi: NEON wala `l2sq_u8` kabhi compile bhi nahi hua (aarch64 target nahi).
