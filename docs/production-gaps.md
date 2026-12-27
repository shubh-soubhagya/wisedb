# WiseDB: production-grade gaps

Source: user ki list (commit `b7edf6b` par, code padh kar likhi gayi). Har item ka status yahan likha jaata hai. **[x] = fix + test + mutation check; [ ] = baaki.**
Note: list ke claims code padh kar the; P0 ke teeno maine pehle verify/reproduce kiye (neeche), baaki abhi verify nahi hue.

## P0
- [x] **Raft apply mein disk error ko command error maan lena** (`sm.rs`). Verify kiya: sach tha. `ExecError::is_node_local()` (storage/IO ya node-local conflict) par apply `Err` deta hai, node ruk jaata hai (fail-stop), marker aage nahi badhta. Logical errors (duplicate pk, type) pehle ki tarah command-fail. Test: `wisedb-raft/tests/failstop.rs`. Mutation: check hata do to `Ok(CommandResult{error: Some(..)})` aata hai (write chupchap gayab).
- [x] **Parser nesting depth limit** (`parser.rs`). Verify kiya: sach tha, `STATUS_STACK_OVERFLOW` se process abort (test mein reproduce). `MAX_EXPR_DEPTH = 64` (recursion aur tree gehrai dono; lambi `and`/`or` chain bhi, kyunki wo left-deep tree banati hai), `MAX_SCRIPT_BYTES = 16 MiB`. 64 isliye ki serde_json ki recursion limit 128 hai: parse ho jaaye par follower log entry deserialize na kar paaye to cluster atak jaata. Tests: `wisedb-lang/tests/lang.rs` (5).
- [x] **Sessions expire nahi hote** (`service.rs`, `cluster.rs`). Naya `sessions.rs`: idle TTL (default 300 s) + khuli txn ki max umar (300 s), background reaper thread. Server flags `--session-idle-secs`, `--txn-max-secs`. Tests: `wisedb-server/tests/grpc.rs` (3). Limit: cluster-mode ka expiry path wahi `SessionTable` use karta hai par uska alag end-to-end test nahi hai.

## P1: Security aur server
- [x] **Client API par auth/TLS** (Day 32): shared token + optional TLS, dekho [concepts/security.md](concepts/security.md). Asli binaries se smoke.
- [x] **Server-generated session ids** (Day 33): `OpenSession` RPC, 128-bit random (OS RNG), anjaana id -> `NOT_FOUND`. Tests: `hardening.rs::session_ids_are_server_made_random_and_unknown_ids_are_refused`, `grpc.rs` expiry tests (NotFound). Mutation: lookup ko "na mile to naya banao" kiya -> test fail.
- [x] **Raft alag port + mTLS** (Day 34): `WiseDbPeer` service, `--peer-addr`, `--peer-tls-cert/key/ca` (`client_ca_root`), client port par Raft RPC nahi. Decision 0027. Tests: `client_port_has_no_raft_or_admin_rpc`, `peer_port_demands_a_client_certificate`. Mutation (APPLIED): `client_auth_optional(true)` -> test fail.
- [ ] Per-user auth/roles, mTLS, token rotation.
- [x] **Request limits** (Day 33): timeout (`--request-timeout-secs`, cooperative scan deadline; txn khuli rehti hai, session ka reaper rollback karta hai), `--max-result-rows` -> error (kaatna nahi), `--max-inflight` semaphore + per-connection limit, keepalive (server + `GrpcTransport`), explicit message-size. Tests: `hardening.rs` (rows, timeout, inflight, big request), `exec.rs` (3). Mutations (confirmed applied): rows limit hata -> fail; timeout 30 s par fix -> fail; semaphore bada -> fail. Baaki: streaming results, aur 16 MiB server-side cap Raft alag port par jaane ke baad (abhi Raft 256 MiB ke liye server limit 256 MiB; Execute ki 16 MiB seema parser (`MAX_SCRIPT_BYTES`) lagata hai).
- [x] **Error code enum** (Day 33): proto `ErrorCode` + `ExecuteResponse.code`, mapping ek jagah (`convert.rs::code_of`, `ExecError::kind`), purana `error` string bhi. CLI: CONFLICT -> "dobara try karo". Tests: `every_error_kind_maps_to_its_wire_code`, `write_write_conflict_reports_conflict_code_end_to_end`, CLI `hints_follow_error_code`. Mutation: Conflict ko Internal map kiya -> dono server tests fail.
- [x] **SIGTERM + graceful drain** (Day 33): `serve()` (drain -> in-flight poore -> gRPC band -> Raft shutdown -> flush); unix SIGTERM, Windows ctrl_close/ctrl_shutdown. Test: `shutdown_lets_inflight_finish_and_turns_new_requests_away` (+ unix-only `sigterm_triggers_the_same_drain_path`, Windows par chala nahi). Mutation: drain check hata diya -> test fail.
- [x] **Raft fail-stop ke baad process exit** (Day 33): `RaftNode::is_healthy/fatal_error`; server watcher `serve()` -> `ServeExit::FailStop` -> non-zero exit; fail-stop ke baad har request (EVENTUAL bhi) `UNAVAILABLE`. Tests: `failstop.rs`, `hardening.rs::fail_stopped_node_refuses_even_eventual_reads_at_the_service`, `serve_exits_with_failstop_when_the_raft_node_stops`. Mutations: `fatal_error` hamesha None -> raft test fail; service ka check hata diya -> service test fail; watcher band -> serve test fail.
- [x] **Flaky `metrics_count_operations`** (Day 33): `flushes`/`compactions` counter state swap ke BAAD badhta tha, to `flush()` lautne par counter 0 dikh sakta tha (CI run 50603428476). Counter ab swap se pehle. Test: `flush_counter_is_visible_as_soon_as_flush_returns` (test hook, bina sleep). Mutation: counter wapas baad mein -> CI jaisa `left: 0, right: 1`.

