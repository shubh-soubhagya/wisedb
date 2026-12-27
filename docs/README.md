# WiseDB docs

Docs intent ke hisaab se alag folders mein hain. Kuch dhoondhna ho to pehle apna sawaal dekho:

| Sawaal | Folder | Kya milega |
|---|---|---|
| "Machine par Rust kaise set up karun?" | [setup/](setup/) | Step-wise guide: kya install kiya, kaun si command, kyun. |
| "Ye concept kya hota hai?" | [concepts/](concepts/) | Simple Hinglish mein: skiplist, tombstone, atomics, lifetimes. |
| "Aaj kya banaya, kaise verify kiya?" | [daily-log/](daily-log/) | Roz ka kaam: goal, steps, commands, results, agle din ke liye notes. |
| "Ye faisla kyun liya?" | [decisions/](decisions/) | Chhote decision records: kya chuna, kya chhoda, kyun. |
| "Poora plan kya hai?" | [WiseDB_1_Month_Build_Plan.pdf](WiseDB_1_Month_Build_Plan.pdf) | 1 mahine ka roadmap. |

Repo ki har file ka kaam [../FILES.md](../FILES.md) mein hai. Har din ke test counts, mutation checks aur naap: [test-log.md](test-log.md).

## Index

### setup/
1. [01-windows-rust-environment.md](setup/01-windows-rust-environment.md): rustup, MSVC Build Tools, clippy, rustfmt, rust-analyzer.
2. [02-cargo-workspace.md](setup/02-cargo-workspace.md): workspace aur pehla crate.

### concepts/
- [skiplist-and-tombstone.md](concepts/skiplist-and-tombstone.md)
- [atomics-and-ordering.md](concepts/atomics-and-ordering.md)
- [bytes-and-lifetimes.md](concepts/bytes-and-lifetimes.md)
- [wal-and-fsync.md](concepts/wal-and-fsync.md): WAL, flush vs fsync, crc32, torn write, Mutex vs lock-free.
- [lsm-read-write-path.md](concepts/lsm-read-write-path.md): write/read path, snapshot, flush ka kram, manifest, recovery.
- [sstable-layout.md](concepts/sstable-layout.md): SSTable file layout (v2), blocks, index, checksums, footer.
- [bloom-filter.md](concepts/bloom-filter.md): Bloom filter, false positive, stable hash.
- [merge-iterator.md](concepts/merge-iterator.md): k-way merge, heap, nayi source jeetti hai, lazy scan.
- [compaction.md](concepts/compaction.md): L0 -> L1, tombstone kab hatta hai, manifest ka atomic edit.
- [mvcc-keys.md](concepts/mvcc-keys.md): versions, internal key, order-preserving escape, `get_at` / `scan_at`.
- [transactions.md](concepts/transactions.md): snapshot isolation, first-committer-wins, write skew, commit ka kram.
- [mvcc-gc.md](concepts/mvcc-gc.md): watermark, purane versions ka GC, `expand_range`, `compact_all`.
- [performance.md](concepts/performance.md): group commit, block cache, EveryN buffering, benchmark ke numbers.
- [config-and-observability.md](concepts/config-and-observability.md): TOML config, validation, `tracing` logs, counters.
- [key-encoding.md](concepts/key-encoding.md): order-preserving encoding, composite/desc keys, key kinds.
- [model-store.md](concepts/model-store.md): relational/wide/document ops, secondary index, `Txn::scan`.
- [vector-search.md](concepts/vector-search.md): vector storage, distance metrics, top-k heap, brute-force ki raftaar.
- [hnsw.md](concepts/hnsw.md): HNSW graph, levels, beam search, heuristic, soft delete, dials, recall ke naap.
- [ann-integration.md](concepts/ann-integration.md): graph + transactions + storage, snapshot verify, rebuild (apply ab async hai: decision 0030).
- [hybrid-query.md](concepts/hybrid-query.md): filter + vector, PreFilter vs FilteredAnn, crossover naap.
- [command-layer.md](concepts/command-layer.md): `Op`, language TOML, generic parser, template validate.
- [executor.md](concepts/executor.md): `Executor`, `Session`, auto-commit, planner, `Nearest`.
- [server-cli.md](concepts/server-cli.md): gRPC `Execute`, sessions, `spawn_blocking`, REPL.
- [raft.md](concepts/raft.md): openraft, statement replication, log store, snapshot, cluster mode.
- [consistency.md](concepts/consistency.md): STRONG (linearizable, ReadIndex barrier) vs EVENTUAL.
- [security.md](concepts/security.md): token auth + TLS, flags, limits.

