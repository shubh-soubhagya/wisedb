# Day 41: merge operators + conflict mode

## Kya bana
- MVCC merge version (tag 2, format 1), `MergeOperator`, read/scan/compaction fold, 16 par materialize.
- `Txn::merge`, read set tracking, `skip_conflict_check`; skip wali commits ts order mein append.
- `Op::Merge`, `Op::SetConflictMode`, `Op::ShowConflicts`; language placeholders.
- `conflict_mode` table option (schema format 2), hot-key count-min sketch, `conflicts_by_table`.
- Benchmark: `cargo run --release -p wisedb-bench --bin bench_merge` (numbers abhi record nahi).

Faisle: `docs/decisions/0038-merge-operators.md`.

## Seekha
- Sirf operands jama karna write sasta karta hai par hot key ka read mehenga; chain ki seema zaroori hai.
- Commutative writes conflict check hata dein to "WAL order = ts order" wali chhupi maanyata toot jaati hai.

## Bharne wale placeholders (`lang/wisedb.lang.toml`)
`KW_ADD`, `KW_MAX`, `KW_MIN`, `KW_SET_APPEND`, `KW_CONFLICT_MODE`, `MODE_STRICT`, `MODE_LAST_WRITER_WINS`,
`KW_CONFLICT_STATS`.