## P1: Transaction throughput
- [x] **Group commit** (Day 35): fsync lock ke bahar, durable-prefix par `last_committed`, write fail -> poison/fail-stop. Decision 0028. Tests: `wisedb-txn/tests/group_commit.rs` (5). Mutations (APPLIED): hole -> 2 deterministic tests fail (random stress test nahi pakadta); pending keys hata -> 3 fail. Bench: 16 threads 330 -> 2725 txn/s.
- [ ] Sirf snapshot isolation (write skew): optional SERIALIZABLE (SSI).

## P1: Storage scale
- [ ] Compaction flusher thread par: alag threads, L0 slowdown/stop, rate limiter.
- [ ] MVCC point read bloom use nahi karta: user-key prefix bloom.
- [ ] Har SSTable ka file handle khula: table cache (`max_open_files`).
- [ ] Manifest kabhi chhota nahi hota.
- [ ] Compression nahi (prefix + LZ4/Zstd).

## P1: Cluster (Raft)
- [x] **Chunked checkpoint snapshot** (Day 68): files tukdon mein, crc + `verify`, atomic swap. Decision 0060. Tests: `wisedb-storage/src/db/checkpoint_tests.rs`, `wisedb-model/tests/checkpoint.rs`, `wisedb-raft/tests/snapshot.rs`, `wisedb-server/tests/cluster.rs` (token, mTLS). Baaki: nodes ke beech delta nahi, poora data jaata hai.
- [x] Snapshot message 256 MB cap (Day 68): har tukda max 4 MiB. Purane version wale node ko JSON sirf 64 MiB tak.
- [x] **Raft apply batching** (Day 35): max 256 entries, ek `sync()`, har entry ka apna result, `--apply-sync`. Tests: `batch_apply.rs` (2), `cluster.rs::concurrent_writes_with_batch_apply_leave_three_nodes_identical`. Mutations (APPLIED): batch=1 -> fail, logical error swallow -> fail. Bench: Raft 1-node 16 proposers 190 -> 270 (chhota gain).
- [ ] Log/RPC JSON: bincode/prost.
- [x] **Dynamic membership** (Day 34): `AddLearner`/`ChangeMembership`/`RemoveNode`/`ClusterStatus`, `--join`, `Op::AdminAddNode/AdminRemoveNode/AdminStatus` (admin token). Tests: `fourth_node_joins_as_learner_then_voter_and_data_is_identical`, `admin_commands_over_execute_add_remove_and_need_the_admin_token`, `two_simultaneous_membership_changes_are_serialized_and_both_succeed`. Mutations (APPLIED): admin check `if false` -> fail; membership list lock se pehle -> fail. Limits: hata hua node khud band nahi hota; node apne listen address se alag address advertise nahi kar sakta.
- [x] **Cluster txn mein read/conflict check:** reads (writes se pehle) + commit par content-hash jaanch, har replica par deterministic. Decision 0057. Tests: `wisedb-server/tests/cluster.rs` (stale read, phantom, concurrent writers, leader change, size cap), `wisedb-raft/src/sm.rs` (replica verdict, TTL, point read, log decode). Baaki: write ke baad read nahi, apply-time rescan ka kharcha naapa nahi.
- [ ] MVCC ts = Raft log index nahi.

