# Day 63: filter ke saath vector search

- `hybrid.rs`: `checked_search` (nazdeeki rows par seedha filter, list banaye bina), `FilterEstimate::choose` +
  `prefilter_threshold` (planner ki kimat). Executor: `nearest_where`; EXPLAIN mein `Nearest[Partition]`, `Nearest[PostFilter]`,
  `Nearest[Acorn]` bhi.
- `hnsw/acorn.rs`: `search_filtered` (raasta khud badle) aur `search_acorn` (2-hop). `hnsw/groups.rs`: ek index mein har
  partition ka apna graph.
- DDL: naya placeholder `{{KW_PARTITION_BY}}`. Asli word user chunega. Graph file version 3, schema format 6 (sirf partition ho to).
- Partition column ke stats bhi ANALYZE mein bante hain.
- Harness: `vecbench run --filter` (labels random / near / far, 0.1-50%), `scripts/vecbench/filter.ps1`; DB ke andar
  `bench_ann_filter`.
- Tests: `wisedb-model/tests/ann_filter.rs` (6), `hnsw/groups.rs` unit test, exec `stats.rs` (planner + partition), lang DDL.
- Mutation checks: 19 badlav. Ek (executor ka fallback) pehle bach gaya. Uske liye joda door wala filter test ek **asli
  bug** nikaal laaya: bahut door ke guchhe graph ka alag tukda ban jaate hain aur filter wali search 3 ki jagah 0 rows deti
  thi (Day 63 se pehle bhi). Ab seeds se dobara, phir zaroorat par exact.
- Seekh: `partition` naam ka slot wide-column `CreateTable` mein pehle se tha; "sirf hnsw" wali jaanch ne use bhi rok diya tha,
  tests ne pakda.
- Faisla: `docs/decisions/0054-filtered-vector-search.md`. Naap: `docs/vector-research.md` "Day 63".
