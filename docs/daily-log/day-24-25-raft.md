# Day 24-25: Raft (openraft)

**Banaya:** crate `wisedb-raft` (`types`, `store`, `sm`, `network`, `node`); server mein cluster mode (`cluster.rs`, `transport.rs`, `Raft` RPC, `--id/--peers`); CLI mein leader redirect.
Tayyari: `Datum`/`Op`/`QueryResult` mein serde (Json ko text banakar), `ModelTxn::meta_put/meta_get`, `ModelDb::{dump_data, restore_data}`, `Executor::{execute_atomic, write_meta, db}`.

**Tests:**
- `wisedb-raft/tests/cluster.rs` (6, in-process 3 nodes, channel transport): teeno nodes mein same data; fail hua command kahin kuch nahi badalta aur agla theek chalta hai; follower write mana karta hai aur leader batata hai; leader band -> naya leader -> writes -> purana node wapas aakar catch up; poora cluster restart (data bacha, double-apply nahi); peeche rahe follower ko snapshot (leader ka log purge hona test mein assert hota hai, warna test sirf log-replication dikhata).
- `wisedb-server/tests/cluster.rs` (2, asli gRPC sockets): write redirect, EVENTUAL read har node par, default read follower par mana, transaction ek atomic Command (duplicate par poori rad), transaction ke andar read mana.

**Mutation (dono confirmed laage):** `install_snapshot` ko khaali kiya -> sirf snapshot wala test fail (1). Apply mein ops hata diye -> 5 tests fail.

**Checkpoint (asli binaries, 3 processes, release):** 10,000 writes leader ke through (3m52s = ~43 writes/s, har write 3 nodes par fsync); teeno nodes ka poora data identical (md5 same). Leader (node 1) kill -> node 2 leader bana, writes chalte rahe, node 1 wapas aaya aur catch up (teeno ka hash phir same, nayi rows samet).

**Galti pakdi (meri):** pehla snapshot test pass ho gaya par log purge hi nahi hua tha (sirf ~15 entries, interval 20 + keep 200), to snapshot kabhi bheja hi nahi gaya. Assert jodkar (purged >= 20) test ko sach mein snapshot path par chalaya.

**Design badlav:** plan ka WriteBatch+`ts=log index` nahi, statement replication (decision 0022). Log alag Db directory mein.

**Agle din (26):** tunable consistency (STRONG: leader par linearizable read; EVENTUAL: local), SetConsistency ka asli asar.
