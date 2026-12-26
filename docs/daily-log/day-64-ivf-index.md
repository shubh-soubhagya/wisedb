# Day 64: IVF-Flat vector index

- `engine.rs`: `Engine { Hnsw, Ivf }`. Commit log, delta, background indexer, checkpoint, epoch, swap: sab ek hi; IVF ki alag copy nahi.
- `ivf.rs` + `ivf/{kmeans,upkeep,tune,persist}.rs`: k-means++, aligned lists, tombstones, compaction, drift ka naap, `nprobe` ka
  chunaav, checkpoint (file version 4). `nprobe = nlist` = theek brute force.
- `ann_search.rs`: IVF ka jawab hamesha transaction ke snapshot ka. Delta / apni writes / snapshot ke baad badli rows index search
  se bahar, alag se jaanchi jaati hain.
- DDL: naye placeholders `{{KW_IVF}}`, `{{KW_NLIST}}`, `{{KW_NPROBE}}`. Asli words user chunega.
- Planner: IVF ke liye alag kimat (`choose_ivf`, `prefilter_threshold_ivf`).
- Harness: `ivf_flat@x1|x4|x16`, `--drift`, `scripts/vecbench/ivf.ps1`; DB ke andar `bench_ann_ivf`.
- Tests: `wisedb-model/tests/ann_ivf.rs` (15), `ivf/{tests,kmeans}.rs` (8 + 6), exec `stats.rs` (planner), lang DDL, harness.
- Mutation checks: 16 badlav. Ek bacha (barabar doori par pk ka kram); `equal_distances_are_ordered_by_key_not_by_insert_order`
  joda, ab wo bhi pakda jaata hai. Pehli mutation par retrain wala test fail hone ki jagah **atak** gaya tha: `stop` ab drop par bhi lagta hai.
- Seekh: drift ka nuksaan recall mein nahi, raftaar mein dikhta hai (kuch lists bahut badi).
- Nahi bana: IVF-PQ (stretch).
- Faisla: `docs/decisions/0059-ivf-index.md`. Naap: `docs/vector-research.md` "Day 64".
