# ANN integration: HNSW + transactions + storage

> **Day 62 se:** quantization wale index mein graph ke paas f32 vectors nahi, sirf codes hote hain. Kram hamesha storage ke asli vectors se banta hai (rerank). Dekho [decision 0053](../decisions/0053-vector-quantization.md).
>
> **Day 61 se:** graph disk par bhi checkpoint hota hai, restart par wahi file + index log. Dekho [decision 0052](../decisions/0052-hnsw-persistence-cleanup.md). Neeche "restart par vectors se banta hai" ab sirf fallback hai.
>
> **Day 36 se:** graph commit par nahi, background indexer se banta hai, aur search abhi-na-lagi entries bhi padhti hai. Dekho [decision 0030](../decisions/0030-async-ann-indexing.md). Neeche "commit ke baad apply" wali baat purani hai.

**Source of truth = storage.** Vectors `06 index_id enc(pk)` keys mein hain. HNSW graph sirf memory ka cache hai, kabhi bhi vectors se dobara ban sakta hai.

## Kaun kya
- `ModelDb`: `TxnManager` + registry (`index_id -> RwLock<AnnIndex>`).
- `ModelTxn`: ek transaction; vector wali table ke writes isi ke zariye (ye `pending` badlav jama karta hai).
- `AnnIndex`: `Hnsw` + `pk bytes <-> node id` naksha + har pk ka "aakhri lagaya hua commit_ts".

## Write path
1. `ModelTxn::upsert_row` -> `ModelStore` row + vector key likhta hai; `pending` mein (pk, vector/None) jodta hai.
2. `commit()`: pehle `Txn::commit`; **safal hone par hi** graph mein lagta hai. Rollback / conflict par graph ko kuch nahi.
3. Do commits ka apply kram, commit kram se alag ho sakta hai: purana op naye ko nahi kuchal sakta (`ts` check). Delete bhi ts ke saath yaad rehta hai (tombstone entry).

## Rebuild
Graph pehli ANN search par (ya restart ke baad) storage ke vectors se banta hai. Banate waqt registry ka write lock rehta hai, to commit ke apply ruk jaate hain: jo commit snapshot mein hai wo snapshot se aata hai, baad ka baad mein lagta hai. Crash par graph ka kuch nahi bigadta, kyunki wo kabhi source of truth nahi tha.

## Search (snapshot par sahi)
Graph se `max(ef, k)` candidates + is transaction ke apne pending upserts -> har candidate ka vector transaction ke snapshot se dobara padho (apni likhi hui samet) -> distance wahin se -> top-k. Isse snapshot ke baad ke commits nahi dikhte, apni uncommitted inserts dikhti hain, aur rollback hui rows kabhi nahi.

## Seema
- Snapshot ke **baad** delete/update hui row graph se nikal chuki ho to purane snapshot ko wo nahi milegi (recall kam). Exact `vector_search` hamesha poora hai.
- Commit aur graph-apply ke beech ek chhoti khidki hoti hai.
- Vector table par `ModelStore` seedha chalaoge to graph alag ho jayega (`drop_ann_indexes` se theek).
- Build bada hai (100k x 128d: 57 s clustered, 188 s uniform); abhi search ke saath hi pehli baar banta hai.
