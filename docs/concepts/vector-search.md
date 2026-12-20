# Vector search (brute force)

## Storage
Relational table ke `ColType::Vector { dim }` column ko `vector_cols` mein `VectorColDef { col, dim, metric, index_id }` se vector column banao. `create_table` har vector column ko `index_id` deta hai. Row likhne par (usi transaction mein) vector alag key space mein jaata hai: `06 index_id enc(pk)` -> f32 little-endian bytes. Row mein vector bhi rehta hai; alag key space isliye ki search ko poori rows decode na karni pade.

Upsert purana vector hataata hai (naya `Null` ho to search se bahar), delete bhi. `NaN`/infinity vector likhne par `TypeMismatch`: ek NaN poori distance ordering bigaad deta hai.

## Distance (chhota = nazdeek)
| Metric | Formula |
|---|---|
| L2 | sqrt(sum (a-b)^2) |
| Cosine | 1 - cos(a, b); zero vector ho to 1.0 |
| Dot | -dot(a, b) (bada dot = zyada milta-julta) |
Accumulation f32 mein, 8 lanes mein bantke (SIMD-friendly). Pehle f64 tha: HNSW build ke liye bahut dheema nikla (Day 19). Cosine ka cos [-1, 1] mein clamp hota hai.

## Top-k
`vector_search` saare vectors scan karta hai aur size-k **max-heap** rakhta hai (sabse door wala upar): naya candidate tabhi aata hai jab usse behtar ho. Memory O(k), time O(n * dim). Barabari par primary key ka order (deterministic). Naive "sab sort karo" se proptest mein mel khaya.

## Kab kaafi, kab nahi
Napa hua: 10,000 vectors x 128 dim, top-10: ~28 ms (release, laptop). Isliye kuch hazaar vectors tak brute-force theek hai; lakhon par HNSW (approximate, graph) chahiye. Brute-force hamesha **exact** hai, to HNSW ki recall naapne ka ground truth bhi yahi hoga.
