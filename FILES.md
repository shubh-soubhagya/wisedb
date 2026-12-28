# WiseDB: repo ki files aur unka kaam

Ye file batati hai ki repo mein har file kya karti hai aur **kyun** hai.
Nayi file add karo to yahan bhi ek line jod dena.

## Folder structure

```
wisedb/
├── .gitattributes
├── .gitignore
├── .github/
│   └── workflows/
│       └── ci.yml
├── README.md
├── Cargo.toml
├── Cargo.lock
├── FILES.md
├── rust-toolchain.toml
├── rustfmt.toml
├── docs/
│   ├── README.md
│   ├── WiseDB_1_Month_Build_Plan.pdf
│   ├── setup/
│   ├── concepts/
│   ├── daily-log/
│   └── decisions/
└── crates/
    └── wisedb-storage/
        ├── Cargo.toml
        └── src/
            ├── lib.rs
            ├── error.rs
            ├── batch.rs
            ├── engine.rs
            ├── memtable.rs
            ├── wal.rs
            ├── sstable.rs
            ├── sstable_reader.rs
            ├── filter.rs
            ├── merge.rs
            ├── mvcc.rs
            ├── config.rs
            ├── metrics.rs
            ├── cache.rs
            ├── bloom.rs
            ├── codec.rs
            ├── manifest.rs
            ├── fsutil.rs
            ├── db_tests.rs
            └── db.rs
```

## Root level

| File | Kaam | Kyun hai |
|---|---|---|
| [.gitignore](.gitignore) | Git ko batati hai ki kin files ko track nahi karna: `/target`, `/data/`, `*.log`, `*.wal`, `*.sst`, `.vscode/`, `.idea/`. | `target/` bahut bada build output hai. `/data/`, `*.log`, `*.wal`, `*.sst` runtime ka data hai, code nahi. Editor folders personal hote hain. |
| [.gitattributes](.gitattributes) | `* text=auto eol=lf` aur `*.pdf binary`. | Windows (CRLF) aur Linux (LF) par line endings ek jaise rahein, warna `cargo fmt --check` CI par fail ho sakta hai. PDF ko text samajh kar badla na jaaye. |
| [.github/workflows/ci.yml](.github/workflows/ci.yml) | GitHub Actions: Windows aur Ubuntu par `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`. | Har push par automatic check, aur dono OS par, kyunki file-handling ke bugs aksar ek hi OS par dikhte hain. |
| [README.md](README.md) | Project ka front page: WiseDB kya hai, status, build/test commands. | Repo kholne wale ko sabse pehle yahi dikhta hai. |
| [wisedb.example.toml](wisedb.example.toml) | Saari config keys, defaults ke saath, comments mein wajah. | Config likhne ka namuna. |
| [Cargo.toml](Cargo.toml) | **Workspace ka root manifest.** `members = ["crates/*"]`, common `version`/`edition`/`license`, aur `[workspace.dependencies]` (saare dependency versions ek jagah). | Ek workspace mein kai crates ek saath build/test hote hain. Versions ek jagah rehne se do crates alag version nahi kheench sakte. |
| [Cargo.lock](Cargo.lock) | Cargo khud banata hai. Har dependency ka **exact** version aur checksum. | Har machine aur CI par bilkul wahi versions. Hand se edit mat karo. WiseDB ek server banega, isliye commit karna recommended hai. |
| [rust-toolchain.toml](rust-toolchain.toml) | `stable` toolchain, saath mein `rustfmt` aur `clippy`. | Jo bhi repo kholta hai, rustup usi toolchain aur components ko laga deta hai. |
| [rustfmt.toml](rustfmt.toml) | `edition = "2021"`. | `rustfmt` ko batata hai ki kis edition ke hisaab se format kare. |
| [FILES.md](FILES.md) | Ye file. Repo ka naksha. | Naye contributor (ya kuch din baad khud aap) ko jaldi samajh aaye ki kya kahan hai. |

## docs/

Docs intent ke hisaab se folders mein baante gaye hain. Index: [docs/README.md](docs/README.md).

