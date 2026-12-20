# Day 26: Tunable consistency

**Banaya:** `RaftNode::read_barrier()` (openraft `ensure_linearizable(ReadIndex)`); `ClusterBackend` ka read path: level na diya ya STRONG -> leader + barrier, EVENTUAL -> kisi bhi node par local. Default ab STRONG.

**Tests (wisedb-raft/tests/cluster.rs, +2):**
- `strong_read_barrier_leader_ok_follower_redirected`: leader par barrier ke baad sab rows dikhti hain; follower par `NotLeader` jisme leader ka id.
- `partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong`: test network mein `isolated` set (partition) jodi. Purana leader kata, baaki do ne naya leader chuna aur 5 rows likhi. Naya leader barrier ke baad 15 rows dekhta hai; kata hua purana node EVENTUAL se 10 (stale) dikhata hai; uska STRONG barrier error deta hai.

**Mutation (confirmed laaga):** `read_barrier` ko hamesha `Ok` banaya -> dono naye tests fail. File backup se wapas.

**Agle din (27):** end-to-end aur chaos tests.
