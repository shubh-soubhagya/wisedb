# WiseDB: production-grade gaps

Source: user ki list (commit `b7edf6b` par, code padh kar likhi gayi). Har item ka status yahan likha jaata hai. **[x] = fix + test + mutation check; [ ] = baaki.**
Note: list ke claims code padh kar the; P0 ke teeno maine pehle verify/reproduce kiye (neeche), baaki abhi verify nahi hue.

## P0
- [x] **Raft apply mein disk error ko command error maan lena** (`sm.rs`). Verify kiya: sach tha. `ExecError::is_node_local()` (storage/IO ya node-local conflict) par apply `Err` deta hai, node ruk jaata hai (fail-stop), marker aage nahi badhta. Logical errors (duplicate pk, type) pehle ki tarah command-fail. Test: `wisedb-raft/tests/failstop.rs`. Mutation: check hata do to `Ok(CommandResult{error: Some(..)})` aata hai (write chupchap gayab).
- [x] **Parser nesting depth limit** (`parser.rs`). Verify kiya: sach tha, `STATUS_STACK_OVERFLOW` se process abort (test mein reproduce). `MAX_EXPR_DEPTH = 64` (recursion aur tree gehrai dono; lambi `and`/`or` chain bhi, kyunki wo left-deep tree banati hai), `MAX_SCRIPT_BYTES = 16 MiB`. 64 isliye ki serde_json ki recursion limit 128 hai: parse ho jaaye par follower log entry deserialize na kar paaye to cluster atak jaata. Tests: `wisedb-lang/tests/lang.rs` (5).
- [x] **Sessions expire nahi hote** (`service.rs`, `cluster.rs`). Naya `sessions.rs`: idle TTL (default 300 s) + khuli txn ki max umar (300 s), background reaper thread. Server flags `--session-idle-secs`, `--txn-max-secs`. Tests: `wisedb-server/tests/grpc.rs` (3). Limit: cluster-mode ka expiry path wahi `SessionTable` use karta hai par uska alag end-to-end test nahi hai.

## P1: Security aur server
- [x] **Client API par auth/TLS** (Day 32): shared token + optional TLS, dekho [concepts/security.md](concepts/security.md). Asli binaries se smoke.
- [ ] Session id abhi bhi client banata hai (server random banaye): token wala client doosre ka session guess kar sakta hai.
- [ ] Raft RPC ab token se protected hai par abhi bhi client wale port par; alag port + mTLS baaki.
- [ ] Per-user auth/roles, mTLS, token rotation.
- [ ] Request timeout, max rows, max message size, streaming results.
- [ ] Error code enum (CONFLICT, NOT_LEADER, INVALID, INTERNAL), sirf string nahi.
- [ ] SIGTERM + graceful drain (abhi sirf Ctrl+C).

## P1: Transaction throughput
- [ ] Commit fsync ke dauraan global lock (`wisedb-txn/src/lib.rs`): lock ke bahar WAL write, commit queue.
- [ ] Sirf snapshot isolation (write skew): optional SERIALIZABLE (SSI).

## P1: Storage scale
- [ ] Sirf L0/L1: leveled compaction.
- [ ] Compaction flusher thread par: alag threads, L0 slowdown/stop, rate limiter.
- [ ] MVCC point read bloom use nahi karta: user-key prefix bloom.
- [ ] Har SSTable ka file handle khula: table cache (`max_open_files`).
- [ ] Manifest kabhi chhota nahi hota.
- [ ] Compression nahi (prefix + LZ4/Zstd).

## P1: Cluster (Raft)
- [ ] Snapshot = poore DB ka JSON memory mein: chunked checkpoint stream.
- [ ] Snapshot message 256 MB cap.
- [ ] Har entry alag apply + alag fsync: batch apply.
- [ ] Log/RPC JSON: bincode/prost.
- [ ] Membership fixed: `add_learner` + `change_membership`.
- [ ] Cluster txn mein read/conflict check nahi.
- [ ] MVCC ts = Raft log index nahi.

## P2: Query aur vector
- [ ] `limit` poore scan ke baad (lazy pipeline).
- [ ] Index sirf `==`; ORDER BY, OFFSET, aggregates, `<=`/`>=`/`!=` nahi.
- [ ] Schema change nahi; online index build.
- [ ] HNSW persist nahi; deleted nodes kabhi nahi hatte; ek index par ek RwLock.
- [ ] Vector sirf f32, sab RAM mein (quantization).

## P2: Operations
- [ ] Backup/restore, Prometheus `/metrics`, health/admin RPCs, format versioning, periodic scrub.
- [ ] `cargo fuzz`, crash-injection, Jepsen-style, 24h soak.
- [ ] Packaging (Docker, systemd), client library (leader redirect + conflict retry).

## Suggested order
1. P0 (ho gaya). 2. Security (TLS + auth, Raft alag port, server-generated session ids). 3. Txn throughput + Raft apply batching. 4. Storage scale. 5. Snapshot + membership. 6. Query. 7. Vector. 8. Operations.
