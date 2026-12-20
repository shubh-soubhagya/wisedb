# 0018: Hybrid query

1. **Filter abhi sirf `IndexEq` aur `PkIn`**: secondary index se matching set sasta milta hai. Range / AND / OR / row-predicate baad mein (executor ke saath).
2. **Auto threshold 1000** (plan ka): 30k x 16d naap mein crossover ~1000 ke aaspaas aaya, to default rakha.
3. **PreFilter graph nahi banata**: chhote filtered queries par 188 s wala build kabhi nahi chukana padta.
4. **Snapshot-verify wahi** jo Day 19 mein (decision 0017): graph sirf candidates, sach storage.
5. **ef doubling**, k na milne par, poore graph par ruk kar: bahut selective filter par FilteredAnn ka asli kharcha poora traversal hai; Auto isliye PreFilter chunta hai.
6. **`Filter::None` + PreFilter -> FilteredAnn**: "sab rows par exact" brute-force hota; wo `vector_search` ka kaam hai.
7. **`ModelStore::index_lookup_pks`** naya (rows nahi padhta); `find_by_index` ab usi par bana.
