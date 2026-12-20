# HNSW (approximate nearest neighbour)

**Problem:** brute-force O(n * dim) hai (Day 17: 10k x 128d ~28 ms). Lakhon vectors par bahut dheema. HNSW ek graph banata hai jisme "nazdeek ke nazdeek" chalte hue jaldi nateeje milte hain; thodi accuracy (recall) kurbaan.

## Idea
- Har vector ek **node**. Node ko random **level** milta hai: `floor(-ln(u) / ln(M))`. Zyada layers wale bahut kam hote hain (skiplist jaisa idea).
- Upar ki layers mein kam nodes, lambe chhalaang; layer 0 mein sab nodes, chhote qadam.
- **Search:** entry point se upar ki layers par *greedy* (jab tak koi nazdeek neighbour mile), phir layer 0 par `ef` chaudai ka **beam** (min-heap candidates + max-heap results), top-`k`.
- **Insert:** wahi descent; jahan naya node hona hai wahan beam search (`ef_construction`), phir `M` neighbours chuno aur **dono taraf** link banao.
- **Neighbour heuristic:** candidate tabhi lo jab wo query ke, pehle chune hue sabhi se zyada nazdeek ho. Isse neighbours alag-alag disha mein rehte hain, cluster ke bahar ka raasta bachta hai. Jagah bache to hataye hue bhar do.
- **Degree limit:** layer 0 par `2M`, baaki par `M`. Limit paar ho to us node ki list heuristic se chhoti.

## Is implementation ke faisle
- Pure algorithm: `u64` ids, memory mein, storage se bekhabar (`hnsw.rs`). Storage se jodna Day 19.
- **Soft delete:** node graph mein rehta hai (raaste ke liye), nateejon se bahar. Update = purana soft-delete + naya insert.
- **Filter closure:** sirf wahi nodes nateeje mein ginte hain jo filter maanen, par traverse sab hote hain (Day 20 hybrid query ke liye).
- **Seeded RNG** (splitmix64): same seed + same inserts = same graph.
- `FlatIndex`: exact search, recall ka ground truth.
- `&mut self` insert, `&self` search: locking upar ki layer ka kaam.

## Dials
| Dial | Bada karne par |
|---|---|
| `M` | recall badhta hai, memory aur insert time badhte hain |
| `ef_construction` | behtar graph, dheemi insert |
| `ef` (search) | recall badhta hai, search dheemi |

## Naap (3000 vectors, 32d, ef=64, 50 queries, release)
L2 recall@10 0.998, Cosine 0.994, Dot 0.996. 100k x 128d ka checkpoint Day 19 mein.
