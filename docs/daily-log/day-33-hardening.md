# Day 33: 2 bugs + server hardening

**Bug 1 (flaky test):** `metrics_count_operations` (CI `left: 0, right: 1`). Wajah: `flushes` counter flusher thread mein state swap ke baad badhta tha; `flush()` swap dekh kar lautta hai, counter se pehle. Fix: counter swap se pehle (compactions ka bhi). Test hook (`after_swap_hook`, sirf `cfg(test)`) se flusher ko swap ke baad rok kar assert, sleep nahi. Mutation ne CI jaisi hi failure di.

**Bug 2 (zombie after fail-stop):** Raft apply fail-stop ke baad process zinda rehta tha (EVENTUAL reads purana data deti). Ab `RaftNode::is_healthy/fatal_error`; `serve()` use poll karta hai, drain karta hai aur `ServeExit::FailStop` se `main` non-zero exit deta hai; beech mein har request `UNAVAILABLE`.

**Session ids:** `OpenSession` RPC, 128-bit random. Anjaana id -> `NOT_FOUND`. Cluster mein session node-local. CLI `OpenSession` karta hai; redirect/NotFound par naya session aur saaf message.

**Limits:** timeout (cooperative scan deadline), max rows (error, kaatna nahi), max inflight (semaphore, turant `RESOURCE_EXHAUSTED`), keepalive (server + `GrpcTransport`), message size (server 256 MiB kyunki Raft usi service par hai).

**Error codes:** `ErrorCode` enum + `ExecuteResponse.code`; mapping `convert.rs::code_of` mein (exhaustive).

**Shutdown:** `serve()`: drain -> in-flight -> gRPC -> Raft -> flush. SIGTERM (unix), ctrl_close/ctrl_shutdown (Windows).

**Pakda gaya:** server-side fail-stop test pehle `serve()` ke drain ki wajah se service ke apne check ke bina bhi pass ho raha tha (mutation ne pakda); isliye service ka check `serve()` ke bina alag test mein hai.

**Nahi kiya:** Raft alag port + mTLS, per-user auth, token rotation (agle din). CLI redirect ka asli-cluster test nahi (sirf `code_hint` unit test). Unix SIGTERM test Windows par chala nahi.