| File | Kaam | Kyun hai |
|---|---|---|
| [docs/README.md](docs/README.md) | Docs ka index: "mujhe ye chahiye to kahan dekhun". | Sab docs ka ek entry point. |
| [docs/WiseDB_1_Month_Build_Plan.pdf](docs/WiseDB_1_Month_Build_Plan.pdf) | 1 mahine ka build plan: din-ba-din kya banana hai. | Roadmap ek jagah rahe, taaki pata rahe ki aaj ka kaam bade plan mein kahan fit hota hai. |
| [docs/setup/01-windows-rust-environment.md](docs/setup/01-windows-rust-environment.md) | Windows par rustup, MSVC Build Tools, clippy, rustfmt, rust-analyzer ka step-wise setup. | Naye machine par wahi environment dobara bana sako. |
| [docs/setup/02-cargo-workspace.md](docs/setup/02-cargo-workspace.md) | Cargo workspace aur pehla crate kaise bana. | Workspace ke structure ke peeche ki wajah samajhne ke liye. |
| [docs/concepts/skiplist-and-tombstone.md](docs/concepts/skiplist-and-tombstone.md) | Skiplist, MemTable, tombstone ki simple vyakhya. | Design ke "kyun" ko yaad rakhne ke liye. |
| [docs/concepts/atomics-and-ordering.md](docs/concepts/atomics-and-ordering.md) | Interior mutability, `AtomicUsize`, `Ordering::Relaxed`. | Concurrency ke concepts Rust seekhte waqt aksar uljhate hain. |
| [docs/concepts/bytes-and-lifetimes.md](docs/concepts/bytes-and-lifetimes.md) | `Bytes` ka cheap clone, `impl Iterator + 'a`, `RangeBounds` ki gotcha. | Lifetimes aur iterators ka asli udaharan. |
| [docs/concepts/wal-and-fsync.md](docs/concepts/wal-and-fsync.md) | WAL, `flush` vs `sync_all`, `SyncMode`, crc32, torn write, batch atomicity, Mutex vs lock-free. | Durability ke concepts ek jagah, simple bhasha mein. |
| [docs/concepts/sstable-layout.md](docs/concepts/sstable-layout.md) | SSTable file layout (v2): data blocks, index, bloom, footer, checksums, magic. | Disk format ek jagah likha rahe. |
| [docs/concepts/lsm-read-write-path.md](docs/concepts/lsm-read-write-path.md) | LSM ka write/read path, snapshot, flush ka kram, manifest, recovery, backpressure. | Engine kaise jur kar kaam karta hai, ek jagah. |
| [docs/concepts/config-and-observability.md](docs/concepts/config-and-observability.md) | Config, logs, counters ka concept. | Chalate waqt kya dekhein. |
| [docs/concepts/performance.md](docs/concepts/performance.md) | Group commit, block cache ka concept aur numbers. | Speed kahan se aayi. |
| [docs/concepts/mvcc-gc.md](docs/concepts/mvcc-gc.md) | MVCC GC ka concept. | Purane versions kab hat sakte hain. |
| [docs/concepts/transactions.md](docs/concepts/transactions.md) | Snapshot isolation ka concept. | Conflict kab aur kyun. |
| [docs/concepts/mvcc-keys.md](docs/concepts/mvcc-keys.md) | MVCC key encoding ka concept. | Order kyun bachana zaroori hai. |
| [docs/concepts/compaction.md](docs/concepts/compaction.md) | Compaction ka concept. | Disk usage bounded kyun rehta hai. |
| [docs/concepts/merge-iterator.md](docs/concepts/merge-iterator.md) | Merge iterator ka concept. | Scan ka dil samajhne ke liye. |
| [docs/concepts/bloom-filter.md](docs/concepts/bloom-filter.md) | Bloom filter kya hai, false positive, double hashing, stable hash. | "Nahi hai" ka jawab disk padhe bina. |
| [docs/daily-log/day-04-sstable-writer.md](docs/daily-log/day-04-sstable-writer.md) | Day 4 ka kaam: writer, tests, plan se alag baatein, Day 5 ke notes. | Roz ka record. |
| [crates/wisedb-model/](crates/wisedb-model/) | Day 15: data models crate (Cargo.toml, src/{lib,datum,encoding,keys,schema,catalog,store,vector,hnsw,ivf,vamana,engine,ann,ann_search,ann_file,indexer,hybrid,quant,checkpoint,error}.rs, `hnsw/`, `ivf/`, `vamana/{build,disk,make,live,space}.rs` (Day 65: DiskANN), `quant/`, `indexer/{upkeep,retune,install}.rs`). | Code. |
| [crates/wisedb-model/tests/](crates/wisedb-model/tests/) | `encoding_props.rs` (order checkpoint), `catalog.rs`, `store.rs`, `vector.rs`, `hnsw.rs`, `ann.rs`, `ann_async.rs`, `ann_persist.rs`, `ann_quant.rs`, `hnsw_quant.rs`, `hybrid.rs`, `ann_filter.rs` (Day 63), `ann_ivf.rs` (Day 64), `ann_disk.rs` (Day 65), `checkpoint.rs` (Day 68). | Tests. |
| [docs/concepts/key-encoding.md](docs/concepts/key-encoding.md) | Key encoding concept. | Docs. |
| [docs/daily-log/day-15-key-encoding-catalog.md](docs/daily-log/day-15-key-encoding-catalog.md) | Day 15 record. | Roz ka record. |
| [docs/decisions/0013-key-encoding-and-catalog.md](docs/decisions/0013-key-encoding-and-catalog.md) | Day 15 faisle. | Docs. |
| [docs/concepts/model-store.md](docs/concepts/model-store.md) | ModelStore concept. | Docs. |
| [docs/daily-log/day-16-model-store.md](docs/daily-log/day-16-model-store.md) | Day 16 record. | Roz ka record. |
| [docs/decisions/0014-model-store.md](docs/decisions/0014-model-store.md) | Day 16 faisle. | Docs. |
| [docs/concepts/vector-search.md](docs/concepts/vector-search.md) | Vector search concept. | Docs. |
| [docs/daily-log/day-17-vectors.md](docs/daily-log/day-17-vectors.md) | Day 17 record. | Roz ka record. |
| [docs/decisions/0015-vector-brute-force.md](docs/decisions/0015-vector-brute-force.md) | Day 17 faisle. | Docs. |
| [docs/concepts/hnsw.md](docs/concepts/hnsw.md) | HNSW concept. | Docs. |
| [docs/daily-log/day-18-hnsw.md](docs/daily-log/day-18-hnsw.md) | Day 18 record. | Roz ka record. |
| [docs/decisions/0016-hnsw-in-memory.md](docs/decisions/0016-hnsw-in-memory.md) | Day 18 faisle. | Docs. |
| [docs/concepts/ann-integration.md](docs/concepts/ann-integration.md) | ANN integration concept. | Docs. |
| [docs/daily-log/day-19-ann-integration.md](docs/daily-log/day-19-ann-integration.md) | Day 19 record. | Roz ka record. |
| [docs/decisions/0017-ann-integration.md](docs/decisions/0017-ann-integration.md) | Day 19 faisle. | Docs. |
| [docs/test-log.md](docs/test-log.md) | Har din ka verification: test counts, mutation checks, release naap, CI. | Docs. |
| [crates/wisedb-lang/](crates/wisedb-lang/) | Day 21: command layer (src/{lib,op,lexer,pattern,language,parser,error}.rs, tests/lang.rs). | Code. |
| [lang/wisedb.lang.toml](lang/wisedb.lang.toml) | **Tumhari language ka khaali template** (`{{...}}` bharo). | Config. |
| [lang/test.lang.toml](lang/test.lang.toml) | Tests ki dummy-word language. | Tests. |
| [docs/concepts/command-layer.md](docs/concepts/command-layer.md) | Command layer concept. | Docs. |
| [docs/daily-log/day-21-command-layer.md](docs/daily-log/day-21-command-layer.md) | Day 21 record. | Roz ka record. |
| [docs/decisions/0019-command-layer.md](docs/decisions/0019-command-layer.md) | Day 21 faisle. | Docs. |
| [crates/wisedb-exec/](crates/wisedb-exec/) | Day 22: executor (src/{lib,executor,session,applier,eval,error}.rs, tests/exec.rs). | Code. |
| [docs/concepts/executor.md](docs/concepts/executor.md) | Executor concept. | Docs. |
| [docs/daily-log/day-22-executor.md](docs/daily-log/day-22-executor.md) | Day 22 record. | Roz ka record. |
| [docs/decisions/0020-executor.md](docs/decisions/0020-executor.md) | Day 22 faisle. | Docs. |
| [proto/wisedb.proto](proto/wisedb.proto) | Day 23: gRPC contract. | Config. |
| [crates/wisedb-server/](crates/wisedb-server/) | Day 23: gRPC server (src/{lib,service,convert,main}.rs, build.rs, tests/grpc.rs). | Code. |
| [crates/wisedb-cli/](crates/wisedb-cli/) | Day 23: rustyline REPL (src/main.rs). | Code. |
| [docs/concepts/server-cli.md](docs/concepts/server-cli.md) | Server/CLI concept. | Docs. |
| [docs/daily-log/day-23-server-cli.md](docs/daily-log/day-23-server-cli.md) | Day 23 record. | Roz ka record. |
| [docs/decisions/0021-server-cli.md](docs/decisions/0021-server-cli.md) | Day 23 faisle. | Docs. |
| [crates/wisedb-raft/](crates/wisedb-raft/) | Day 24-25: openraft (src/{lib,types,store,sm,network,node}.rs, tests/cluster.rs). | Code. |
| [crates/wisedb-raft/src/snapshot.rs](crates/wisedb-raft/src/snapshot.rs) | Day 68: snapshot files + tukdon mein: bhejna, lena, jaanch, safai, log purge ki rok. Tests: `tests/snapshot.rs`. | RAM database ke size par nirbhar nahi. |
| [scripts/snapshot/join.py](scripts/snapshot/join.py) | Day 68: naya node judne ka waqt aur dono taraf ki RAM (asli processes). | `docs/benchmark.md` ke numbers. |
| [crates/wisedb-server/src/cluster.rs](crates/wisedb-server/src/cluster.rs) | Cluster mode backend, `transport.rs` (gRPC Raft transport). | Code. |
| [docs/concepts/raft.md](docs/concepts/raft.md) | Raft concept. | Docs. |
| [docs/daily-log/day-24-25-raft.md](docs/daily-log/day-24-25-raft.md) | Day 24-25 record. | Roz ka record. |
| [docs/decisions/0022-raft.md](docs/decisions/0022-raft.md) | Day 24-25 faisle. | Docs. |
| [docs/concepts/consistency.md](docs/concepts/consistency.md) | Day 26: STRONG/EVENTUAL. | Docs. |
| [docs/daily-log/day-26-consistency.md](docs/daily-log/day-26-consistency.md) | Day 26 record. | Roz ka record. |
| [docs/decisions/0023-consistency.md](docs/decisions/0023-consistency.md) | Day 26 faisle. | Docs. |
| [docs/daily-log/day-27-chaos.md](docs/daily-log/day-27-chaos.md) | Day 27 record (chaos test). | Roz ka record. |
| [crates/wisedb-bench/](crates/wisedb-bench/) | Day 28: `bench` + `demo` binaries, smoke test. | Code. |
| [docs/benchmark.md](docs/benchmark.md) | Benchmark numbers. | Docs. |
| [docs/daily-log/day-28-bench-demo.md](docs/daily-log/day-28-bench-demo.md) | Day 28 record. | Roz ka record. |
| [docs/daily-log/day-29-30-wrap.md](docs/daily-log/day-29-30-wrap.md) | Day 29-30: wrap-up, baaki kaam. | Roz ka record. |
| [docs/production-gaps.md](docs/production-gaps.md) | Production gaps list + status. | Docs. |
| [docs/daily-log/day-31-p0.md](docs/daily-log/day-31-p0.md) | P0 hardening record. | Roz ka record. |
| [docs/decisions/0024-p0-hardening.md](docs/decisions/0024-p0-hardening.md) | P0 faisle. | Docs. |
| [docs/concepts/security.md](docs/concepts/security.md) | Token auth + TLS. | Docs. |
| [docs/daily-log/day-32-security.md](docs/daily-log/day-32-security.md) | Day 32 record. | Roz ka record. |
| [docs/decisions/0025-auth-tls.md](docs/decisions/0025-auth-tls.md) | Auth/TLS faisle. | Docs. |
| [crates/wisedb-server/src/auth.rs](crates/wisedb-server/src/auth.rs) | Token interceptor + client header. | Code. |
| [crates/wisedb-server/src/tls.rs](crates/wisedb-server/src/tls.rs) | TLS config (server/client). | Code. |
| [crates/wisedb-server/src/sessions.rs](crates/wisedb-server/src/sessions.rs) | Session table + expiry reaper. | Code. |
| [crates/wisedb-server/src/gate.rs](crates/wisedb-server/src/gate.rs) | Drain flag, in-flight ginti, concurrency semaphore, `ServiceConfig`. | Code. |
| [crates/wisedb-server/src/server.rs](crates/wisedb-server/src/server.rs) | `serve()`: graceful shutdown + fail-stop exit. | Code. |
| [crates/wisedb-server/tests/hardening.rs](crates/wisedb-server/tests/hardening.rs) | Session ids, limits, error codes, shutdown, fail-stop tests. | Test. |
| [docs/daily-log/day-33-hardening.md](docs/daily-log/day-33-hardening.md) | Day 33 record. | Roz ka record. |
| [docs/decisions/0026-session-ids-limits.md](docs/decisions/0026-session-ids-limits.md) | Session id/limits faisle. | Docs. |
| [docs/daily-log/day-34-peer-port-membership.md](docs/daily-log/day-34-peer-port-membership.md) | Day 34 record. | Roz ka record. |
| [docs/daily-log/day-35-group-commit.md](docs/daily-log/day-35-group-commit.md) | Day 35 record. | Roz ka record. |
| [docs/decisions/0027-peer-port-membership.md](docs/decisions/0027-peer-port-membership.md) | Peer port/mTLS/membership faisle. | Docs. |
| [docs/decisions/0028-group-commit.md](docs/decisions/0028-group-commit.md) | Group commit + apply batching faisle. | Docs. |
| [docs/daily-log/day-36-async-hnsw.md](docs/daily-log/day-36-async-hnsw.md) | Day 36 record. | Roz ka record. |
| [docs/decisions/0030-async-ann-indexing.md](docs/decisions/0030-async-ann-indexing.md) | Async ANN indexing faisle. | Docs. |
| [docs/daily-log/day-37-prepared-statements.md](docs/daily-log/day-37-prepared-statements.md) | Day 37 record. | Roz ka record. |
| [docs/decisions/0031-prepared-statements.md](docs/decisions/0031-prepared-statements.md) | Prepared statement faisle. | Docs. |
| [docs/daily-log/day-38-admission-control.md](docs/daily-log/day-38-admission-control.md) | Day 38 record. | Roz ka record. |
| [docs/decisions/0032-admission-control-v2.md](docs/decisions/0032-admission-control-v2.md) | Admission faisle. | Docs. |
| [crates/wisedb-txn/src/pipeline.rs](crates/wisedb-txn/src/pipeline.rs) | Conflict shards aur ring-buffer prefix tracker (Day 39). | Code. |
| [crates/wisedb-txn/src/metrics.rs](crates/wisedb-txn/src/metrics.rs) | `CommitMetrics`. | Code. |
| [crates/wisedb-txn/tests/pipeline.rs](crates/wisedb-txn/tests/pipeline.rs) | Model, ordering, fsync, window, poison tests. | Test. |
| [crates/wisedb-exec/tests/pipeline.rs](crates/wisedb-exec/tests/pipeline.rs) | `execute_script` tests. | Test. |
| [crates/wisedb-server/tests/pipeline.rs](crates/wisedb-server/tests/pipeline.rs) | gRPC pipelining test. | Test. |
| [crates/wisedb-server/examples/bench_pipeline.rs](crates/wisedb-server/examples/bench_pipeline.rs) | Commit pipeline benchmark. | Bench. |
| [crates/wisedb-storage/src/memory.rs](crates/wisedb-storage/src/memory.rs) | `MemoryAccountant`, `Reservation`, `WorkMem`. | Memory ka bahi-khata. |
| [crates/wisedb-server/src/memory.rs](crates/wisedb-server/src/memory.rs) | Size flags, default budget, budget se storage settings. | Code. |
| [crates/wisedb-exec/tests/memory.rs](crates/wisedb-exec/tests/memory.rs) | Day 44 tests. | Test. |
| [crates/wisedb-server/tests/memory.rs](crates/wisedb-server/tests/memory.rs) | Day 44 server tests. | Test. |
| [crates/wisedb-bench/src/bin/bench_memory.rs](crates/wisedb-bench/src/bin/bench_memory.rs) | Memory accounting overhead benchmark. | Bench. |
| [crates/wisedb-storage/src/clock_cache.rs](crates/wisedb-storage/src/clock_cache.rs) | Lock-free clock-sweep block cache (default). | Code. |
| [crates/wisedb-storage/src/lru_cache.rs](crates/wisedb-storage/src/lru_cache.rs) | Purana sharded LRU, sirf `cache-lru` feature par. | Code. |
| [crates/wisedb-bench/src/bin/bench_cache.rs](crates/wisedb-bench/src/bin/bench_cache.rs) | Multi-threaded cache read benchmark. | Bench. |
| [crates/wisedb-storage/src/compaction.rs](crates/wisedb-storage/src/compaction.rs) | `CompactionPicker` trait aur L0 picker. | Code. |
| [crates/wisedb-storage/src/rate_limiter.rs](crates/wisedb-storage/src/rate_limiter.rs) | Compaction I/O token bucket. | Code. |
| [crates/wisedb-server/src/storage_flags.rs](crates/wisedb-server/src/storage_flags.rs) | Storage CLI flags -> `DbOptions`. | Code. |
| [crates/wisedb-bench/src/bin/bench_compaction.rs](crates/wisedb-bench/src/bin/bench_compaction.rs) | Write latency aur stall benchmark. | Bench. |
| [docs/daily-log/day-39-commit-pipeline.md](docs/daily-log/day-39-commit-pipeline.md) | Day 39 record. | Roz ka record. |
| [docs/decisions/0033-commit-pipeline.md](docs/decisions/0033-commit-pipeline.md) | Commit pipeline faisle. | Docs. |
| [docs/daily-log/day-44-memory-budget.md](docs/daily-log/day-44-memory-budget.md) | Day 44 record. | Roz ka record. |
| [docs/decisions/0034-memory-budget.md](docs/decisions/0034-memory-budget.md) | Memory budget faisle. | Docs. |
| [docs/daily-log/day-45-block-cache.md](docs/daily-log/day-45-block-cache.md) | Day 45 record. | Roz ka record. |
| [docs/decisions/0036-block-cache.md](docs/decisions/0036-block-cache.md) | Block cache faisle. | Docs. |
| [docs/daily-log/day-46-checkpoint-compaction.md](docs/daily-log/day-46-checkpoint-compaction.md) | Day 46 record. | Roz ka record. |
| [docs/decisions/0035-compaction-thread.md](docs/decisions/0035-compaction-thread.md) | Compaction thread faisle. | Docs. |
| [crates/wisedb-model/src/range.rs](crates/wisedb-model/src/range.rs) | `KeyRange`, pk/index range scans, index entry encoding. | Code. |
| [crates/wisedb-exec/src/plan.rs](crates/wisedb-exec/src/plan.rs) | Planner (access path, ORDER BY) aur top-k sort. | Code. |
| [crates/wisedb-model/tests/range.rs](crates/wisedb-model/tests/range.rs) | Day 52 model tests. | Test. |
| [crates/wisedb-exec/tests/range.rs](crates/wisedb-exec/tests/range.rs) | Day 52 exec tests. | Test. |
| [crates/wisedb-bench/src/bin/bench_range.rs](crates/wisedb-bench/src/bin/bench_range.rs) | Range / ORDER BY benchmark. | Bench. |
| [docs/daily-log/day-52-range-index.md](docs/daily-log/day-52-range-index.md) | Day 52 record. | Roz ka record. |
| [docs/decisions/0039-range-index.md](docs/decisions/0039-range-index.md) | Range + composite index faisle. | Docs. |
| [crates/wisedb-storage/tests/durability.rs](crates/wisedb-storage/tests/durability.rs) | Async/Strict fsync, background syncer, drain. | Test. |
| [crates/wisedb-txn/tests/durability.rs](crates/wisedb-txn/tests/durability.rs) | Level ka faisla, visibility, crash test. | Test. |
| [crates/wisedb-exec/tests/durability.rs](crates/wisedb-exec/tests/durability.rs) | Session + table levels. | Test. |
| [crates/wisedb-server/tests/durability.rs](crates/wisedb-server/tests/durability.rs) | `ExecuteRequest.durability`. | Test. |
| [crates/wisedb-bench/src/bin/bench_durability.rs](crates/wisedb-bench/src/bin/bench_durability.rs) | Strict vs Async writes/s. | Bench. |
| [crates/wisedb-model/src/merge.rs](crates/wisedb-model/src/merge.rs) | `MergeKind`, type checks, `RowMerge` operator. | Code. |
| [crates/wisedb-storage/tests/merge.rs](crates/wisedb-storage/tests/merge.rs) | Merge versions, fold, compaction, old format. | Test. |
| [crates/wisedb-txn/tests/merge.rs](crates/wisedb-txn/tests/merge.rs) | Conflict rules, append order, replay, hot keys. | Test. |
| [crates/wisedb-exec/tests/merge.rs](crates/wisedb-exec/tests/merge.rs) | End-to-end merge aur conflict mode. | Test. |
| [crates/wisedb-bench/src/bin/bench_merge.rs](crates/wisedb-bench/src/bin/bench_merge.rs) | Hot counter benchmark. | Bench. |
| [docs/daily-log/day-40-durability.md](docs/daily-log/day-40-durability.md) | Day 40 record. | Roz ka record. |
| [docs/decisions/0037-durability.md](docs/decisions/0037-durability.md) | Durability levels faisle. | Docs. |
| [docs/daily-log/day-41-merge-operators.md](docs/daily-log/day-41-merge-operators.md) | Day 41 record. | Roz ka record. |
| [docs/decisions/0038-merge-operators.md](docs/decisions/0038-merge-operators.md) | Merge operators faisle. | Docs. |
| [crates/wisedb-model/tests/ddl_conflict.rs](crates/wisedb-model/tests/ddl_conflict.rs) | DDL vs concurrent writer interleavings. | Test. |
| [crates/wisedb-txn/tests/guard.rs](crates/wisedb-txn/tests/guard.rs) | Commit guard semantics. | Test. |
| [crates/wisedb-bench/src/bin/bench_guard.rs](crates/wisedb-bench/src/bin/bench_guard.rs) | Schema guard ka commit cost. | Bench. |
| [docs/decisions/0042-ddl-writer-conflict.md](docs/decisions/0042-ddl-writer-conflict.md) | DDL/writer conflict faisle. | Docs. |
| [crates/wisedb-txn/src/locks.rs](crates/wisedb-txn/src/locks.rs) | Lock table, wait-for graph, timeout. | Code. |
| [crates/wisedb-model/src/rowlock.rs](crates/wisedb-model/src/rowlock.rs) | Row/document lock API. | Code. |
| [crates/wisedb-txn/tests/locks.rs](crates/wisedb-txn/tests/locks.rs) | Lock, deadlock, timeout. | Test. |
| [crates/wisedb-exec/tests/locks.rs](crates/wisedb-exec/tests/locks.rs) | End-to-end row locks. | Test. |
| [crates/wisedb-server/tests/locks.rs](crates/wisedb-server/tests/locks.rs) | Lock holder starve na ho. | Test. |
| [crates/wisedb-bench/src/bin/bench_locks.rs](crates/wisedb-bench/src/bin/bench_locks.rs) | Hot row benchmark. | Bench. |
| [docs/daily-log/day-42-row-locks.md](docs/daily-log/day-42-row-locks.md) | Day 42 record. | Roz ka record. |
| [docs/decisions/0040-row-locks.md](docs/decisions/0040-row-locks.md) | Row lock faisle. | Docs. |
| [crates/wisedb-storage/src/leveled_tests.rs](crates/wisedb-storage/src/leveled_tests.rs) | Leveled compaction, tombstone/merge safety, model tests. | Test. |
| [docs/daily-log/day-47-48-leveled-compaction.md](docs/daily-log/day-47-48-leveled-compaction.md) | Day 47-48 record. | Roz ka record. |
| [docs/decisions/0041-leveled-compaction.md](docs/decisions/0041-leveled-compaction.md) | Leveled compaction faisle. | Docs. |
| [crates/wisedb-model/src/json_path.rs](crates/wisedb-model/src/json_path.rs) | `JsonPath`: resolve, write slot, depth check. | Code. |
| [crates/wisedb-lang/tests/paths.rs](crates/wisedb-lang/tests/paths.rs) | Path syntax aur `Op` encoding tests. | Test. |
| [crates/wisedb-exec/tests/paths.rs](crates/wisedb-exec/tests/paths.rs) | Nested filter, update, lock, model tests. | Test. |
| [crates/wisedb-bench/src/bin/bench_json.rs](crates/wisedb-bench/src/bin/bench_json.rs) | Nested filter / partial update benchmark. | Bench. |
| [docs/daily-log/day-54-json-paths.md](docs/daily-log/day-54-json-paths.md) | Day 54 record. | Roz ka record. |
| [docs/decisions/0044-json-paths.md](docs/decisions/0044-json-paths.md) | JSON path faisle. | Docs. |
| [crates/wisedb-model/src/inverted.rs](crates/wisedb-model/src/inverted.rs) | Inverted index keys, maintenance entries, sorted pk streams (Day 55). | Code. |
| [crates/wisedb-exec/tests/inverted.rs](crates/wisedb-exec/tests/inverted.rs) | Inverted index tests aur full scan ke against model test. | Test. |
| [crates/wisedb-bench/src/bin/bench_inverted.rs](crates/wisedb-bench/src/bin/bench_inverted.rs) | JSON filter latency, index ke saath aur bina. | Bench. |
| [docs/daily-log/day-55-inverted-index.md](docs/daily-log/day-55-inverted-index.md) | Day 55 record. | Roz ka record. |
| [docs/decisions/0045-inverted-index.md](docs/decisions/0045-inverted-index.md) | Inverted index faisle. | Docs. |
| [crates/wisedb-model/tests/locked_index.rs](crates/wisedb-model/tests/locked_index.rs) | Row lock ke saath secondary index ka sahi jawab. | Test. |
| [docs/decisions/0047-stats-cost-planner-explain.md](docs/decisions/0047-stats-cost-planner-explain.md) | Stats / planner / EXPLAIN faisle. | Docs. |
| [crates/wisedb-model/src/stats.rs](crates/wisedb-model/src/stats.rs) | Table stats, catalog cache, auto-analyze. | ANALYZE. |
| [crates/wisedb-exec/src/cost.rs](crates/wisedb-exec/src/cost.rs) | Cost model. | Planner. |
| [crates/wisedb-exec/tests/stats.rs](crates/wisedb-exec/tests/stats.rs) | Day 56 tests. | Test. |
| [docs/daily-log/day-56-stats-planner-explain.md](docs/daily-log/day-56-stats-planner-explain.md) | Day 56 record. | Roz ka record. |
| [crates/wisedb-storage/src/ttl_tests.rs](crates/wisedb-storage/src/ttl_tests.rs) | TTL, expired file drop aur tombstone compaction tests. | Test. |
| [crates/wisedb-model/tests/ttl.rs](crates/wisedb-model/tests/ttl.rs) | TTL har read path par (fake clock). | Test. |
| [crates/wisedb-exec/tests/ttl.rs](crates/wisedb-exec/tests/ttl.rs) | TTL text se execute tak. | Test. |
| [crates/wisedb-raft/tests/ttl.rs](crates/wisedb-raft/tests/ttl.rs) | Leader clock aur monotonic cluster time. | Test. |
| [docs/decisions/0046-ttl-tombstone-compaction.md](docs/decisions/0046-ttl-tombstone-compaction.md) | TTL + tombstone compaction faisle. | Docs. |
| [docs/daily-log/day-51-ttl.md](docs/daily-log/day-51-ttl.md) | Day 51 record. | Roz ka record. |
| [crates/wisedb-exec/src/agg.rs](crates/wisedb-exec/src/agg.rs) | Aggregation pipeline: group, having, sort / top-n. | Day 57. |
| [crates/wisedb-exec/tests/aggregate.rs](crates/wisedb-exec/tests/aggregate.rs) | Aggregation tests (Vec reference, top-n, work_mem). | Test. |
| [crates/wisedb-bench/src/bin/bench_aggregate.rs](crates/wisedb-bench/src/bin/bench_aggregate.rs) | Group by / top-n benchmark. | Bench. |
| [docs/decisions/0048-aggregation-pipeline.md](docs/decisions/0048-aggregation-pipeline.md) | Aggregation faisle. | Docs. |
| [docs/daily-log/day-57-aggregation.md](docs/daily-log/day-57-aggregation.md) | Day 57 record. | Roz ka record. |
| [crates/wisedb-storage/src/family.rs](crates/wisedb-storage/src/family.rs) | `CompactionStrategy`, `FamilyStats`, key prefix -> family routing. | Code. |
| [crates/wisedb-storage/src/family_tests.rs](crates/wisedb-storage/src/family_tests.rs) | Column family, size-tiered / TWCS aur model tests. | Test. |
| [crates/wisedb-model/src/family.rs](crates/wisedb-model/src/family.rs) | Table -> column family entry. | Code. |
| [crates/wisedb-model/tests/families.rs](crates/wisedb-model/tests/families.rs) | Table family create / restore / abort tests. | Test. |
| [crates/wisedb-bench/src/bin/bench_families.rs](crates/wisedb-bench/src/bin/bench_families.rs) | Teeno strategies ka write amp aur read latency. | Bench. |
| [docs/daily-log/day-49-50-column-families.md](docs/daily-log/day-49-50-column-families.md) | Day 49-50 record. | Roz ka record. |
| [docs/decisions/0043-column-families.md](docs/decisions/0043-column-families.md) | Column families faisle. | Docs. |
| [docs/daily-log/day-43-streaming-cursors.md](docs/daily-log/day-43-streaming-cursors.md) | Day 43 record. | Roz ka record. |
| [docs/decisions/0029-streaming-cursors.md](docs/decisions/0029-streaming-cursors.md) | Streaming/cursor faisle. | Docs. |
| [crates/wisedb-exec/src/stream.rs](crates/wisedb-exec/src/stream.rs) | `execute_stream` aur `Cursor`. | Bade nateeje chunks mein. |
| [crates/wisedb-exec/tests/stream.rs](crates/wisedb-exec/tests/stream.rs) | Lazy pipeline/cursor tests. | Scan sach mein rukta hai. |
| [crates/wisedb-server/src/stream.rs](crates/wisedb-server/src/stream.rs) | Stream config, chunk bhejna, cursor helpers. | Backpressure. |
| [crates/wisedb-server/tests/streaming.rs](crates/wisedb-server/tests/streaming.rs) | `ExecuteStream`/cursor tests. | Disconnect, TTL, backpressure. |
| [crates/wisedb-bench/src/bin/bench_scan.rs](crates/wisedb-bench/src/bin/bench_scan.rs) | Scan/limit benchmark. | Pehle/baad. |
| [crates/wisedb-bench/src/bin/bench_full_scan.rs](crates/wisedb-bench/src/bin/bench_full_scan.rs) | Poore table scan ka benchmark (3 / 20 columns, garam / thanda). | ns/row, har query ke liye. |
| [crates/wisedb-exec/tests/projection.rs](crates/wisedb-exec/tests/projection.rs) | Projection pushdown ke tests. | Kam columns decode karne se nateeja na badle. |
| [crates/wisedb-server/src/peer.rs](crates/wisedb-server/src/peer.rs) | `WiseDbPeer` service (Raft + admin RPC). | Peer port ka handler. |
| [crates/wisedb-server/src/join.rs](crates/wisedb-server/src/join.rs) | `--join` flow (learner phir voter). | Naya node jodna. |
| [crates/wisedb-raft/src/addr.rs](crates/wisedb-raft/src/addr.rs) | `peer#client` address helpers. | Dono address ek string mein. |
| [crates/wisedb-txn/tests/group_commit.rs](crates/wisedb-txn/tests/group_commit.rs) | Group commit tests. | Hole/poison/order. |
| [crates/wisedb-raft/tests/batch_apply.rs](crates/wisedb-raft/tests/batch_apply.rs) | Apply batching tests. | Batch + mid-batch failure. |
| [crates/wisedb-bench/src/bin/bench_commit.rs](crates/wisedb-bench/src/bin/bench_commit.rs) | Commit-path benchmark. | Txn/s aur Raft writes/s. |
| [crates/wisedb-raft/tests/failstop.rs](crates/wisedb-raft/tests/failstop.rs) | Apply fail-stop test. | Test. |
| [docs/concepts/hybrid-query.md](docs/concepts/hybrid-query.md) | Hybrid query concept. | Docs. |
| [docs/daily-log/day-20-hybrid-query.md](docs/daily-log/day-20-hybrid-query.md) | Day 20 record. | Roz ka record. |
| [docs/decisions/0018-hybrid-query.md](docs/decisions/0018-hybrid-query.md) | Day 20 faisle. | Docs. |
| [docs/daily-log/day-14-week2-review.md](docs/daily-log/day-14-week2-review.md) | Day 14: Week 2 review, crash proptest, API freeze. | Roz ka record. |
| [docs/daily-log/day-13-config-metrics.md](docs/daily-log/day-13-config-metrics.md) | Day 13: config, logs, counters. | Roz ka record. |
| [docs/daily-log/day-12-performance.md](docs/daily-log/day-12-performance.md) | Day 12: benchmarks, group commit, block cache. | Roz ka record. |
| [docs/daily-log/day-11-snapshots-gc.md](docs/daily-log/day-11-snapshots-gc.md) | Day 11: snapshots aur GC watermark. | Roz ka record. |
| [docs/daily-log/day-10-transactions.md](docs/daily-log/day-10-transactions.md) | Day 10: `wisedb-txn` crate, snapshot isolation. | Roz ka record. |
| [docs/daily-log/day-09-mvcc.md](docs/daily-log/day-09-mvcc.md) | Day 9: MVCC wrapper, starvation fix. | Roz ka record. |
| [docs/daily-log/day-08-compaction.md](docs/daily-log/day-08-compaction.md) | Day 8: L0 -> L1 compaction, state-race fix, 5M checkpoint. | Roz ka record. |
| [docs/daily-log/day-07-merge-scan.md](docs/daily-log/day-07-merge-scan.md) | Day 7: merge iterator, lazy scan, checkpoint proptest. | Roz ka record. |
| [docs/daily-log/day-06-lsm-engine.md](docs/daily-log/day-06-lsm-engine.md) | Day 6 ka kaam: engine jodna, flush, manifest, recovery, tests, Day 7 ke notes. | Roz ka record. |
| [docs/daily-log/day-05-sstable-reader-bloom.md](docs/daily-log/day-05-sstable-reader-bloom.md) | Day 5 ka kaam: reader, bloom, plan se aage ke best practices, edge-case tests, Day 6 ke notes. | Roz ka record. |
| [docs/daily-log/day-02-memtable.md](docs/daily-log/day-02-memtable.md) | Day 2 ka kaam: steps, tests, error aur fix. | Roz ka record, taaki kal kaam wahin se shuru ho. |
| [docs/daily-log/day-03-wal.md](docs/daily-log/day-03-wal.md) | Day 3 ka kaam: Day 1 ke chhoote hue kaam, WAL, tests, Day 4 ke notes. | Roz ka record. |
| [docs/decisions/0001-crate-name-wisedb-storage.md](docs/decisions/0001-crate-name-wisedb-storage.md) | Crate rename ka faisla aur wajah. | Faisle ke peeche ka context kho na jaaye. |
| [docs/decisions/0012-api-freeze.md](docs/decisions/0012-api-freeze.md) | Kya stable hai, kya internal, freeze ke niyam. | API todne se pehle yahan dekho. |
| [docs/decisions/0011-config-and-metrics.md](docs/decisions/0011-config-and-metrics.md) | Config/metrics ke faisle. | Wajah yaad rahe. |
| [docs/decisions/0010-performance-choices.md](docs/decisions/0010-performance-choices.md) | Performance ke faisle aur trade-offs. | Wajah yaad rahe. |
| [docs/decisions/0009-mvcc-gc-design.md](docs/decisions/0009-mvcc-gc-design.md) | GC ke faisle aur seemayein. | Wajah yaad rahe. |
| [docs/decisions/0008-transaction-design.md](docs/decisions/0008-transaction-design.md) | Transaction ke faisle aur seemayein. | Wajah yaad rahe. |
| [docs/decisions/0007-mvcc-wrapper-design.md](docs/decisions/0007-mvcc-wrapper-design.md) | MVCC ko alag wrapper mein rakhne ke faisle. | Wajah yaad rahe. |
| [docs/decisions/0006-compaction-design.md](docs/decisions/0006-compaction-design.md) | Compaction ke faisle aur seemayein. | Wajah yaad rahe. |
| [docs/decisions/0005-lazy-scan-design.md](docs/decisions/0005-lazy-scan-design.md) | Scan ke faisle: Result items, owned cursors, snapshot isolation nahi. | Wajah yaad rahe. |
| [docs/decisions/0004-lsm-engine-design.md](docs/decisions/0004-lsm-engine-design.md) | LSM engine ke faisle aur seemayein. | Crash safety ke faislon ki wajah. |
| [docs/decisions/0003-sstable-format-v2.md](docs/decisions/0003-sstable-format-v2.md) | SSTable v2: checksums, last_key, stable hash, positional reads, aur jo nahi kiya. | Plan se alag faislon ki wajah. |
| [docs/decisions/0002-wal-design-choices.md](docs/decisions/0002-wal-design-choices.md) | WAL ke design faisle: torn tukda kaatna, har append par flush, lock ka daayra, seemayein. | Jo cheezein code se nahi dikhtin (kyun aisa, aur kya nahi hota) unka record. |

