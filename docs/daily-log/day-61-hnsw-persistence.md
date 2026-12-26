# Day 61: HNSW persistence + cleanup

- `ann_file.rs` (file ka dhaancha, crc), `hnsw/persist.rs` (graph <-> file), `indexer/upkeep.rs` (checkpoint, load,
  cleanup, alag thread). `hnsw.rs`: insert = `plan_insert` + `finish_insert`. `build.rs`: `push_unlinked` + `link_from`.
- `ModelDb`: `set_ann_checkpoint`, `checkpoint_ann`, `clean_ann`; `AnnStats`: `checkpoints`, `loads`, `rejected_files`,
  `cleanups`.
- Tests: `wisedb-model/tests/ann_persist.rs` (12). Benchmark: `bench_ann_load`.
- Faisla: `docs/decisions/0052-hnsw-persistence-cleanup.md`. Naya query word koi nahi.
- Mutation checks: 15 badlav (trim ki seema, trim nishaan, epoch, params, crc, version, registered, orphan, tmp, reset,
  cleanup, interval, deleted flag, ...), har ek par koi test fail hua. `clean_ts` wala pehle bach gaya tha: uske liye
  `writes_during_a_cleanup_reach_the_new_graph` joda.
- Test nahi: checkpoint se pehle ka WAL fsync (asli power cut chahiye), aur cleanup ka chalte `ef` tune ke liye rukna.
- Naap (SIFT 100k): build 11.5 s, file se load 0.3-0.4 s. `docs/benchmark.md`.