## P2: Query aur vector
- [x] **Lazy pipeline, streaming, cursors** (Day 43): `limit` scan rokta hai (200k rows: 607 ms -> 0.14 ms), `ExecuteStream` bounded channel ke saath, `OpenCursor/FetchMore/CloseCursor` TTL ke saath. Decision 0029. Tests: `wisedb-exec/tests/stream.rs`, `wisedb-server/tests/streaming.rs`, `cluster.rs::streaming_and_cursors_follow_the_cluster_read_rules`. Baaki: `Remove`/`Modify`/hybrid filter abhi bhi sab RAM mein; in-process test mein scan window se bahut aage nikalne ki wajah samajh nahi aayi.
- [x] **Tez full scan** (Kaam C): projection, kam allocation, readahead; `sum` 200k x 3 columns 2237 -> 511 ns/row. Decision 0058. Test: `wisedb-exec/tests/projection.rs`. Baaki: < 500 ns/row sirf `count` par; readahead `work_mem` mein nahi ginta.
- [ ] `!=` nahi.
- [x] **OFFSET aur aggregates** (Day 57, decision 0048). Baaki: count(distinct), disk spill, aggregate par cursor, group order ke liye index chunna.
- [ ] Schema change nahi; online index build.
- [x] **Admission control v2** (Day 38): bounded queue, BUSY + retry-after, read/write lanes, cores x 4 default. Decision 0032. Test: `wisedb-server/tests/admission.rs`. Baaki: metrics endpoint; overload par throughput ~20% kam (naapa).
- [x] **Commit pipeline** (Day 39): 64-shard conflict check, pipelined txns ek fsync baant-te hain. Decision 0033. Baaki: active-map lock, WAL append serial, cluster/stream pipelining nahi.
- [x] **Memory budget, work_mem, max txn size** (Day 44): `--memory-budget`, `--work-mem`, `--max-txn-bytes`. Decision 0034. Baaki: disk spill, memtable flush/HNSW evict, cluster Remove/Modify ki seema, cgroup limit.
- [x] **Clock-sweep block cache** (Day 45): hit par sirf atomics. Decision 0036. Baaki: slot table (~2%) memory budget mein nahi gini.
- [x] **Compaction alag thread, L0 stall, rate limiter, checkpoint, manifest rewrite** (Day 46). Decision 0035. Baaki: parallel compaction, metrics endpoint.
- [x] **Range + composite + unique index, ORDER BY via index** (Day 52). Decision 0039.
- [x] **Nested JSON paths, array contains, partial update** (Day 54). Decision 0044. Baaki: path index (Day 55), paths par ORDER BY, document fields par blind merge.
- [x] **JSON field / array element inverted index** (Day 55). Decision 0045. Baaki: range aur `exists` index se, drop index, online build.
- [x] **Stats, cost-based planner, EXPLAIN** (Day 56, Day 53 ka PkPrefix bhi). Decision 0047. Baaki: cost constants naape nahi, non-indexed columns ke stats nahi, auto-analyze stats restart par nahi bachte.
- [x] **TTL + tombstone-heavy compaction** (Day 51). Decision 0046. Baaki: expired vectors HNSW mein rebuild tak; idle cluster physical drop agle write par; rolling upgrade ke dauran TTL use na karein; raw KV par TTL nahi.
- [x] **Row lock + secondary index:** lock pakadne wali txn ki index query locked rows ko purani snapshot entries se dekhti thi (badli row chhoot jaati, hati row par `Decode` error). Ab locked rows ki entries unki abhi ki value se banti hain. Test: `wisedb-model/tests/locked_index.rs`.
- [x] **Durability levels** (Day 40): Strict (default) / Async per session, request ya table. Decision 0037. Baaki: cluster mein Async ka asar nahi, table level ka ALTER nahi.
- [x] **Async durability ka 401 ms lag:** wajah disk ka dheema fsync (bahari load par akela `sync_all` 373 ms, lag 1.4 s tak) + ek waqt par ek fsync. Ab `--async-max-late-ms` (100) backpressure loss window seemit karta hai. Decision 0056. Tests: `db_tests.rs::async_writers_*`. Baaki: fsync latency khud nahi ghatti (lag metric bada dikh sakta hai); do fsync overlap nahi.
- [x] **Async commit threads ke saath dheema hota tha** (Phase P, Kaam B): har commit sabko jagata tha + MemTable insert lock ke andar. 64 threads par 36.5k -> 205k writes/s. Decision 0061. Baaki: lag spike (588 ms, ek run) ki wajah naapni hai; ek commit ki sabse lambi deri 65-180 ms (flush ka intezaar).
- [x] **Merge operators + conflict mode** (Day 41): hot counters par conflict nahi. Decision 0038. Baaki: indexed columns par merge nahi, non-commutative hot rows ke liye row locks (Day 42), conflict stats restart par reset.
- [x] DDL aur concurrent writers ab conflict karte hain, index rows nahi chhodta (decision 0042).
- [x] **Row locks** (Day 42): hot rows par retry storm nahi. Decision 0040. Baaki: wide-column, range/shared locks, nowait; lock waiters admission permit ghere rehte hain.
- [x] **Leveled compaction L0..L6** (Day 47-48). Decision 0041. Baaki: ek waqt par ek compaction, dynamic level sizing / priority nahi, 2 GB+ amplification naapa nahi.
- [x] **Column families + per-table compaction strategy** (Day 49-50). Decision 0043. Baaki: purani table ki strategy badalna, TWCS mein poora window expire karna (Day 51), family metrics server par nahi.
- [ ] Benchmark mein kabhi-kabhi ek `put` 1.2-8 s tak atka; wajah jaanchi nahi.
- [ ] Cluster mode mein row locks nahi (`INVALID`): sahi lock replicated state maangta hai (decision 0057). Optimistic check ab hai; hot counters ke liye merge operators.
- [ ] Online index build nahi: lagataar writes wali table par `CREATE INDEX` / `DROP TABLE` baar-baar `Conflict` de sakta hai.
- [x] Index range aur full scan ke beech cost-based chunaav (Day 56, decision 0047).
- [x] **Prepared statements + params** (Day 37): `Prepare`, `statement_id` + binary `params`, injection ka rasta band. Decision 0031. Tests: `wisedb-lang/tests/prepared.rs`, `wisedb-server/tests/prepared.rs`. Baaki: text parser khud dheema.
- [x] **Async HNSW indexing** (Day 36): commit graph ko nahi chhoota; index log + background indexer + delta search; `--ann-max-delta`. Ingest ke dauran search p99 58.7 -> 17.6 ms. Decision 0030. Test: `wisedb-model/tests/ann_async.rs`. Baaki: kabhi-kabhi ~200 ms lock wait (wajah pata nahi).
- [x] **Vector benchmark harness** (Day 58): `wisedb-vecbench`, teen datasets par baseline. Decision 0049, `docs/vector-research.md`.
- [x] **HNSW low-level speed** (Day 59): flat layout, visited pool, AVX2/AVX-512/NEON, prefetch. Decision 0050. Baaki: AVX-512/NEON chalaye nahi gaye; visited pool memory budget mein nahi.
- [x] **HNSW parallel build + recall target** (Day 60): `insert_bulk`, `WITH (recall)`, reorder / early termination flags. Decision 0051. Baaki: `k > 10` ka recall naapa nahi. (Load ki peak RAM aur tuned `ef` persist: Day 61.)
- [x] **HNSW persistence + cleanup** (Day 61): checkpoint file (crc, version, `last_applied_ts`), restart par load + log replay, deleted > 20% par background rebuild, insert ka hisaab read lock mein. Decision 0052. Test: `wisedb-model/tests/ann_persist.rs`. Baaki: cleanup mein do graph RAM mein (budget mein nahi); vector buffer badhte waqt copy write lock mein; expired (TTL) vectors cleanup shuru nahi karte; band karte waqt checkpoint nahi; power cut par `Async` + file ka kram sirf code se, test nahi.
- [x] **Vector quantization + rerank** (Day 62): `sq8` / `pq` / `binary`, f32 RAM se bahar, storage se exact rerank, drift par retrain, graph file version 2. Decision 0053. Tests: `wisedb-model/tests/{ann_quant,hnsw_quant}.rs`. Baaki: build / retrain ke waqt f32 phir bhi RAM mein; thande cache par rerank naapa nahi; `pq` ka `m` DDL mein nahi; NEON kernel chalaya nahi.
- [x] **Filter ke saath vector search** (Day 63): stats se raasta (exact / filtered graph / nazdeeki rows par filter / partition graph), DDL partition column, graph file version 3. Decision 0054. Test: `wisedb-model/tests/ann_filter.rs`. Baaki: partition sirf `==` par, bina-tenant search har partition mein; thande cache par naapa nahi; 1M par sirf andaaza.
- [x] **IVF-Flat index** (Day 64): HNSW wali hi indexer / log / checkpoint machinery par, k-means lists, drift par retrain, `nprobe` khud chunna. Decision 0059. Test: `wisedb-model/tests/ann_ivf.rs`. Baaki: IVF-PQ nahi (f32 RAM mein); expired (TTL) vectors sirf retrain par jaate hain; bahut purane snapshot par exact scan.
- [x] **HNSW search transaction ke snapshot par sahi** (decision 0064): delta / apni / snapshot ke baad badli rows beam nahi bharti, purane snapshot ko hati hui rows bhi milti hain. Test: `wisedb-model/tests/ann_snapshot.rs`. Baaki: bahut purana snapshot + 4,096 se zyada badlav = exact scan; Sq8 range se bahar ki rows par `Acorn` atakta hai.

