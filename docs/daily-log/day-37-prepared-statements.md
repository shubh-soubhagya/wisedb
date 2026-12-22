# Day 37: prepared statements + params

- Lang: `prepare` / `bind`, `Prepared`, `PreparedCache`; `[meta] param`. Test language: `kw_arg`. Template: commented `{{PARAM}}`.
- Server: `Prepare` RPC, `statement.rs`, `--max-prepared`; execute, stream aur cursor teeno params lete hain; cluster bhi.
- CLI: `--param`.
- Tests: `wisedb-lang/tests/prepared.rs` (6), `wisedb-server/tests/prepared.rs` (5), `cluster.rs::prepared_statements_replicate_through_raft`, CLI ka `params_are_typed_and_keep_their_order`.
- Mutations (har ek APPLIED aur test fail): statement offset ignore; NaN check hata; LRU touch hata; marker clash allow; kharab JSON Null; text + id allow; `--max-prepared` ignore.
- Galti: pehle test language mein marker `?` rakha, jisse ek purana lex-error test toot gaya; dummy word `kw_arg` kiya.
- Benchmark: `docs/benchmark.md`. Decision: [0031](../decisions/0031-prepared-statements.md).
