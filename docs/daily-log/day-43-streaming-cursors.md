# Day 43: streaming cursors + lazy pipeline

- Model: lazy iterators (`*_iter`, resume key ke saath), wide rows cells se ek-ek banti hain.
- Executor: `plan_select` + lazy `pipeline`; `limit` iterator `take`. `rows_scanned()` counter. `stream.rs`: `execute_stream`, `Cursor`.
- Server: `ExecuteStream`, `OpenCursor`, `FetchMore`, `CloseCursor`; naya `stream.rs`; cursor reaper; 9 naye flags (README).
- CLI: ab `ExecuteStream` use karta hai, rows aate hi chhapta hai.
- Tests: `wisedb-exec/tests/stream.rs` (12 + 1 ignored 1M-rows), `wisedb-server/tests/streaming.rs` (11), `cluster.rs::streaming_and_cursors_follow_the_cluster_read_rules`.
- 1M rows (release, `--ignored`): `limit 10` = 19 blocks, 10 rows scanned, 0.8 ms.
- Mutations (har ek APPLIED aur test fail): select se `take` hataya; resume key pichhli key ko shamil kare; cursor aage na badhe; sink ka `false` ignore; unbounded channel; send failure ignore; cursor reaper band; stream deadline hata; cluster stream read-gate chhode.
- **Meri galtiyan:** (1) cursor expiry test pehle khokhla tha (`rows: 0` poori table lauta deta tha, cursor khud band ho jaata tha); mutation run ne pakda, test theek kiya. (2) Do mutation jobs galti se ek saath chale aur unhone `service.rs` ko doosri file se overwrite kar diya; git `HEAD` + apne edit se dobara banaya, phir harness badla (har run ka apna backup).
- Benchmark: `docs/benchmark.md`. Decision: [0029](../decisions/0029-streaming-cursors.md).

> Number: ye `docs/plan/master-plan.md` ka Day 43 hai (purani roadmap mein Day 36 tha). Master plan se pehle kiya gaya.
