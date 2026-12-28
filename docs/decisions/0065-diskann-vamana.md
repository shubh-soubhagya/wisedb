# 0065: Vamana graph aur DiskANN index (Day 65)

## Faisla
- **Teesra engine, wahi machinery.** `Engine { Hnsw, Ivf, Disk }`: commit log, delta, background indexer, checkpoint, "naya index bana
  kar badlo" sab wahi (Day 36 / 61 / 62 / 64). Alag sirf `src/vamana/`.
- **Graph (Vamana):** `R` 64, `L` 100, `alpha` 1.2, do chakkar (pehla `alpha` 1). `alpha` **squared** L2 par lagta hai, Microsoft ke code
  jaisa. Kram random, entry = medoid. Ulte links `1.3 R` tak badhne dete hain, tab prune. Aakhir mein jis node tak entry se
  raasta nahi bacha use uske paas wale node se jodte hain.
- **Sab metrics L2 mein:** cosine = unit vector; dot = ek extra dimension. Lautaya distance hamesha asli vectors se, usi `distance` se.
- **NSG jaisa roop** (`VamanaParams::nsg`): wahi code, `alpha` 1, ek chakkar, entry medoid. Asli NSG (pehle kNN graph) **nahi** hai.
- **DDL:** `{{KW_CREATE_VECTOR_INDEX}} t.col {{KW_DISKANN}} [ {{KW_M}} r ] [ {{KW_EF}} l ]`. `m` = `R` (2..=512, default 64), `ef` = search
  ki beam `L` (default 64). Partition, quantization aur recall target is par saaf mana.

## Disk file (`<data>/ann/<index id>.<number>.dann`)
- Header 4 KB (magic, version 1, crc), phir node blocks, phir entries + PQ codec + codes (crc).
- Block = 4 KB ka multiple: poora f32 vector + padosi, aakhir mein crc (file number aur block number bhi crc mein, isliye purani file ya
  galat jagah ka block pakda jaata hai).
- **Chhota node:** ek sector mein jitne aa jaayein (SIFT 128d, `R` 64: 5). **Bada node** (1536d f32 = 6 KB): lagataar sectors (8 KB),
  phir bhi **ek** read. Dimension ki koi seema nahi.
- Likhna: `.tmp` -> fsync -> rename -> folder sync; header sabse aakhir mein. File banne ke baad kabhi nahi badalti.
- Kharab / kati / gayab file: khulte waqt -> storage se dobara build; chalte waqt block ka crc galat -> wo query exact scan se, aur
  upkeep file dobara banata hai.

## RAM mein kya
PQ codes (har 4 dimension par 1 byte: SIFT 32), codec, entry, garam nodes (entry se paas wale 1%, zyada se zyada 10,000), tombstone
bitmap, naye vectors ka chhota HNSW. **Iske alawa** database ka pk <-> node naksha, jo teeno engines mein hai aur har vector par RAM leta hai.

## Search
PQ se raasta (beam `L`), har kadam `W` nodes ke blocks padho, unhi blocks ke asli vectors se aakhri kram (rerank ke liye alag read nahi).
Reads ek ke baad ek hain (simple `pread`), isliye bada `W` **kadam** kam karta hai, waqt nahi. Isliye database mein `W` = 1.
SIFT1M, 3 run, `L` 20 / 60 / 160: `W` 1, 2, 4 mein koi bhi lagataar 10% se behtar nahi (OS cache ke saath aur bina), to sabse sada.

## Badlav (FreshDiskANN jaisa, sada)
- Insert: commit log -> RAM wala HNSW (`fresh`). Delete: tombstone. Update: dono.
- **Merge = poora naya build** (StreamingMerge nahi): `fresh` >= max(2000, disk ka 20%), ya 20% se zyada deleted, ya file kharab. Purani file
  tab tak search sambhalti hai.
- 1,000 se kam vectors: disk file nahi, sab RAM mein.
- Nayi `.dann` tab tak apne aap hat jaati hai jab tak koi checkpoint uska naam na likhe; checkpoint dikhne ke baad purani hatti hai. Open par
  bina zikr wali files saaf.
- Snapshot: IVF wala hi raasta (`ann_search.rs`): delta, apni writes aur snapshot ke baad badli rows index se bahar, alag se jaanchi. Kam
  nateeje -> beam double -> aakhir mein exact scan.

## Bada build (shards)
Vectors pehle temporary file mein. Graph `memory` (default 4 GiB) mein na aaye to: k-means shards, har vector do paas wale shards mein,
har shard ka graph `2R/3` se, phir dono lists ka jod `R` par kaata hua. Har shard ka medoid entry hai.

## Formats
- Checkpoint `<id>.hnsw` version 5 (sirf DiskANN): `.dann` ka number, tombstones, `fresh` ka graph. HNSW / IVF files ke bytes wahi.
- Schema format 8, sirf DiskANN column ho to. Raft log mein `IndexKind::DiskAnn` aakhri variant.

## DiskANN kab
SIFT1M (128d, 1M), recall@10 ~0.99, is laptop par:

| index | RAM bytes/vector | p50 (1 thread) | build |
|---|---|---|---|
| HNSW f32 (`M` 16) | 689 | < 1 ms | 162 s |
| HNSW sq8 | 305 (+ f32 rerank ke liye) | < 1 ms | 162 s |
| DiskANN, blocks OS cache mein | 40 | ~1 ms | 520 s |
| DiskANN, har read SSD se | 40 | ~13 ms | 520 s |

- **HNSW default rahe** jab tak vectors RAM mein aate hain: kai guna tez aur build 3 guna sasta.
- **DiskANN tab** jab graph + vectors RAM mein na aayein, aur milliseconds chalein. Faayda RAM mein hai (~17 guna kam), raftaar mein nahi.
- SSD ka har read is laptop par mehnga hai; tez NVMe par numbers behtar hone chahiye, par ye **naapa nahi**.

## Kami
- Search ke dauran graph ka read lock disk reads tak pakda rehta hai: dheemi disk par background indexer ka insert intezaar karega.
- Reads parallel nahi (io_uring / overlapped IO nahi).
- Merge poora rebuild hai: bade data par lamba, aur utni hi khaali disk jagah chahiye.
- `R` 64 ka in-memory build bhi RAM leta hai (4 GiB tak); seema DDL / config mein nahi.
- `prefilter_threshold_disk` aur merge ki seemayein andaaze hain, naapi nahi.
- 10M+ data naapa nahi (disk mein jagah nahi).
