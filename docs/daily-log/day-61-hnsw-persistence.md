# Day 61: HNSW persistence + cleanup

- `ann_file.rs` (file ka dhaancha, crc), `hnsw/persist.rs` (graph <-> file), `indexer/upkeep.rs` (checkpoint, load,
  cleanup, alag thread). `hnsw.rs`: insert = `plan_insert` + `finish_insert`. `build.rs`: `push_unlinked` + `link_from`.
- `ModelDb`: `set_ann_checkpoint`, `checkpoint_ann`, `clean_ann`; `AnnStats`: `checkpoints`, `loads`, `rejected_files`,
  `cleanups`.
- Tests: `wisedb-model/tests/ann_persist.rs` (11). Benchmark: `bench_ann_load`.
- Faisla: `docs/decisions/0052-hnsw-persistence-cleanup.md`. Naya query word koi nahi.
