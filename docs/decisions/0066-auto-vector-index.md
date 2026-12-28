# 0066: vector index ka auto-selection

## Faisla
Vector column par `CREATE INDEX` bina type ke aaye to:
1. HNSW + sq8 (rerank x4), agar `do guna rows * (dim + 177)` bytes memory budget ki bachi jagah mein aaye (budget na ho to hamesha).
2. Warna DiskANN.

Type likha ho to wahi banta hai; uska bartav nahi badla.

## Wajah (naap: `docs/vector-research.md`)
| Index | RAM bytes/vector (SIFT 128d / DBpedia 1536d) | Note |
|---|---|---|
| HNSW f32 | 689 / 6321 | |
| HNSW sq8 | 305 / 1718 | recall barabar; DB ke andar recall 0.98 par f32 se thoda tez, unche `ef` par 2-3 guna |
| IVF-Flat | 558 / 6290 | RAM f32 jitni, isliye khud nahi chunte (build 5 guna tez hai) |
| DiskANN | 40 / - | SSD se p99 kai ms; 1536d par naapa nahi |

- **Flat khud nahi:** index aksar khaali table par banta hai aur table baad mein badhti hai. Chhota index waise bhi f32 par
  rehta hai aur bada hone par codes banata hai.
- **Kami:** faisla index banate waqt ki ginti par hai; table bahut badh jaaye to index apne aap nahi badalta.
- **Kami:** DB ke andar chhote `ef` par f32 ka QPS sq8 se zyada tha (ef 20: 3545 vs 1940, recall 0.944 vs 0.982).
- Database ke andar DiskANN ki raftaar aur 1536d par DiskANN naapa nahi.

## EXPLAIN
`index` column: chuna hua type, `ef` / `nprobe`, aur recall target diya ho to wahi. Bina target ke recall ka andaaza nahi dikhate.
