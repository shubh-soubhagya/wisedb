# Day 23: gRPC server + CLI

**Banaya:** `proto/wisedb.proto`; crate `wisedb-server` (lib: `service`, `convert`; bin: `wisedb-server`; `build.rs` tonic-prost-build + vendored protoc); crate `wisedb-cli` (rustyline REPL). `wisedb-lang` mein `Language::is_complete`.

**Tests:** `wisedb-server/tests/grpc.rs` (5, asli TCP socket): poori script wire par (create/put/get/nearest/kv), parse error = kuch nahi chalta, runtime error = adhe nateeje + error, sessions (Begin/Commit/Rollback kai calls mein, A/B isolation, khaali id = naya), consistency field + galat value reject, 8 clients x 25 concurrent inserts (200 rows). `lang` mein `is_complete` test.

**Mutation:** session lookup hamesha "naya session" kiya -> sessions test fail.

**Checkpoint (haath se, asli binaries):** server `--data` ke saath chalaya; CLI ko script pipe ki: table, index, rows, ANN, filter wala fetch, filter + nearest (distance ke saath) sab chale; server band karke dobara chalaya: data aur nearest wapas mile (ANN graph storage se dobara bana). Bina bhari language ke server saaf error se rukta hai. Test language (`lang/test.lang.toml`) use hui kyunki tumhari `wisedb.lang.toml` abhi khaali template hai.

**Galti (meri):** pehle test mein nearest ka expected order galat tha: default metric Cosine hai, to [5,5] aur [9,9] ek hi disha = barabar distance (tie pk se). Test data alag dishaon ke vectors se badla; code sahi tha.

**Agle din (24-25):** openraft: log storage, state machine, network, `Raft` RPC. Yahi din plan ka serialized `Command` (WriteBatch) aayega.
