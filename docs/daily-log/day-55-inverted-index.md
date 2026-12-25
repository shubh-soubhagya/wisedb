# Day 55: GIN jaisa inverted index (JSON paths + array elements)

## Bana
- `wisedb-model::inverted`: key encoding, diff maintenance, sorted pk streams (intersection / union), backfill.
- `wisedb-lang`: `path` slot, `IndexKind::Inverted`, command `create_inverted_index`.
- `wisedb-exec`: `Plan::Inverted`, document + relational JSON column, hybrid nearest ka filter bhi.
- `wisedb-txn`: `Txn::locked_keys` (row lock ke saath index aur scan ka nateeja ek).
- Tests: `crates/wisedb-exec/tests/inverted.rs` (model test: index wali vs bina index collection), cluster test.
- Benchmark: `cargo run --release -p wisedb-bench --bin bench_inverted -- [docs]` (default 100000; numbers abhi record nahi).

## Naya placeholder (`lang/wisedb.lang.toml`)
`{{KW_CREATE_INVERTED_INDEX}}`.

## Example (dummy words, `lang/test.lang.toml`)
```
kw_make kw_doc posts;
kw_make kw_inv posts;                 # saare paths
kw_make kw_inv posts . meta.tags;     # sirf ek path
kw_get id kw_from posts kw_when meta.tags kw_has 'travel' kw_and author.id == 7;
```

Faisle aur seemayein: `docs/decisions/0045-inverted-index.md`.
