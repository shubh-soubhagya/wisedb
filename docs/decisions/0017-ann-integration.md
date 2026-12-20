# 0017: ANN integration

1. **`ModelTxn` wrapper**, `Txn` mein hook nahi: txn crate vectors se bekhabar rehta hai (API freeze bhi bachti hai).
2. **Commit ke baad apply**, per-pk `ts` ke saath: reordering aur rollback dono safe.
3. **Search ko snapshot se verify**: graph sirf candidates deta hai, sach storage batata hai. Cost: `ef` extra `txn.get`.
4. **Lazy rebuild**: pehli search par. Alternative (open par eager) restart ko dheema karta; abhi lazy.
5. **`distance()` f64 -> f32 8-lane**: f64 accumulate se 100k build bahut dheema tha. Chhote exact-integer tests par koi farq nahi.
6. **Checkpoint ko do hisson mein baanta**: clustered 100k par recall > 0.9 (ef=64) **assert**; uniform-random sirf **naap** (worst case). Plan ka "random vectors, ef=64, > 0.9" uniform data par HNSW ke liye sambhav nahi (naap docs/concepts/hnsw.md mein). Threshold chupchaap nahi badla.
7. **Graph persist nahi** (plan ka optional stretch): 188 s ka rebuild bada hai, isliye ye ab ek asli kaam hai, agla improvement.
