# 0030: Async HNSW indexing

Day 36 (`docs/plan/master-plan.md`). [0017](0017-ann-integration.md) ka "commit ke baad graph apply" wala hissa isse badalta hai.

## Do bugs
1. `ModelTxn::commit`: storage commit ke **baad** `db.apply(..)?` tha. Apply fail hota to data durable hota aur caller ko `Err` milta. Ye latent tha: NaN aur galat dim pehle hi ruk jaate hain, maine public API se trigger nahi kar paya.
2. Commit aur graph apply ke beech doosre session ko row dikhti thi par ANN search mein nahi. Purane code mein window bada karke (temporary sleep) probe test se confirm kiya: `0` nateeje, `1` chahiye tha.

## Faisla
- **Index log**: `0xF1 ++ index_id ++ commit_ts ++ enc(pk) -> vector | tombstone`, data ke saath usi batch (usi WAL record) mein. Ts commit ke andar hi pata chalta hai, isliye txn layer mein `Txn::append_log(prefix, suffix, value)` aaya. Naya key space hai, koi purana format nahi badla: purane data dir mein log nahi, graph pehle ki tarah vectors se banta hai.
- `commit()` = log likho, (backpressure), `txn.commit()`. Uske baad sirf infallible hisaab aur indexer ko jagana.
- **Ek indexer thread** (plan mein "per index" tha): queue se index leta hai, 256 entries ka batch, round-robin. Thread kam, shutdown seedha (`ModelDb::drop` join karta hai, isliye data dir turant dobara khulta hai).
- **Lock**: per-node lock / RCU **nahi** kiya. Graph ka ek `RwLock`, par indexer har entry ke liye alag leta-chhodta hai. Sasta aur HNSW code jaisa tha waisa.
- **Search**: graph (indexed_ts tak) + `(indexed_ts, read_ts]` ki log entries brute force + apni pending writes; phir sab snapshot se verify. Hybrid ke dono raste delta padhte hain, filter ke saath.
- **Backpressure**: backlog > `--ann-max-delta` (default 1000) ho to vector commit indexer ka intezaar karta hai (max 200 ms, fail kabhi nahi). Pehle 5000 rakha tha: delta scan ~14 ms per search (~3 us per entry), isliye ghataya.
- **Log safai**: plan mein compaction filter tha; storage mein aisa hook nahi, isliye indexer lag chuki entries ko har 1024 ke baad normal delete karta hai. Jis index ka graph nahi bana, uska log bhi trim hota hai.
- `indexed_ts` disk par **nahi**: graph memory mein hai, restart par vectors se poora banta hai. Graph checkpoint (Day 61) ke saath persist hoga.

## Keemat / seema
- Har vector write ka ek extra log put aur baad mein ek delete (write amplification).
- Ingest ki raftaar ab bhi graph insert se bandhi hai (backpressure), kyunki insert ek hi thread par serial hai.
- Ingest ke turant baad search dheemi (LSM mein zyada data); full compaction ke baad wapas. Dekho benchmark.
- Kabhi-kabhi ek search graph lock par ~200 ms ruki (kai runs mein se kuch). Instrumented runs mein lamba hold nahi mila (dekha gaya max wait 41 ms); **wajah pata nahi**. Plan ka "koi search 50 ms+ na ruke" isliye pakka nahi.
- Drop ki hui table ki max ~1024 log entries pade reh sakti hain.
- Index build ke dauran baaki indexes ki indexing bhi rukti hai (ek thread).
- Purane snapshot wali recall seema (0017) waisi hi.
