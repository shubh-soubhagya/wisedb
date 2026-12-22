# Day 36: async HNSW indexing

- Txn: `append_log` (commit ts wali key, usi atomic batch mein).
- Model: naya `indexer.rs` (background thread, index log, backpressure, trim, `AnnStats`); `commit` ab graph nahi chhoota; search delta padhti hai.
- Server: `--ann-max-delta`, indexer 5 s se zyada peeche ho to log.
- Tests: `wisedb-model/tests/ann_async.rs` (11), `append_log_keys_carry_the_commit_ts`. Purane `ann.rs` test mein `wait_ann_indexed()` joda (graph ab commit ke saath nahi badalta).
- Mutations (har ek APPLIED aur kam se kam ek test fail): ann delta ignore; hybrid delta ignore; delta filter ignore; apni writes ke liye extra candidates nahi; adhoora batch "poora" maana; backpressure hata; trim delete hata; log mein vector ki jagah tombstone.
- Bug 2 probe purane code par fail hua; bug 1 latent tha (dekho decision).
- Benchmark (`bench_ann`): `docs/benchmark.md`. Decision: [0030](../decisions/0030-async-ann-indexing.md).
