# 0051: HNSW parallel build, `ef` auto-tune, early termination, reorder (Day 60)

## Faisla
- Parallel build `Hnsw::insert_bulk`: `std::thread::scope` + har node ki apni `Mutex` list (rayon nahi, nayi dependency
  nahi). Pehle 512 node seedhe. `threads <= 1` par graph ek-ek insert jaisa hi.
- Parallel linking do hisson mein: pehle har layer ke neighbours dhoondo, phir **layer 0 se upar** jodo. Upar se jodne
  par doosra thread layer 1 par aadhe jude node tak pahunch kar uski khaali layer 0 se shuru karta aur ek hi padosi se
  jud kar reh jaata (review mein mila; test hook se pakda jaata hai). DB ka load 10,000 vectors se upar saare
  cores use karta hai; tab graph har baar thoda alag ban sakta hai (results approximate hi hain).
- `WITH (recall = 1..=100)` (placeholder `{{KW_RECALL}}`, percent): `ef` khud chunta hai. `ef` ke saath nahi de sakte.
- Tune leave-one-out: 200 stored vectors query bante hain; woh node truth, result **aur traversal** teeno se gayab. Sirf
  result se hatana kaafi nahi tha: apne padosiyon tak pull ki tarah le jaata tha aur recall bahut zyada dikhta tha.
- Chuna hua `ef` graph ke saath memory mein rehta hai (schema mein sirf target). Pehle build par tune, phir live rows
  double hon tab dobara. Plan "schema mein rakho" kehta tha: background se schema likhna DDL conflicts banata, aur graph
  restart par waise bhi dobara banta hai.
- `ef` recall@10 par chunta hai. `k > 10` par `Hnsw::ef_for_k`: `tuned * k / 10`, 64 se 4096 ke beech. Bade `k` ka
  target naapa nahi jaata, ye udaar andaaza hai.
- Dobara tune (data double) **indexer thread par nahi**, alag `wisedb-ann-tune` thread par: naapa gaya tune 0.6 s
  (SIFT 200k, 128d), 4-6 s (DBpedia 100k, 1536d), 1.5-14 s (GloVe 200k, target 0.90-0.99). Thread graph ka read lock
  chhote tukdon mein leta hai (ground truth ke 2048 nodes ya ek search) aur har ~2 ms kaam ke baad utna hi sota hai,
  taaki indexer likhta rahe; isliye background tune lamba chalta hai aur tab tak purana `ef` lagta hai. Pehla tune
  (graph banate waqt) seedha usi thread par.
- Schema format version 4 sirf tab jab kisi vector column mein `recall` ho; purana data waise hi padha jaata hai.
- Early termination (`patience`) aur reorder (BFS / RCM) sirf `HnswOptions` / harness flags, default off. Numbers
  `docs/vector-research.md` "Day 60" mein.

## Dhyan dene wali baatein
- Tune ke sawaal stored data se hain: agar asli queries data se bahut alag hon to asli recall target se kam ho sakta hai.
- Target na mile to `ef` 4096 tak badhta hai aur wahi rehta hai; koi warning nahi.
- **Restart par peak RAM zyada:** `load()` saare vectors (`Vec<f32>` + pk) graph banne tak RAM mein rakhta hai; pehle
  ek-ek karke padh kar jodte the. Andaaza (naapa nahi): har vector par lagbhag `dim*4 + 70` bytes extra, yaani 1M x
  128d par ~0.6 GB aur 1M x 1536d par ~6 GB, jo memory budget mein nahi ginta. Theek karna: scan se chunks mein load.
  **Day 61 mein theek (decision 0052).**
