# 0059: IVF-Flat vector index (Day 64)

## Faisla
- **Ek hi machinery, do index.** `engine.rs`: `Engine { Hnsw, Ivf }`. Commit log, delta search, background indexer, checkpoint file,
  epoch, trim, "naya index bana kar badlo" sab wahi (Day 36 / 61 / 62); IVF ki apni koi copy nahi. Farq `Engine` ke methods mein.
- **`ivf.rs`:** `nlist` lists, har ek ka centroid (k-means++ shuruaat, zyada se zyada 25 chakkar, sample `max(100k, 50 * nlist)`,
  khaali cluster sabse bade error wale se bharta hai, cosine par spherical). Seed tay hai: wahi data = wahi index, threads kitne bhi
  hon. List = ids + ek aligned f32 buffer + tombstone bitmap; scan Day 59 ke SIMD kernels se.
- **`nprobe = nlist` theek brute force hai**, distance ke aakhri bit aur barabari ke kram (pk) samet. Isliye vectors asli roop mein
  rehte hain; cosine ke liye sirf har vector ki lambai alag (4 bytes).
- **Defaults:** `nlist = 4 * sqrt(n)` (1,000 se kam rows par 1), `nprobe` 64 (recall SIFT1M 0.97, DBpedia 50k 0.945). Recall target ho to `nprobe` khud chuna jaata hai: 200 stored
  vectors ke asli top-10 kis number ki list mein hain, bas yahi ginna hai, isliye alag-alag `nprobe` chala kar dekhna nahi padta.
- **DDL:** `{{KW_CREATE_VECTOR_INDEX}} t.col {{KW_IVF}} [ {{KW_NLIST}} n ] [ {{KW_NPROBE}} n ] [ {{KW_RECALL}} percent ]`. Partition column, `M`,
  `ef`, quantization IVF par saaf mana.

## Snapshot ke saath sahi jawab (`ann_search.rs`)
Index taaza commits ka hota hai, transaction kisi bhi waqt ka. Teen tarah ki rows index search se **bahar** rakhi jaati hain aur alag
se snapshot ke vector par jaanchi jaati hain: delta (index mein purani jagah par), apni uncommitted writes, aur snapshot ke **baad** badli
rows (`AnnIndex::changed_after`, aakhri 4,096 badlav yaad). Isse:
- purani jagah wali row `k` ki jagah nahi khaati;
- "`k` mile?" ka faisla sirf index ki rows se hota hai. Kam hon to `nprobe` double, aakhir mein saari lists: kam jawab tabhi jab rows hi kam hon;
- snapshot itna purana ho ki badlav yaad na hon (ya index hi uske baad bana) to storage par exact search. Dheema, par sahi.

## Drift
- Naap (`ModelDb::ivf_metrics`): sabse badi list / average, centroid se average doori (training ke mukable), rows ki badhat.
- **Retrain** (kam se kam 1,000 aur 20% naye vectors ke baad): rows do guna, ya error 1.3 guna, ya imbalance 3 se upar **aur** training
  wale se 1.5 guna. Aakhri shart plan mein nahi thi: kuch data shuru se tedha hota hai, tab har retrain ke baad phir retrain chalta.
- Retrain = HNSW cleanup wala rasta: snapshot se naya index, log se barabari, swap; purana tab tak search aur inserts sambhalta hai.
- Tombstones > 20%: naya index nahi, ek-ek list dobara likhi jaati hai.
- `ModelDb::set_ann_local_split(true)` (shuru mein band): sirf imbalance ho to badi list ko do mein baanto, sabse chhoti ko baaki mein mila do.

## Formats
- Checkpoint file version 4, sirf IVF index ki (naam wahi `<id>.hnsw`). HNSW files ke bytes nahi badle.
- Schema format 7, sirf IVF column ho to. Raft log mein `IndexKind::Ivf` aakhri variant.

## IVF kab, HNSW kab
Do naap, do alag jawab (`docs/vector-research.md` "Day 64"):
- **Sirf index, SIFT1M**, recall@10 0.95, 1 thread: HNSW f32 3760 QPS, sq8 4937, IVF (nlist 4000) 857. HNSW 4-6 guna tez.
- **Poora DB raasta, SIFT 50k** (ek run): IVF ~3900 QPS, HNSW f32 ~3150; 0.99 par ~2700 aur ~1250. HNSW f32 apne saare `ef` candidates
  storage se jaanchta hai, IVF sirf `k`, isliye chhote data par IVF aage. DB ke andar 1M naapa **nahi**: palatne ki jagah pata nahi.

Niyam:
- **HNSW (default):** bade data (lagbhag 1M) par online search, kam p99, ya kam RAM (HNSW sq8 305 bytes/vector, IVF 558).
- **IVF:** index jaldi ya baar-baar banana ho (SIFT1M 33 s vs 177 s), tezi se inserts, ~50k rows tak ki table, ya kabhi-kabhi bilkul exact
  jawab bhi usi index se chahiye (`nprobe = nlist`).
- Data ka roop badalta rahe to IVF ka nuksaan recall mein nahi, **raftaar** mein dikhta hai (aadha data hata hua: QPS 4-5 guna kam),
  jab tak retrain (31 s) na ho.

## Kami
- IVF-PQ (plan ka stretch) nahi bana; IVF par koi quantization nahi, isliye poore f32 vectors RAM mein.
- Expired (TTL) vectors ko list ki safai nahi hataati, sirf retrain.
- 4,096 se zyada vector badlav purana snapshot, ya khud maanga hua `nprobe >= nlist` us par: poori table ka exact scan (dheema).
- Recall target test queries par aksar thoda neeche reh jaata hai (default `nlist`: SIFT1M 0.1-0.6%, DBpedia 50k 1.4% tak, DB mein SIFT 50k par 2.5%; tuning stored vectors par hoti hai).
- `k > 10` aur filter ke liye `nprobe` badhane ke niyam (`sqrt(k/10)`, `1/sqrt(share)`) andaaze hain, naape nahi.
- Partition column nahi. File ka naam `.hnsw` hi hai.
- HNSW raaste mein do purani kamiyan dikhi, badli nahi: delta ki rows beam ki jagah khaati hain, aur purane snapshot par
  `vector_search_ann` ka jawab adhoora ho sakta hai (IVF mein dono theek hain).
