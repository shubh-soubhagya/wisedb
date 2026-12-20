# Day 22: Executor

**Goal:** `Op` ko chalana: language text -> parse -> execute -> result.

**Banaya:** naya crate `wisedb-exec` (`executor`, `session`, `applier`, `eval`, `error`). Pehle model/lang mein tayyari:
- `HnswSettings` + `VectorColDef.hnsw` (schema mein ANN on/off, `M`, default `ef`); `ModelDb::index` index ka `M` use karta hai.
- `ModelTxn::{drop_table, enable_ann, kv_put, kv_get}`, `ModelStore::drop_table`, key kind `0x10` (raw KV).
- lang: document collection ke liye `cols` optional; vector literal `[1, 2.5]` row values mein.

**Tests (`tests/exec.rs`, 10):** relational CRUD + filter/limit/projection/Null; secondary index use + maintenance; error paths; wide-column partition reads/modify/remove; documents; nearest exact == ANN == hybrid (3 filter kisme); Begin/Commit/Rollback + auto-commit atomicity; do sessions ka write conflict (first committer wins); kv + drop + consistency; poori script end-to-end. Saare 14 `Op` chalte hain.

**Mutation:** `plan_filter` ko `Filter::None` lautane diya -> `nearest_exact_ann_and_hybrid_agree` fail.

**Plan se farak:** plan ka serialized `Command` (WriteBatch) Day 24 (Raft) tak taala; `Applier` trait abhi se hai.

**Agle din (23):** gRPC server (tonic, `spawn_blocking`) aur CLI REPL (rustyline).