## crates/

`crates/` ke andar har folder ek alag Rust crate hai (library ya binary). Kaam ko chhote crates mein baantne se har hissa alag se test ho sakta hai aur dependencies saaf rehti hain.

### crates/wisedb-storage/ (storage engine)

| File | Kaam | Kyun hai |
|---|---|---|
| [Cargo.toml](crates/wisedb-storage/Cargo.toml) | Crate ka manifest. Dependencies `.workspace = true` se root se aati hain: `bytes`, `crc32fast`, `crossbeam-skiplist`, `thiserror`, `xxhash-rust`; sirf tests ke liye `proptest`, `tempfile`. | Cargo ko batata hai ki crate ko kya chahiye. Versions root mein tay hain. |
| [tests/api_surface.rs](crates/wisedb-storage/tests/api_surface.rs) | API freeze guard: stable signatures/fields compile-time pakke. | Signature badla to compile nahi hoga. |
| [tests/logging.rs](crates/wisedb-storage/tests/logging.rs) | Integration test: `tracing` logs sach mein nikalte hain. | Alag process (global subscriber ek baar). |
| [benches/engine.rs](crates/wisedb-storage/benches/engine.rs) | criterion benchmarks: put (seq/random), get, scan 1000, durable put 1 vs 8 threads. | Numbers naapne ke liye (`cargo bench -p wisedb-storage`). |
| [src/lib.rs](crates/wisedb-storage/src/lib.rs) | Crate ka entry point. Modules jodta hai aur public API `pub use` se deta hai. | Yahan se tay hota hai ki bahar se kya dikhega aur kya andar chhupa rahega. |
| [src/error.rs](crates/wisedb-storage/src/error.rs) | `StorageError { Io, Corruption }` aur `Result<T>`. | Poora crate ek hi error type use kare, to `?` se errors aasani se aage jaate hain. |
| [src/batch.rs](crates/wisedb-storage/src/batch.rs) | `BatchOp` aur `WriteBatch`: kai operations ki ordered list. | Kai writes ko ek unit ki tarah likhne ke liye (WAL mein ek record, atomic). |
| [src/engine.rs](crates/wisedb-storage/src/engine.rs) | `Engine` trait (put, get, delete, scan, write_batch) aur `Key`/`Value` types. | Upar ki layers ek hi interface se baat karein, andar kaun sa engine hai ye unhe na pata ho. |
| [src/memtable.rs](crates/wisedb-storage/src/memtable.rs) | In-memory sorted table (`SkipMap`): `Entry` (`Put`/`Delete` tombstone) aur `MemTable` (put, delete, get, range, iter, approx_size, is_empty, len), tests samet. | Naye writes pehle RAM mein jaate hain kyunki wo tez hai. Day 4 mein ise disk par SSTable ke roop mein flush kiya jaayega. |
| [src/wal.rs](crates/wisedb-storage/src/wal.rs) | Write-Ahead Log: record format (crc32 + len + type + payload), `encode_record`/`decode_record`, `SyncMode`, `Wal` (append/sync), `replay`. | Crash par RAM ka data ud jaata hai. Har write pehle disk par log hoti hai, replay se MemTable wapas banta hai. |
| [src/sstable.rs](crates/wisedb-storage/src/sstable.rs) | SSTable writer: `SsTableBuilder` (add/finish), `SsTableOptions`, `write_memtable`, file layout constants. | MemTable bhar jaane par uska sorted data disk par immutable file me jaata hai, har hissa checksum ke saath. |
| [src/sstable_reader.rs](crates/wisedb-storage/src/sstable_reader.rs) | `SsTable`: `open`, `get`, `range`, `iter`, `verify`; checksum-verified, bounds-checked, lock-free reads. | Disk se key dhoondhna: range -> bloom -> index -> ek block. |
| [src/merge.rs](crates/wisedb-storage/src/merge.rs) | `MergeIterator`: kai sorted sources ka lazy k-way merge (heap), nayi source jeetti hai, tombstone guzarta hai. | `Db::scan` isi par bana hai; Day 8 compaction bhi yahi use karega. |
| [src/filter.rs](crates/wisedb-storage/src/filter.rs) | `CompactionFilter` / `CompactionSession` traits: upar ki layer compaction mein entries hata sake. | MVCC GC bina `Db` ko MVCC sikhaye. |
| [src/mvcc.rs](crates/wisedb-storage/src/mvcc.rs) | `Ts`, `MvccEngine` trait, `MvccDb` wrapper: internal key encoding, `get_at` / `scan_at` / `write_batch_at`. | Har key ke kai versions; Day 10 ke transactions isi par bante hain. |
| [src/config.rs](crates/wisedb-storage/src/config.rs) | `DbOptions::from_toml_str/file` aur `validate`. | Settings TOML se, typo/galat value par saaf error. |
| [src/metrics.rs](crates/wisedb-storage/src/metrics.rs) | Atomic counters aur `MetricsSnapshot`. | Engine ke andar kya ho raha hai. |
| [src/cache.rs](crates/wisedb-storage/src/cache.rs) | `BlockCache`: sharded LRU, decoded data blocks RAM mein. | Garam get/scan mein disk read + crc bachta hai. |
| [src/bloom.rs](crates/wisedb-storage/src/bloom.rs) | Bloom filter (`xxh3` hash, double hashing) aur uska disk format. | "Ye key is file mein nahi hai" ka jawab disk padhe bina. |
| [src/codec.rs](crates/wisedb-storage/src/codec.rs) | Bounds-checked byte `Reader` (WAL aur SSTable dono use karte hain). | Kharab data par panic ki jagah `Corruption`; ek hi code do jagah. |
| [src/db.rs](crates/wisedb-storage/src/db.rs) | `Db`, LSM engine: MemTable + immutables + L0 SSTables, background flush, manifest, recovery, `Engine` implement karta hai. | Sab layers ko jodkar crash-safe key-value store. |
| [src/manifest.rs](crates/wisedb-storage/src/manifest.rs) | Append-only crc-wala manifest: kaun si SSTable live hai, kaun se WAL bekaar. | Crash ke baad sahi state, directory ki files dekhkar nahi. |
| [src/fsutil.rs](crates/wisedb-storage/src/fsutil.rs) | `sync_dir`: directory fsync (unix). | File banne/rename ka record bhi power cut se bache. |
| [src/db_tests.rs](crates/wisedb-storage/src/db_tests.rs) | Db ke tests (flush, recovery, concurrency, model proptest). | Engine ka behaviour public API se verify hota hai. |
| [src/db/checkpoint.rs](crates/wisedb-storage/src/db/checkpoint.rs) | Day 68: `Db::checkpoint` (cut, pins, hard links) aur chalte database mein checkpoint lagana (`prepare_install`, `commit_install`). Tests: `src/db/checkpoint_tests.rs`. | Naya node files se database pata hai; crash par poora purana ya poora naya. |

## Jo repo mein nahi hai (par folder mein ban jaata hai)

| Path | Kya hai | Kyun commit nahi hota |
|---|---|---|
| `target/` | `cargo build` / `cargo test` ka output (compiled code). | `.gitignore` mein hai: bahut bada aur har machine par regenerate ho jaata hai. |
| `NNNNNN.wal`, `NNNNNN.sst`, `MANIFEST`, `LOCK` (kisi data directory ke andar) | Db ka runtime data: WAL, SSTables, manifest, directory lock. | `*.wal`/`*.sst` ignore hain: ye data hai, code nahi. |