### daily-log/
- [day-02-memtable.md](daily-log/day-02-memtable.md)
- [day-03-wal.md](daily-log/day-03-wal.md)
- [day-04-sstable-writer.md](daily-log/day-04-sstable-writer.md)
- [day-05-sstable-reader-bloom.md](daily-log/day-05-sstable-reader-bloom.md)
- [day-06-lsm-engine.md](daily-log/day-06-lsm-engine.md)
- [day-07-merge-scan.md](daily-log/day-07-merge-scan.md)
- [day-08-compaction.md](daily-log/day-08-compaction.md)
- [day-09-mvcc.md](daily-log/day-09-mvcc.md)
- [day-10-transactions.md](daily-log/day-10-transactions.md)
- [day-11-snapshots-gc.md](daily-log/day-11-snapshots-gc.md)
- [day-12-performance.md](daily-log/day-12-performance.md)
- [day-13-config-metrics.md](daily-log/day-13-config-metrics.md)
- [day-14-week2-review.md](daily-log/day-14-week2-review.md)
- [day-15-key-encoding-catalog.md](daily-log/day-15-key-encoding-catalog.md)
- [day-16-model-store.md](daily-log/day-16-model-store.md)
- [day-17-vectors.md](daily-log/day-17-vectors.md)
- [day-18-hnsw.md](daily-log/day-18-hnsw.md)
- [day-19-ann-integration.md](daily-log/day-19-ann-integration.md)
- [day-20-hybrid-query.md](daily-log/day-20-hybrid-query.md)
- [day-21-command-layer.md](daily-log/day-21-command-layer.md)
- [day-22-executor.md](daily-log/day-22-executor.md)
- [day-23-server-cli.md](daily-log/day-23-server-cli.md)
- [day-24-25-raft.md](daily-log/day-24-25-raft.md)
- [day-26-consistency.md](daily-log/day-26-consistency.md)
- [day-27-chaos.md](daily-log/day-27-chaos.md)
- [day-28-bench-demo.md](daily-log/day-28-bench-demo.md)
- [day-29-30-wrap.md](daily-log/day-29-30-wrap.md)
- [day-31-p0.md](daily-log/day-31-p0.md)
- [day-32-security.md](daily-log/day-32-security.md)
- [day-33-hardening.md](daily-log/day-33-hardening.md)
- [day-34-peer-port-membership.md](daily-log/day-34-peer-port-membership.md)
- [day-35-group-commit.md](daily-log/day-35-group-commit.md)
- [day-36-async-hnsw.md](daily-log/day-36-async-hnsw.md)
- [day-37-prepared-statements.md](daily-log/day-37-prepared-statements.md)
- [day-38-admission-control.md](daily-log/day-38-admission-control.md)
- [day-43-streaming-cursors.md](daily-log/day-43-streaming-cursors.md)
- [production-gaps.md](production-gaps.md): production se pehle ki list aur har item ka status.
- [benchmark.md](benchmark.md): Day 28 benchmark numbers aur unki vyakhya.

