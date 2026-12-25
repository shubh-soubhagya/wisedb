# Day 60: HNSW graph quality, tuning aur parallel build

- `hnsw/build.rs`: `insert_bulk` (scoped threads, har node ka lock; pehle dhoondo, phir layer 0 se upar jodo).
- `hnsw/tune.rs`: `reorder` (BFS / RCM), `tune_ef` (leave-one-out), `ef_for_k` (bade `k` ke liye).
- `patience` (early termination, default band). DB: `WITH (recall = N)` (`{{KW_RECALL}}`), schema format v4, bade load par
  parallel build, data double hone par background thread mein dobara tune.
- Harness: `--build-threads`, `--targets`, `+bfs` / `+rcm` / `patienceN`; `scripts/vecbench/{grid,final,safe}.ps1`
  (resumable, below-normal priority, battery par intezaar).
- Review mein mile aur theek kiye: aadha juda node doosre threads ko dikhta tha; tuned `ef` bade `k` par chhota; retune
  indexer thread ko seconds tak rokta tha.
- Mutation checks (har ek par test fail hua): ek taraf hi link; tune apna node dekhe; patience ignore; schema v4 band;
  executor tuned `ef` ignore; retune shart badli; reorder `by_id`; upar se linking; `ef` `k` ke saath na badhe (do
  jagah); retune indexer thread par; indexer retune bulaye hi nahi.
- Beech mein PC band hua (bijli / garmi, wajah pata nahi): baaki benchmarks 6 threads par chale.
- Nateeje: `docs/vector-research.md` "Day 60". Faisle: decision 0051.