## P2: Operations
- [ ] Backup/restore, Prometheus `/metrics`, health/admin RPCs, format versioning, periodic scrub.
- [ ] `cargo fuzz`, crash-injection, Jepsen-style, 24h soak.
- [ ] Packaging (Docker, systemd), client library (leader redirect + conflict retry).

## Suggested order
1. P0 (ho gaya). 2. Security (TLS + auth, Raft alag port, server-generated session ids). 3. Txn throughput + Raft apply batching. 4. Storage scale. 5. Snapshot + membership. 6. Query. 7. Vector. 8. Operations.

- [x] **Hot row par row lock ~253 txn/s:** profile: 1 fsync per txn + release par `notify_all` (thundering herd). Ek request wali transaction ab fsync ka intezaar jawab tak taalti hai (297 -> 7,100-8,000 txn/s), har waiter ka apna condvar (Async 720 -> 3,600). Interactive (client value padh kar likhta hai) 1 commit per fsync par hi rahega: durable data dikhane ke niyam ke saath isse aage nahi ja sakte. Decision 0055. Tests: `wisedb-txn/tests/locks.rs::deferred_*`, `wisedb-exec/tests/locks.rs`.
- [ ] **`FamilyStats::space_amp` sirf andaaza hai** (non-leveled mein base = sabse purana run).
