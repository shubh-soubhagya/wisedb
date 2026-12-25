# Day 56: Stats / ANALYZE, cost-based planner, EXPLAIN

## Bana
- `wisedb-model::stats`: HyperLogLog, histogram, common values, inverted term stats, catalog cache, auto-analyze.
- `wisedb-exec::cost` (naya) aur `plan.rs`: stats hon to sabse sasta rasta, warna purane niyam.
- `wisedb-exec`: `Op::Analyze`, `Op::Explain`, hybrid PreFilter seema rows ke hisaab se.
- `wisedb-lang`: commands `analyze`, `explain`; slot kind `statement`.
- Tests: `crates/wisedb-exec/tests/stats.rs`, `stats.rs` ke unit tests.

## Naye placeholders (`lang/wisedb.lang.toml`)
`{{KW_ANALYZE}}`, `{{KW_EXPLAIN}}`.

## Example (dummy words, `lang/test.lang.toml`)
```
kw_analyze users;
kw_explain kw_get id kw_from users kw_when city == 'Pune';
```

## Decision
`docs/decisions/0047-stats-cost-planner-explain.md`.
