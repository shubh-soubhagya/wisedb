# 0067: async indexer inserts ka plan saath mein banata hai (Phase P, Kaam D)

## Samasya
Indexer ek thread par ek-ek vector jodta tha: ~2,000 vec/s par ruk jaata, chahe writers kitne hon (8 writers: 17.7 s lag).

## Faisla
Graph mein 1,000 nodes ke baad, `min(cores, 8)` inserts ka plan (graph search) alag threads par, read lock mein, saath banta
hai. Likhna pehle jaisa ek-ek, usi kram mein. Plan purana hone par:
- Jis padosi ki list plan ke baad badli, uske links **abhi ki list** se dobara chunte hain (warna saathi ka link mit jaata).
- Level pehle se wahi nikalte hain jo ek-ek daalne par milta.

## Kyun ye
- `insert_bulk` (Day 60 ka parallel build) quantized graph par nahi chalta aur write lock ke andar search rokta.
- Ye f32 aur quantized dono par chalta hai aur search sirf likhte waqt rukti hai (pehle jaisa).

## Naap (SIFT 100k, 128d, HNSW f32, Ryzen 5 5500U; purana/naya baari-baari, median of 3)

| writers | searchable vec/s | aakhri commit ke baad lag | recall@10 |
|---|---|---|---|
| 1 | 1995 -> 3750 (1.9x) | 0.65 -> 0.28 s | 0.9935 -> 0.9930 |
| 4 | 2118 -> 3964 (1.9x) | 0.74 -> 0.29 s | 0.9930 -> 0.9930 |
| 8 | 2302 -> 4024 (1.7x) | 17.7 -> 0.50 s | 0.9925 -> 0.9935 |

## Kami / naapa nahi
- Ek hi plan batch ke vectors aapas mein nahi judte (zyada se zyada 7).
- Ingest ke dauran search latency (ab indexer 8 threads tak leta hai), sq8 / pq ki raftaar, 768d / 1536d, DiskANN ka delta: naapa nahi.
- Saath wala graph ek-ek wale jaisa bit-ba-bit nahi.
