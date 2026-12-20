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

## Naap 1: chhota graph (3000 vectors, 32d, ef=64, release)
L2 recall@10 0.998, Cosine 0.994, Dot 0.996.

## Naap 2: recall data par nirbhar hai (20k x 128d, L2, `ef_construction=200`, release)
| Data | M | ef=64 | ef=128 | ef=256 | ef=512 | search @ ef=64 |
|---|---|---|---|---|---|---|
| uniform-random | 16 | 0.578 | 0.738 | 0.898 | 0.972 | 0.42 ms |
| uniform-random | 32 | 0.810 | 0.938 | 0.988 | 1.000 | 0.73 ms |
| clustered (100 kendra) | 16 | 1.000 | 1.000 | 1.000 | 1.000 | 0.11 ms |
| clustered (100 kendra) | 32 | 1.000 | 1.000 | 1.000 | 1.000 | 0.12 ms |

**Sabak:** uniform-random high-dimensional data mein sabhi points lagbhag barabar door hote hain, graph ko raasta dikhane wala structure nahi milta. Ye HNSW ka sabse mushkil data hai. Asli embeddings (text/image) mein clusters hote hain, wahan `ef=64` kaafi hai. Plan ka "100k *random* vectors par recall > 0.9 at ef=64" uniform-random par haasil nahi hota; isliye checkpoint clustered data par hai aur uniform ko worst-case record ki tarah naapa gaya.

## Naap 3: 100k x 128d, poora stack (storage + ModelTxn, release)
| Data | ef | recall@10 | ANN search | exact search | graph build (storage se) |
|---|---|---|---|---|---|
| clustered | 64 | **0.970** | 1.6 ms | 272 ms | 57 s |
| uniform-random | 512 | 0.82 | 12 ms | 254 ms | 188 s |

(Uniform-random par ef=64 par recall ~0.3 aaya, pehle f64 distance ke saath; build 386 s tha.)
ANN search ke 1.6 ms mein graph beam + har candidate ka snapshot-verify (`txn.get`) shaamil hai.
