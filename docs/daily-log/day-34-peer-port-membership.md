# Day 34: Raft alag port + mTLS, dynamic membership

**Banaya:**
- `proto`: `WiseDb` se `Raft` hata; naya `WiseDbPeer {Raft, AddLearner, ChangeMembership, RemoveNode, ClusterStatus}`.
- `peer.rs` (`PeerService`), `server.rs` (do listeners, dono ek hi drain/shutdown raaste par), `join.rs` (`--join`), `tls.rs` (mTLS config), `auth.rs` (admin token), `wisedb-raft/src/addr.rs` (`peer#client`).
- `RaftNode`: `status`, `add_learner`, `add_voters`, `change_membership`, `remove_node`, `voters`.
- Language: `Op::AdminAddNode`, `AdminRemoveNode`, `AdminStatus` + `lang/test.lang.toml` dummy words; `lang/wisedb.lang.toml` mein 3 naye `{{...}}` placeholders (tumhe bharne hain: `KW_NODE_ADD`, `KW_NODE_REMOVE`, `KW_NODE_STATUS`).
- Flags: `--peer-addr`, `--peers id=peer#client`, `--join`, `--peer-tls-cert/key/ca`, `--admin-token-file`; CLI `--admin-token-file`.

**Tests (`wisedb-server/tests/cluster.rs` 8, `auth.rs`, `wisedb-lang` +1):** 4th node join (follower se shuru, redirect), data chaaron nodes mein identical; admin commands (token ke bina/galat token mana, `#` ke bina addr mana, add, drop, hata hua node band karke baaki par writes); do ek-saath add; peer port par client cert ke bina / galat CA ke cert se connect fail; client port par Raft/admin RPC `Unimplemented`.

**Mutations (confirmed applied):** mTLS server `client_auth_optional(true)` -> `peer_port_demands_a_client_certificate` fail; admin check `if false` -> admin test fail; membership list pehle se compute (lost update) -> `two_simultaneous...` fail (4 of 5 voters).

**Galtiyan pakdi:** (1) pehle version mein `add_learner` aur `change_membership` alag lock mein the aur voters ki list pehle padhi jaati thi: do ek-saath join ek dusre ko mita dete the (test ne pakda), fix = incremental `AddVoterIds`. (2) test helper `exec` "raft" shabd wale error par retry karta tha, isliye error ka matn badla (admin errors ab saaf code ke saath).

**Nahi kiya:** `AddLearner` ke baad node ka apna address alag advertise karna; per-user auth/roles aur token rotation (agle din).
