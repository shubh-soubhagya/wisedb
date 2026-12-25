# 0051: HNSW parallel build, `ef` auto-tune, early termination, reorder (Day 60)

## Faisla
- Parallel build `Hnsw::insert_bulk`: `std::thread::scope` + har node ki apni `Mutex` list (rayon nahi, nayi dependency
  nahi). Pehle 512 node seedhe. `threads <= 1` par graph ek-ek insert jaisa hi. DB ka load 10,000 vectors se upar saare
  cores use karta hai; tab graph har baar thoda alag ban sakta hai (results approximate hi hain).
- `WITH (recall = 1..=100)` (placeholder `{{KW_RECALL}}`, percent): `ef` khud chunta hai. `ef` ke saath nahi de sakte.
- Tune leave-one-out: 200 stored vectors query bante hain; woh node truth, result **aur traversal** teeno se gayab. Sirf
  result se hatana kaafi nahi tha: apne padosiyon tak pull ki tarah le jaata tha aur recall bahut zyada dikhta tha.
- Chuna hua `ef` graph ke saath memory mein rehta hai (schema mein sirf target). Pehle build par tune, phir live rows
  double hon tab dobara. Plan "schema mein rakho" kehta tha: background se schema likhna DDL conflicts banata, aur graph
  restart par waise bhi dobara banta hai.
- Schema format version 4 sirf tab jab kisi vector column mein `recall` ho; purana data waise hi padha jaata hai.
- Early termination (`patience`) aur reorder (BFS / RCM) sirf `HnswOptions` / harness flags, default off. Numbers
  `docs/vector-research.md` "Day 60" mein.

## Dhyan dene wali baatein
- Tune ke sawaal stored data se hain: agar asli queries data se bahut alag hon to asli recall target se kam ho sakta hai.
- Target na mile to `ef` 4096 tak badhta hai aur wahi rehta hai; koi warning nahi.
- Bulk build ke waqt vectors thodi der do jagah rehte hain (input list + graph).
