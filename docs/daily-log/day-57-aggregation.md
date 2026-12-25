# Day 57: Aggregation pipeline

## Kya bana
- `group by`, `having`, `count / sum / avg / min / max`, alias, `order by`, `limit`, `offset`: relational, wide partition,
  document (nested paths) teeno par. Words language file se (`[functions]`, `alias`, fetch pattern ke naye stages).
- `HashAgg` / `StreamAgg` / `TopN` / `CountKeys`, `work_mem` ke andar; `EXPLAIN` mein naam.
- Benchmark binary `bench_aggregate` (numbers abhi record nahi: machine busy thi).

Faisle: `docs/decisions/0048-aggregation-pipeline.md`.

## Tests
`crates/wisedb-exec/tests/aggregate.rs` (Vec reference model test, top-n property, work_mem, overflow, stream, params,
EXPLAIN, Instagram example), `agg.rs` mein partial / merge property test, cluster mein STRONG aggregate.
