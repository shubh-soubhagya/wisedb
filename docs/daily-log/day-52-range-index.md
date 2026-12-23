# Day 52: Range + composite secondary index, ORDER BY via index

## Kya bana
- Composite secondary index (`asc` / `desc` per column) aur unique index (`create_index_with`).
- Range scan: primary key aur index dono par (`KeyRange`, `scan_pk_range_iter`, `scan_index_range_iter`).
- Operators `<=`, `>=`, between; `ORDER BY` + `limit` (index se, warna top-k sort); cursor / stream dono par.
- Planner alag module `wisedb-exec/src/plan.rs` mein.
- Catalog format v2 (v1 padha jaata hai).

## Tests
- `wisedb-model/tests/range.rs`: composite index aur pk range vs BTreeMap model (random), cursor resume, unique,
  catalog v1 / v2.
- `wisedb-exec/tests/range.rs`: ORDER BY + limit sirf utni rows padhe, range, pk prefix, sort + work_mem, cursor,
  -0.0, Null, wide / document, random query vs Rust oracle.
- `wisedb-lang/tests/lang.rs`: naye operators, order_list, composite / unique syntax, purani language file.

## Benchmark
`cargo run --release -p wisedb-bench --bin bench_range` (bina index vs `(user, at desc)`). Numbers abhi record nahi.

## Placeholders jo bharne hain (`lang/wisedb.lang.toml`)
`OP_LE`, `OP_GE`, `KW_BETWEEN`, `KW_ASC`, `KW_DESC`, `KW_ORDER_BY`, `KW_UNIQUE`.

Faisle: `docs/decisions/0039-range-index.md`.