### decisions/
- [0001-crate-name-wisedb-storage.md](decisions/0001-crate-name-wisedb-storage.md)
- [0002-wal-design-choices.md](decisions/0002-wal-design-choices.md)
- [0003-sstable-format-v2.md](decisions/0003-sstable-format-v2.md)
- [0004-lsm-engine-design.md](decisions/0004-lsm-engine-design.md)
- [0005-lazy-scan-design.md](decisions/0005-lazy-scan-design.md)
- [0006-compaction-design.md](decisions/0006-compaction-design.md)
- [0007-mvcc-wrapper-design.md](decisions/0007-mvcc-wrapper-design.md)
- [0008-transaction-design.md](decisions/0008-transaction-design.md)
- [0009-mvcc-gc-design.md](decisions/0009-mvcc-gc-design.md)
- [0010-performance-choices.md](decisions/0010-performance-choices.md)
- [0011-config-and-metrics.md](decisions/0011-config-and-metrics.md)
- [0012-api-freeze.md](decisions/0012-api-freeze.md): stable vs internal API, freeze ke niyam.
- [0013-key-encoding-and-catalog.md](decisions/0013-key-encoding-and-catalog.md): serde_json schema, non-keyable types, id counter.
- [0014-model-store.md](decisions/0014-model-store.md): stateless store, `Txn::scan`, index layout.
- [0015-vector-brute-force.md](decisions/0015-vector-brute-force.md): vector key space, distance convention, brute-force pehle.
- [0016-hnsw-in-memory.md](decisions/0016-hnsw-in-memory.md): in-memory graph, storage-agnostic algorithm, soft delete.
- [0017-ann-integration.md](decisions/0017-ann-integration.md): ModelTxn wrapper, commit ke baad apply, snapshot verify, checkpoint ka split.
- [0018-hybrid-query.md](decisions/0018-hybrid-query.md): filter types, Auto threshold, ef doubling.
- [0019-command-layer.md](decisions/0019-command-layer.md): language = data, ambiguity = error, template validate.
- [0020-executor.md](decisions/0020-executor.md): stateless executor, auto-commit, Applier, planner.
- [0021-server-cli.md](decisions/0021-server-cli.md): text server par parse, sessions, spawn_blocking, vendored protoc.
- [0022-raft.md](decisions/0022-raft.md): statement replication, atomic Command, applied marker, alag log Db.
- [0023-consistency.md](decisions/0023-consistency.md): STRONG default, ReadIndex, EVENTUAL local.
- [0024-p0-hardening.md](decisions/0024-p0-hardening.md): fail-stop apply, depth/size limits, session expiry.
- [0025-auth-tls.md](decisions/0025-auth-tls.md): shared token, optional TLS, safe default.
- [0026-session-ids-limits.md](decisions/0026-session-ids-limits.md): server session ids, request limits, shutdown.
- [0027-peer-port-membership.md](decisions/0027-peer-port-membership.md): peer port, mTLS, dynamic membership.
- [0028-group-commit.md](decisions/0028-group-commit.md): group commit, Raft apply batching.
- [0029-streaming-cursors.md](decisions/0029-streaming-cursors.md): lazy pipeline, streaming, cursors.
- [0030-async-ann-indexing.md](decisions/0030-async-ann-indexing.md): index log, background indexer, delta search.
- [0031-prepared-statements.md](decisions/0031-prepared-statements.md): prepare + bind, binary params.
- [0032-admission-control-v2.md](decisions/0032-admission-control-v2.md): bounded queue, BUSY, lanes, Little's law.
- [0033-commit-pipeline.md](decisions/0033-commit-pipeline.md): sharded conflict check, pipelined commits.
- [0034-memory-budget.md](decisions/0034-memory-budget.md): memory budget, work_mem, max txn size.
- [0035-compaction-thread.md](decisions/0035-compaction-thread.md): alag compaction thread, checkpoint, L0 stall, manifest v2.
- [0036-block-cache.md](decisions/0036-block-cache.md): clock-sweep block cache.
- [0037-durability.md](decisions/0037-durability.md): Strict / Async / periodic durability levels.
- [0038-merge-operators.md](decisions/0038-merge-operators.md): merge operators aur conflict mode.
- [0039-range-index.md](decisions/0039-range-index.md): range + composite + unique index, ORDER BY via index.
- [0040-row-locks.md](decisions/0040-row-locks.md): row locks (lock-for-update), deadlock aur lock wait.
- [0041-leveled-compaction.md](decisions/0041-leveled-compaction.md): L0..L6 leveled compaction.
- [0043-column-families.md](decisions/0043-column-families.md): column families aur per-table compaction strategy.
- [0042-ddl-writer-conflict.md](decisions/0042-ddl-writer-conflict.md): DDL aur concurrent writers conflict karte hain.
- [0044-json-paths.md](decisions/0044-json-paths.md): nested JSON paths, contains, partial update.
- [0045-inverted-index.md](decisions/0045-inverted-index.md): JSON paths aur array elements par inverted index.
- [0046-ttl-tombstone-compaction.md](decisions/0046-ttl-tombstone-compaction.md): TTL aur tombstone-heavy compaction.
- [0047-stats-cost-planner-explain.md](decisions/0047-stats-cost-planner-explain.md): table stats, cost-based planner aur EXPLAIN.
- [0052-hnsw-persistence-cleanup.md](decisions/0052-hnsw-persistence-cleanup.md): HNSW checkpoint file, replay, trim, cleanup.
- [0053-vector-quantization.md](decisions/0053-vector-quantization.md): sq8 / pq / binary codes, storage se rerank, retrain, default.
- [0048-aggregation-pipeline.md](decisions/0048-aggregation-pipeline.md): group / having / aggregates / top-n.
- [0058-full-scan-speed.md](decisions/0058-full-scan-speed.md): full scan mein projection, kam allocation, readahead.

## Likhne ke niyam
- Har naye kaam ke saath uska doc update karo (setup, daily-log, ya decision).
- Commands **PowerShell-friendly** likho.
- Concept doc mein "kya" ke saath "kyun" zaroor ho.
