# Vector research

Phase G ke har din ke experiments. Saare numbers `vecbench` ki CSV se (`docs/vector-results/`), tables
`scripts/vecbench/table.py` se.

## Machine

- CPU: AMD Ryzen 5 5500U (6 cores / 12 threads, AVX2 + FMA; AVX-512 nahi). RAM 15.3 GB. Windows 11.
- rustc 1.100.1, `x86_64-pc-windows-msvc`, `--release`, RUSTFLAGS khaali (koi `target-cpu=native` nahi).
- Power plan "Balanced", charger laga hua, turbo default. **Ye laptop benchmark ke dauran khaali nahi tha** (Discord,
  editor, antivirus, aur ek doosra agent compile kar raha tha), isliye absolute QPS / p99 mein noise hai. Ek hi table ke
  A/B numbers saath-saath liye gaye hain; alag din ke absolute numbers ko seedha mat milao.

## Datasets

Repo ke bahar (`C:\Users\hp\wisedb-datasets`), kabhi commit nahi. `scripts/vecbench/download.ps1` download + checksum
karta hai, `scripts/vecbench/convert.py` `.fvecs` / `.ivecs` banata hai.

| Naam | Source | Size (bytes) | SHA-256 |
|---|---|---|---|
| SIFT1M (1M x 128d, L2, 10k queries) | http://ann-benchmarks.com/sift-128-euclidean.hdf5 | 525128288 | `DD6F0A6ED6B7EBB8934680F861A33ED01FF33991EAEE4FD60914D854A0CA5984` |
| GloVe-100 (1.18M x 100d, angular, 10k) | http://ann-benchmarks.com/glove-100-angular.hdf5 | 485413888 | `544AF1D5E84E112CD4749571DCFD8CA109818A572F850AF75A3A09E093A953C4` |
| DBpedia OpenAI ada-002 (100k x 1536d, cosine, 973) train | huggingface.co/datasets/trengrj/ann-datasets @ 3f080e8 | 615770256 | `8EEC558533B2D059C64C3B296AFD4BBA8DC516FEA4C69CC859E6A0146912AB04` |
| DBpedia queries + neighbors | same | 6574954 | `3D33F662DA5A504013A0D832F08216AB9570D66E117C5B3EA6EB759E4D8666C8` |

768d set nahi liya: ann-benchmarks format mein mila `cohere-768-angular.hdf5` 3.08 GB ka tha (2 GB se upar). DBpedia ka
ground truth maine brute force se banaya; file ke apne `neighbors` se top-10 overlap 1.0 nikla.

## Kaise chalayein

```
cargo build --release -p wisedb-vecbench
python -I scripts/vecbench/convert.py hdf5 <file.hdf5> <datasets>/sift1m/vecs
powershell -File scripts/vecbench/baseline.ps1 -Exe target/release/vecbench.exe -Data <datasets> -Out <results>
python -I scripts/vecbench/faiss_ref.py <datasets>/sift1m/vecs l2 <results>/sift1m/faiss_M16_efc200.csv
```

## Day 58 baseline

**Setup:** `M=16`, `ef_construction=200`, k=10, ek thread ki build (purana code), QPS 3 run ka median. recall@100 ke liye
`ef = max(ef, 100)`, isliye `ef <= 80` par wo column ek hi value dikhata hai. Flat sirf 100 queries par.

**FAISS reference** (`IndexHNSWFlat`, faiss-cpu 1.16.1, wahi M / efC): build 12 threads par, search 1 thread, Python se
ek-ek query (thoda overhead). Sirf tulna.

### SIFT1M

| ef | recall1 | recall10 | recall100 | qps_1t | qps_mt | p50_us | p99_us | dist_per_query |
|---|---|---|---|---|---|---|---|---|
| 10 | 0.8136 | 0.7408 | 0.9341 | 3471 | 12110 | 254.8 | 729.6 | 443 |
| 20 | 0.9058 | 0.8578 | 0.9341 | 3053 | 12525 | 322.9 | 535.2 | 633 |
| 40 | 0.9564 | 0.9368 | 0.9341 | 1076 | 8579 | 748.8 | 3382.5 | 982 |
| 80 | 0.9809 | 0.9782 | 0.9341 | 938 | 6144 | 1049.1 | 1957.7 | 1629 |
| 160 | 0.9907 | 0.9939 | 0.9697 | 476 | 3387 | 1974.6 | 4257.1 | 2796 |
| 320 | 0.9924 | 0.9984 | 0.9926 | 147 | 1792 | 5556.3 | 28750.6 | 4836 |
| 640 | 0.9925 | 0.9992 | 0.9985 | 180 | 1082 | 5257.8 | 14314.3 | 8329 |

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| wisedb | 1030 | 563 | 7713 | 3927 | 1957.7 | 733 | 2493.0 |
| faiss | 3611 | 1530 | n/a | n/a | n/a | n/a | 195.9 |

Flat (exact): recall@10 1.0000, 6 QPS (1 thread), 53 QPS (12), p99 246598.6 us.

![sift1m](vector-results/day58/sift1m.svg)

### GloVe-100

| ef | recall1 | recall10 | recall100 | qps_1t | qps_mt | p50_us | p99_us | dist_per_query |
|---|---|---|---|---|---|---|---|---|
| 10 | 0.5390 | 0.4864 | 0.6947 | 3151 | 13814 | 300.8 | 579.6 | 529 |
| 20 | 0.6537 | 0.6047 | 0.6947 | 2325 | 11457 | 406.7 | 785.1 | 787 |
| 40 | 0.7494 | 0.7084 | 0.6947 | 1452 | 9158 | 656.6 | 1232.6 | 1232 |
| 80 | 0.8261 | 0.7915 | 0.6947 | 844 | 5906 | 1162.2 | 1978.3 | 2027 |
| 160 | 0.8794 | 0.8526 | 0.7537 | 514 | 3772 | 1952.9 | 2976.4 | 3478 |
| 320 | 0.9240 | 0.9004 | 0.8257 | 290 | 2133 | 3499.5 | 5021.5 | 6167 |
| 640 | 0.9528 | 0.9370 | 0.8840 | 160 | 1162 | 6362.1 | 8809.6 | 11169 |

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| wisedb | n/a | n/a | n/a | n/a | n/a | 621 | 3879.3 |
| faiss | n/a | n/a | n/a | n/a | n/a | n/a | 293.0 |

Flat (exact): recall@10 1.0000, 5 QPS (1 thread), 18 QPS (12), p99 348334.5 us.

![glove100](vector-results/day58/glove100.svg)

### DBpedia 100k (1536d)

| ef | recall1 | recall10 | recall100 | qps_1t | qps_mt | p50_us | p99_us | dist_per_query |
|---|---|---|---|---|---|---|---|---|
| 10 | 0.8335 | 0.8240 | 0.9550 | 1995 | 8862 | 481.5 | 873.9 | 390 |
| 20 | 0.9034 | 0.9151 | 0.9550 | 1311 | 5674 | 736.9 | 1213.8 | 556 |
| 40 | 0.9476 | 0.9567 | 0.9550 | 943 | 3955 | 1055.8 | 1572.8 | 856 |
| 80 | 0.9681 | 0.9774 | 0.9550 | 576 | 2241 | 1737.5 | 2471.8 | 1387 |
| 160 | 0.9825 | 0.9888 | 0.9764 | 339 | 1111 | 2972.3 | 4453.0 | 2323 |
| 320 | 0.9908 | 0.9952 | 0.9917 | 194 | 676 | 5169.7 | 7529.8 | 3985 |
| 640 | 0.9938 | 0.9970 | 0.9971 | 111 | 368 | 9197.2 | 13209.7 | 6936 |

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| wisedb | 994 | 305 | 4192 | 1012 | 1572.8 | 6365 | 488.1 |
| faiss | 1703 | 645 | n/a | n/a | n/a | n/a | 125.8 |

Flat (exact): recall@10 1.0000, 13 QPS (1 thread), 30 QPS (12), p99 88811.3 us.

![dbpedia100k](vector-results/day58/dbpedia100k.svg)

**Kya dikha:**
- Build sabse bada dard: SIFT1M 2493 s, GloVe 3879 s (FAISS 12 threads par 196 s / 293 s). GloVe ki build ke dauran isi
  machine par `cargo test --workspace` bhi chala, to wo number upar ki taraf jhuka hua hai.
- FAISS ek thread par isi recall par SIFT1M mein ~3x, DBpedia mein ~2x tez: Day 59 ka target.
- GloVe par `M=16` se recall 0.95 tak pahunchta hi nahi (ef=640 par 0.937): Day 60 mein bade `M` se dekhna hai.
- SIFT1M `ef=320` ka p99 (28 ms) aur `ef=40` (3.4 ms > `ef=80`) machine noise lagte hain; un do points par bharosa kam.

## Day 59: low-level speed (memory layout, SIMD, visited list, prefetch)

**Hypothesis:** graph badle bina, memory layout + SIMD + prefetch se same recall par QPS kaafi badhega.

**Setup aur ye numbers kis par hain:** ablation **subsets** par hai: SIFT ke pehle 200k (L2, 2000 queries) aur DBpedia ke
pehle 50k (1536d cosine, 973 queries), ground truth brute force se. Graph **ek baar** banta hai aur har config sirf layout /
flags badal kar usi par naapa jaata hai (`Hnsw::relayout`), 3 runs mein configs baari-baari (seedha, ulta, ...). Isliye
build time column mein sab ki ek hi value hai (base graph ka), aur recall sab mein same. Poore dataset ka before/after Day 60
section mein hai.

Ek pehli koshish (har config ka apna build, ek ke baad ek) **phenk di**: usi waqt doosra agent compile kar raha tha aur
numbers aapas mein nahi milte the.

Seema: relayout se bana "legacy" nested layout lagataar allocate hota hai (asli purane graph ke bikhre `Vec` se behtar
locality), to flat layout ka fayda yahan kam dikh sakta hai.

`legacy` = saare flags band, `legacy+X` = sirf X, `all` = default flags, `all-X` = X hata kar.

### SIFT 200k (128d, L2)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| all | 6289 | 3851 | 30270 | 15226 | 286.1 | 689 | 111.9 |
| all+sorted | 7086 | 3795 | 26530 | 17324 | 269.9 | 689 | 111.9 |
| all-prefetch | 4749 | 2862 | 26099 | 12235 | 417.6 | 689 | 111.9 |
| legacy | 2924 | 1569 | 18464 | 12540 | 558.9 | 757 | 111.9 |
| legacy+links | 3055 | 1618 | 17686 | 9547 | 599.9 | 713 | 111.9 |
| legacy+pool | 2620 | 1474 | 14716 | 9638 | 674.2 | 757 | 111.9 |
| legacy+prefetch | 3949 | 2205 | 18981 | 11090 | 514.7 | 757 | 111.9 |
| legacy+simd | 3273 | 1764 | 17651 | 12002 | 650.5 | 757 | 111.9 |
| legacy+sorted | 2870 | 1577 | 21296 | 11305 | 664.8 | 757 | 111.9 |
| legacy+vec | 3894 | 2141 | 23723 | 11570 | 515.0 | 733 | 111.9 |

![sift200k](vector-results/day59/sift200k.svg)

### DBpedia 50k (1536d, cosine)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| all | 1686 | 806 | 5950 | 2335 | 1074.3 | 6321 | 179.9 |
| all+f16 | 980 | 343 | 4953 | 1780 | 2011.0 | 3249 | 179.9 |
| all+sorted | 1663 | 809 | 5869 | 2343 | 1066.4 | 6321 | 179.9 |
| all-norm | 1141 | 546 | 5543 | 2196 | 1561.8 | 6321 | 179.9 |
| all-prefetch | 1548 | 719 | 5795 | 2319 | 1146.9 | 6321 | 179.9 |
| legacy | 1013 | 415 | 4546 | 2127 | 1847.4 | 6389 | 179.9 |
| legacy+links | 1042 | 428 | 5056 | 2192 | 1650.5 | 6345 | 179.9 |
| legacy+norm | 1223 | 503 | 5376 | 2202 | 1470.2 | 6389 | 179.9 |
| legacy+pool | 1034 | 421 | 4700 | 2170 | 1799.5 | 6389 | 179.9 |
| legacy+prefetch | 1090 | 454 | 5009 | 2177 | 1616.1 | 6389 | 179.9 |
| legacy+simd | 1072 | 443 | 4605 | 2133 | 1671.9 | 6389 | 179.9 |
| legacy+sorted | 990 | 424 | 4586 | 2148 | 1884.5 | 6389 | 179.9 |
| legacy+vec | 1097 | 463 | 5004 | 2187 | 1769.2 | 6365 | 179.9 |

![dbpedia50k](vector-results/day59/dbpedia50k.svg)

### Visited pool aur sorted queue: alag se 5 runs (SIFT 200k, sab flags ke saath)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| all | 7363 | 3899 | 26575 | 17915 | 254.8 | 689 | 112.0 |
| all+sorted | 7097 | 3967 | 23070 | 16566 | 267.9 | 689 | 112.0 |
| all+sorted-pool | 7178 | 3928 | 32408 | 19276 | 258.7 | 689 | 112.0 |
| all-pool | 7233 | 3891 | 25233 | 16727 | 279.2 | 689 | 112.0 |

**Faisla:**

| Change | Akela (recall 0.95, 1 thread) SIFT / DBpedia | Faisla |
|---|---|---|
| Flat aligned vectors | +33% / +8% | **default** |
| Flat layer-0 links | +4% / +3% | default (fayda chhota; 44 bytes/vec bachata hai, aur neighbour-list prefetch isi par chalta hai) |
| Visited pool (u16 epoch) | -10% / +2% | default: sab ke saath 1 thread par barabar (2% ke andar), 12 threads par chhote ef par behtar, aur search mein sirf jawab ka allocation (test). Akela u16 array bitset se 16 guna bada hai, isliye cache mein bhaari |
| SIMD AVX2+FMA | +12% / +6% | **default** |
| Cosine normalize + dot | n/a / +21%; SIMD ke saath +48% (`all` vs `all-norm`) | **default** |
| Prefetch | +35% / +8%; sab ke saath +32% / +9% | **default** |
| Sorted small-ef queue | -2% / -2%; `all` ke upar +13% pehli baar, 5 runs mein dobara nahi dikha | flag, default band |
| f16 storage (feature `vec-f16`) | - / `all` se -42% QPS, memory 6321 -> 3249 bytes/vec, recall@10 thoda kam (0.985 -> 0.981 ef=80) | flag |
| **Sab saath** | **+115% / +66%** (0.99 par +145% / +94%) | |

**Nahi naapa:** AVX-512 (is CPU par nahi; kernel compile hota hai, chala kabhi nahi) aur NEON (aarch64 target nahi: na
compile, na chalaya). Int8 kernels Day 62 ke saath.

## Day 60: graph quality, tuning aur parallel build

**Hypothesis:** parallel build se build time cores ke hisaab se ghatega; reorder aur early termination se same recall par
QPS badhega; `ef` recall target se khud chuna ja sakta hai.

**Setup:** Ryzen 5 5500U, release. Beech mein PC ek baar band ho gaya (wajah pata nahi, bahut garam tha). Uske pehle:
build-time runs aur zyada tar grid (12 threads). Uske baad: DBpedia grid ke `M32/efc400` aur `M48`, `grid_fixed` aur
saare full-dataset runs (6 threads, below-normal priority, datasets ke beech 2 minute). "all" threads wale QPS columns
in do haalaton ke beech tulna layak **nahi**; 1-thread columns mote taur par hain. Har full-dataset number ek graph par
3 runs (baari-baari) ka median hai.

### Parallel build (SIFT ka 200k **subset**, M=16, efC=200)

| threads | build s | speedup |
|---|---|---|
| 1 | 118.9 | 1x |
| 4 | 37.7 | 3.2x |
| 12 | 17.8 | 6.7x |

Recall@10 teeno mein ek jaisa. Full SIFT1M 6 threads par 189.5 s (Day 58, purana code 1 thread: 2493 s; dono farq saath
hain: kernels bhi tez hain). Ye build-time runs linking fix (neeche) se pehle ke hain.

**Linking fix:** review mein mila ki upar se neeche jodne par aadha juda node doosre threads ko dikhta tha. Ab neeche se
upar. `grid_fixed/` mein do config naye build se: recall@10 har `ef` par purane se 0.0005 ke andar, to baaki grid rakha.

### Poore dataset par before/after (Day 59 ke flags), reorder, early termination

Ek parallel-built graph (M=16, efC=200); `legacy` = Day 59 ke saare flags band.

#### SIFT1M (128d, L2, 10000 queries)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| legacy | 1607 | 738 | 7585 | 3699 | 1351.2 | 757 | 189.5 |
| all | 4794 | 2163 | 18054 | 8226 | 518.3 | 689 | 189.5 |
| all+bfs | 5133 | 2449 | 20581 | 9475 | 471.9 | 689 | 189.5 |
| all+rcm | 5121 | 2477 | 20828 | 9610 | 449.1 | 689 | 189.5 |
| all+patience16 | 4849 | 2286 | 18466 | 8852 | 512.7 | 689 | 189.5 |
| all+patience48 | 4668 | 2120 | 18584 | 8403 | 532.4 | 689 | 189.5 |
| all+sorted | 4788 | 2185 | 18389 | 8484 | 494.2 | 689 | 189.5 |
| all-pool | 4444 | 2097 | 19310 | 9025 | 552.5 | 689 | 189.5 |

![sift1m](vector-results/day60/sift1m.svg)

#### DBpedia 100k (1536d, cosine, 973 queries)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| legacy | 980 | 302 | 4547 | 1390 | 1640.0 | 6389 | 93.0 |
| all | 1939 | 592 | 6083 | 1798 | 874.1 | 6321 | 93.0 |
| all+bfs | 1970 | 602 | 6281 | 1912 | 896.8 | 6321 | 93.0 |
| all+rcm | 1921 | 607 | 6194 | 1891 | 845.0 | 6321 | 93.0 |
| all+patience16 | 2007 | 556 | 6274 | 1712 | 899.7 | 6321 | 93.0 |
| all+patience48 | 2011 | 604 | 6228 | 1817 | 854.6 | 6321 | 93.0 |

![dbpedia100k](vector-results/day60/dbpedia100k.svg)

#### GloVe-100 (1.18M, 100d, angular, 10000 queries)

`M=16` par recall 0.95 aata hi nahi (ef=640 par 0.937), isliye yahan 0.90 / 0.93 par, 1 thread:

| config | QPS@0.90 | QPS@0.93 |
|---|---|---|
| legacy | 279 | 172 |
| all | 733 | 442 |
| all+patience48 | 744 | 459 |
| all+rcm | 860 | 524 |

![glove100](vector-results/day60/glove100.svg)

**Nateeje:**
- Day 59 ka poore data par asar (recall 0.95 / 0.99, 1 thread): SIFT1M **3.0x / 2.9x**, DBpedia **2.0x / 2.0x**, GloVe
  **2.6x** (0.90 aur 0.93 par). Subsets wale 2.15x / 1.66x se zyada.
- **RCM reorder:** SIFT1M +7% (0.95) / +15% (0.99), GloVe +17-19%, DBpedia kuch nahi (±2%; wahan waqt distance
  calculation mein jaata hai). BFS lagbhag RCM jaisa SIFT par. Recall wahi.
- **Early termination:** `patience16` SIFT1M par +1% / +6%, DBpedia par +4% / -6%, `patience48` sab jagah noise ke andar.
  Hypothesis lagbhag galat: **default band**.
- Sorted queue: koi fayda nahi (band hi). `all-pool` SIFT1M par 1 thread 7% dheema, saare threads par 7% tez: pool default hi.
- Prefetch poore dataset par alag se **nahi** naapa (sirf Day 59 subsets).

### Recall target se `ef` (leave-one-out, test queries alag)

| dataset | target | chuna `ef` | asli recall@10 | tune s |
|---|---|---|---|---|
| SIFT1M | 0.9 | 31 | 0.9116 | 3.1 |
| SIFT1M | 0.95 | 54 | 0.9584 | 3.0 |
| SIFT1M | 0.99 | 119 | 0.9892 | 3.5 |
| DBpedia 100k | 0.9 | 25 | 0.9285 | 3.8 |
| DBpedia 100k | 0.95 | 51 | 0.9657 | 4.4 |
| DBpedia 100k | 0.99 | 156 | 0.9885 | 6.1 |
| GloVe-100 | 0.9 | 269 | 0.8894 | 5.3 |
| GloVe-100 | 0.95 | 644 | 0.9374 | 12.7 |
| GloVe-100 | 0.99 | 4096 | 0.9905 | 10.9 |

SIFT1M aur DBpedia par asli recall target se upar ya 0.002 ke andar neeche. GloVe par 0.90 aur 0.95 par ~1% **neeche**, aur 0.99
ke liye `ef` 4096 (upari seema) tak jaata hai (69 QPS): aise data par bada `M` chahiye. `k > 10` ka recall naapa nahi
(sirf ek chhota test). Tune ka waqt yahan 12 threads par ground truth ke saath hai; DB ka background tune 1 thread par
aur ruk-ruk kar chalta hai, isliye usse lamba.

### `M` x `ef_construction` (**subsets**, 2000 ya 973 queries)

#### SIFT 100k (128d)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| M8/efc100 | 8419 | 3998 | 43610 | 17937 | 255.7 | 627 | 3.1 |
| M8/efc200 | 8606 | 4096 | 40366 | 17058 | 260.2 | 627 | 5.0 |
| M8/efc400 | 9187 | 4133 | 33101 | 20237 | 222.3 | 627 | 8.5 |
| M16/efc100 | 9606 | 5019 | 52920 | 24519 | 204.0 | 689 | 4.6 |
| M16/efc200 | 10350 | 5541 | 39276 | 27150 | 231.4 | 689 | 7.4 |
| M16/efc400 | 10411 | 5653 | 48639 | 26349 | 227.0 | 689 | 11.8 |
| M32/efc100 | 8622 | 4593 | 49811 | 28409 | 223.7 | 816 | 8.5 |
| M32/efc200 | 10147 | 5889 | 47263 | 20280 | 233.8 | 816 | 11.6 |
| M32/efc400 | 10389 | 5547 | 51003 | 24376 | 211.7 | 816 | 17.1 |
| M48/efc100 | 8290 | 4858 | 45829 | 18728 | 289.5 | 944 | 14.5 |
| M48/efc200 | 8147 | 4537 | 50416 | 23120 | 286.6 | 944 | 18.0 |
| M48/efc400 | 9076 | 4799 | 42408 | 19511 | 287.5 | 944 | 23.8 |

#### GloVe 100k (100d)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| M8/efc100 | n/a | n/a | n/a | n/a | n/a | 563 | 3.6 |
| M8/efc200 | n/a | n/a | n/a | n/a | n/a | 563 | 5.8 |
| M8/efc400 | n/a | n/a | n/a | n/a | n/a | 563 | 10.3 |
| M16/efc100 | 1172 | n/a | 6226 | n/a | 1564.5 | 625 | 6.5 |
| M16/efc200 | 1271 | n/a | 6259 | n/a | 1598.5 | 625 | 10.0 |
| M16/efc400 | 1303 | n/a | 6593 | n/a | 1590.9 | 625 | 16.6 |
| M32/efc100 | 1506 | 589 | 8329 | 3348 | 1400.6 | 752 | 16.6 |
| M32/efc200 | 1549 | 663 | 6617 | 4018 | 1379.2 | 752 | 21.3 |
| M32/efc400 | 1516 | 673 | 7291 | 3654 | 1435.9 | 752 | 30.4 |
| M48/efc100 | 1535 | 625 | 7200 | 3562 | 1800.4 | 880 | 32.6 |
| M48/efc200 | 1662 | 613 | 9415 | 3832 | 1124.9 | 880 | 38.1 |
| M48/efc400 | 1501 | 701 | 6349 | 2996 | 1351.1 | 880 | 58.4 |

#### DBpedia 50k (1536d)

| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |
|---|---|---|---|---|---|---|---|
| M8/efc100 | 1567 | 432 | 4225 | 984 | 1512.7 | 6260 | 19.0 |
| M8/efc200 | 1595 | 493 | 5022 | 1217 | 1649.6 | 6260 | 30.2 |
| M8/efc400 | 1816 | 676 | 5387 | 1618 | 1487.7 | 6260 | 48.6 |
| M16/efc100 | 1163 | 605 | 4290 | 1467 | 2011.1 | 6321 | 40.6 |
| M16/efc200 | 2042 | 803 | 5791 | 2100 | 994.2 | 6321 | 47.7 |
| M16/efc400 | 1931 | 862 | 6200 | 2603 | 915.8 | 6321 | 53.2 |
| M32/efc100 | 2088 | 643 | 5807 | 1716 | 871.4 | 6448 | 34.8 |
| M32/efc200 | 2140 | 935 | 5759 | 2471 | 901.7 | 6448 | 53.6 |
| M32/efc400 | 2032 | 958 | 6193 | 3001 | 977.8 | 6448 | 83.0 |
| M48/efc100 | 1880 | 704 | 6068 | 2227 | 1102.4 | 6576 | 66.6 |
| M48/efc200 | 1942 | 920 | 6152 | 2854 | 1116.1 | 6576 | 83.7 |
| M48/efc400 | 1639 | 876 | 5786 | 2855 | 1385.0 | 6576 | 116.2 |

(DBpedia `M16/efc100` ka 0.95 wala number padosiyon se bahut alag hai: noise maana.)

**Defaults ka faisla:** `M=16`, `efC=200` hi rehte hain, dimension ke hisaab se alag default **nahi**. SIFT (128d) par
`M=16` aur `M=32` lagbhag barabar (`M16` memory mein sasta), GloVe (100d, lagbhag wahi dimension) par `M>=32` saaf behtar, DBpedia (1536d) par `M16` aur `M32`
paas-paas (0.99 par `M32` +16%). Yaani farq data ki mushkil se hai, dimension se nahi; mushkil data ke liye per-index `m`
(DDL mein pehle se hai). 768d bucket naapa hi nahi.

**Nahi hua:** Gorder, medoid / kai entry points (hypothesis 6), hnswlib se tulna, 1M par poora grid.

## Day 61: graph file se load vs dobara build

**Hypothesis:** graph + vectors ki ek file se restart seconds se kam mein, recall wahi.

**Setup:** `bench_ann_load`, SIFT1M ke pehle 100k (L2, default params), agle 200 vectors queries, truth brute force se. DB ke
andar (transactions + snapshot verify samet), sirf ek hi `ef` (64): QPS curve nahi, kyunki graph wahi rehta hai. Battery par.

| | waqt | recall@10 (ef 64) |
|---|---|---|
| restart, file nahi: poora build | 11.52 s | 0.9935 |
| restart, file se (3 runs) | 0.29 / 0.36 / 0.35 s | 0.9935 |
| checkpoint likhna (67.2 MB) | 0.46 s; us dauran sabse lambi search 3.4 ms | - |
| 30% delete: log lagana + cleanup | 7.75 s; graph 81.8 -> 57.3 MB | 0.9910 -> 0.9935 |

**Faisla:** default. Load build se 32-40x tez, recall barabar. Cleanup ke baad recall kam nahi hua. Bade dataset (1M, 1536d) aur
thande page cache par naapa nahi.

## Day 62: quantization (sq8 / pq / binary) + rerank

**Hypothesis:** codes par raasta aur f32 se rerank: RAM 3-16 guna kam, recall lagbhag wahi, QPS barabar ya behtar.

**Setup:** M=16, efC=200, 6 threads build, charger par. Har dataset par **ek** f32 graph, har quantizer usi ki links par.
1000 queries (DBpedia 973), 3 runs ka median, `scripts/vecbench/quant.ps1`. `xN` = `N * 10` candidates par rerank (x0 = rerank
nahi, graph ka apna kram; beam = saare `ef` candidates). Yahan rerank **RAM wale f32** se hai (sabse tez mumkin); "graph
bytes" mein wo f32 **nahi** gine. DB ka asli raasta (storage se rerank) neeche alag hai. `>=` = sabse chhota beam hi target se
upar. x0 aur x1 ek hi 10 nateeje dete hain, isliye recall@10 barabar.

`pq` = dim/4 bytes, `pq16` / `pq192` = dim/8 bytes.

### SIFT1M (128d, L2)

QPS@0.95 1 thread; bracket = target nahi mila, sabse unchi recall:

| quantizer | graph bytes/vec | train+encode s | x0 | x1 | x2 | x4 | x8 | x16 | xbeam |
|---|---|---|---|---|---|---|---|---|---|
| none | 689 | 0.0 | 3772 | - | - | - | - | - | - |
| sq8 | 305 | 0.5 | 4635 | 4654 | 5041 | 4910 | >=3543 | >=2042 | 4750 |
| pq | 209 | 7.1 | (0.698) | (0.698) | (0.890) | 4168 | >=3919 | >=2119 | 4604 |
| pq16 | 193 | 5.4 | (0.533) | (0.533) | (0.730) | (0.874) | 1364 | >=2463 | 3417 |
| binary | 201 | 0.8 | (0.262) | (0.262) | (0.387) | (0.526) | (0.675) | (0.804) | 699 |

![sift1m](vector-results/day62/sift1m.svg)

### DBpedia 100k (1536d, cosine)

QPS@0.95 1 thread; bracket = target nahi mila, sabse unchi recall:

| quantizer | graph bytes/vec | train+encode s | x0 | x1 | x2 | x4 | x8 | x16 | xbeam |
|---|---|---|---|---|---|---|---|---|---|
| none | 6321 | 0.0 | 1914 | - | - | - | - | - | - |
| sq8 | 1717 | 0.6 | 2621 | 2709 | 2963 | >=2653 | >=1539 | >=900 | 2844 |
| pq | 581 | 33.3 | (0.829) | (0.829) | 1105 | >=1307 | >=921 | >=546 | 1379 |
| pq192 | 389 | 25.2 | (0.671) | (0.671) | (0.861) | 650 | >=1476 | >=895 | 1546 |
| binary | 382 | 0.6 | (0.810) | (0.810) | 2830 | >=4077 | >=2526 | >=1504 | 4239 |

![dbpedia100k](vector-results/day62/dbpedia100k.svg)

### GloVe-100 (1.18M, 100d, cosine)

QPS@0.9 1 thread; bracket = target nahi mila, sabse unchi recall:

| quantizer | graph bytes/vec | train+encode s | x0 | x1 | x2 | x4 | x8 | x16 | xbeam |
|---|---|---|---|---|---|---|---|---|---|
| none | 625 | 0.0 | 766 | - | - | - | - | - | - |
| sq8 | 281 | 0.4 | 653 | 635 | 982 | 999 | 957 | 988 | 915 |
| pq | 206 | 6.3 | (0.506) | (0.506) | (0.669) | (0.797) | (0.875) | 687 | 807 |
| binary | 205 | 0.8 | (0.334) | (0.334) | (0.459) | (0.594) | (0.709) | (0.799) | (0.890) |

![glove100](vector-results/day62/glove100.svg)

GloVe par target 0.90 hai: `M=16` par f32 bhi `ef` 640 tak 0.95 nahi pahunchta (0.940).

### Recall@10, rerank ke saath aur bina (`ef` 160)

| dataset | f32 | sq8 x0 | sq8 x4 | pq x0 | pq x4 | pq beam | binary x0 | binary x4 | binary beam |
|---|---|---|---|---|---|---|---|---|---|
| sift1m | 0.992 | 0.980 | 0.992 | 0.696 | 0.970 | 0.990 | 0.249 | 0.517 | 0.804 |
| dbpedia100k | 0.988 | 0.977 | 0.988 | 0.824 | 0.986 | 0.987 | 0.804 | 0.984 | 0.987 |
| glove100 | 0.856 | 0.833 | 0.855 | 0.485 | 0.743 | 0.828 | 0.333 | 0.583 | 0.753 |

### DB ke andar (`bench_ann_quant`): rerank storage se, f32 RAM mein nahi

100k rows, 1 thread, `ef` sweep ek process mein 3 runs ka median, block cache garam. SIFT 200 queries, DBpedia 100: recall mein
+-0.01 ka shor. "RAM/vec" = poora index: graph + codes + pk naksha. "file" = checkpoint file per vector. Storage mein f32
(`dim * 4` bytes, disk par) har haal mein rehta hai: wahi source of truth hai.

| dataset | quantizer | RAM/vec | file/vec | disk ke f32/vec | build+train+tune s | restart load s | tuned `ef` (0.95) | QPS us `ef` par (recall) | QPS `ef` 160 (recall) |
|---|---|---|---|---|---|---|---|---|---|
| sift1m | none | 817 | 672 | 512 | 7.5 | 0.28 | 33 | 1521 (0.970) | 347 (0.999) |
| sift1m | sq8 | 433 | 288 | 512 | 8.4 | 0.26 | 40 | 2045 (0.980) | 1433 (0.999) |
| sift1m | pq | 339 | 193 | 512 | 10.2 | 0.23 | 40 | 1997 (0.967) | 370 (0.999) |
| sift1m | binary | 329 | 184 | 512 | 16.7 | 0.22 | 182 | 330 (0.938) | 351 (0.929) |
| dbpedia100k | none | 6449 | 6304 | 6144 | 62.3 | 0.81 | 51 | 312 (0.974) | 112 (0.990) |
| dbpedia100k | sq8 | 1845 | 1700 | 6144 | 66.3 | 0.31 | 50 | 417 (0.974) | 333 (0.988) |
| dbpedia100k | pq | 709 | 563 | 6144 | 88.4 | 0.25 | 60 | 268 (0.975) | 112 (0.987) |
| dbpedia100k | binary | 510 | 364 | 6144 | 69.2 | 0.23 | 52 | 354 (0.966) | 127 (0.992) |

Baatein:
- DB mein har candidate ka vector storage se padha jaata hai, aur wahi kharcha sabse bada hai. Isliye 0.95 ke paas QPS
  lagbhag f32 jitna; `sq8` ka fayda bade `ef` par (sirf 40 candidates padhta hai, f32 / pq / binary poori beam).
- Tuned `ef` graph ke vectors par chuna gaya hai, test queries par nahi. Binary SIFT par isi wajah se 0.95 se thoda neeche
  (0.938) raha.
- `sq8` ka rerank x4 se upar kuch nahi deta; x2 bhi lagbhag kaafi, par x4 ka kharcha chhota hai.

**Faisla:** default `none` (format aur recall bilkul pehle jaisa). Quantization chahiye to `sq8` + rerank 4. Decision 0053.

**Naapa nahi:** thanda cache / disk se rerank, 768d dataset, 1M rows DB ke andar, `M` aur `pq` ke `m` ka poora grid, bahut
inserts ke baad codes par bani links ki recall (sirf chhote tests), NEON / AVX-512 hardware, `k` = 10 ke alawa. Peak RAM
(build ke waqt f32) alag se nahi naapi.

## Day 63: filter ke saath search (post / pre / switch / over / ACORN-1 / ACORN-gamma / partition)

**Hypothesis:** koi ek raasta har filter par achha nahi; stats se chuna jaaye to har hisse par sabse tez ke paas.

**Setup:** M=16, efC=200, 6 threads build, search 1 thread, 500 queries, 3 runs ka median, `ef` 10-1280, charger par.
`scripts/vecbench/filter.ps1`. **Poore datasets nahi:** SIFT 300k, DBpedia 50k, GloVe 300k. SIFT1M par chaar graph ek saath 16 GB
laptop (~1-2 GB khaali) mein nahi samaye. Labels banaye hue: `random` vector se bejod; `near` = query ke sabse paas wala
k-means guchha; `far` = sabse door wala (filter aur query ulte).

Modes: `pre` = maanne walon par brute force; `post` = poora graph ghoomo, sirf maanne wale nateeje mein (Day 62 tak ka DB raasta);
`switch` = `post`, par maanne wale paas na milein to ACORN-1, 4 guna beam **(DB ka `FilteredAnn`)**; `over` = bina filter ki search,
`ef / hissa` candidates, phir un par filter **(DB ka `PostFilter`)**; `acorn1` = 2-hop; `gammaN` = `M*N` wala graph + 1-hop filter (paper ka neighbour chunaav nahi, hamara saada roop);
`per_value` = har label ka apna graph **(DB mein partition column)**. Harness mein filter = array lookup: DB ka row / index ka
kharch isme nahi, wo neeche alag hai. Bracket = target nahi mila, sabse unchi recall. `>=` = sabse chhota beam hi target se upar.

### SIFT 300k (128d, L2), f32, QPS@0.9, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 78065 | >=77 | >=74 | 64 | (0.13) | (0.04) | (0.05) | >=74475 |
| random 1% | 1.0% | 4246 | >=461 | >=475 | 430 | 565 | (0.04) | (0.10) | >=54189 |
| random 5% | 5.0% | 647 | >=1731 | >=1671 | 1401 | 1695 | (0.86) | 973 | 27804 |
| random 20% | 20.0% | 178 | >=5162 | >=5109 | 4338 | 2073 | 2819 | 3543 | 15715 |
| random 50% | 50.0% | 83 | 6439 | 6857 | 7169 | 3031 | 4448 | 4819 | 11689 |
| near 1% | 1.2% | 2417 | 5657 | 5207 | >=414 | 3936 | 7224 | >=5358 | 20331 |
| near 5% | 6.0% | 586 | 6610 | 6703 | >=1865 | 4250 | 6725 | >=5411 | 14035 |
| near 20% | 21.0% | 179 | 7550 | 7817 | >=5002 | 5194 | 6103 | >=4879 | 10865 |
| near 50% | 50.0% | 97 | 7676 | 7808 | 7826 | 6633 | 6163 | >=3809 | 8623 |
| far 1% | 1.9% | 1472 | >=7 | 421 | (0.01) | 873 | 1524 | 1319 | 6138 |
| far 5% | 5.4% | 635 | >=9 | 421 | (0.02) | 693 | 806 | 920 | 4368 |
| far 20% | 20.2% | 184 | >=10 | 849 | (0.00) | 996 | 1743 | 1484 | 4108 |
| far 50% | 50.0% | 94 | >=13 | >=1710 | (0.02) | 3021 | 2599 | 2622 | 9426 |

### SIFT 300k (128d, L2), f32, QPS@0.95, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 78065 | >=77 | >=74 | 52 | (0.13) | (0.04) | (0.05) | >=74475 |
| random 1% | 1.0% | 4246 | >=461 | >=475 | 334 | 345 | (0.04) | (0.10) | >=54189 |
| random 5% | 5.0% | 647 | >=1731 | >=1671 | 1158 | 1059 | (0.86) | 548 | 19205 |
| random 20% | 20.0% | 178 | 3645 | 3409 | 3482 | 1347 | 1852 | 2370 | 10192 |
| random 50% | 50.0% | 83 | 4257 | 4645 | 4943 | 1832 | 3093 | 3321 | 8117 |
| near 1% | 1.2% | 2417 | 3797 | 3840 | >=414 | 2773 | 5013 | 4461 | 15827 |
| near 5% | 6.0% | 586 | 4455 | 4474 | >=1865 | 2804 | 4734 | 4219 | 10406 |
| near 20% | 21.0% | 179 | 4993 | 4902 | >=5002 | 3166 | 4311 | 3693 | 7494 |
| near 50% | 50.0% | 97 | 5343 | 5230 | 5851 | 4485 | 4341 | 3329 | 5568 |
| far 1% | 1.9% | 1472 | >=7 | 298 | (0.01) | 621 | 1013 | 901 | 4235 |
| far 5% | 5.4% | 635 | (0.90) | 257 | (0.02) | 441 | 414 | 573 | 2931 |
| far 20% | 20.2% | 184 | >=10 | 525 | (0.00) | 617 | 965 | 906 | 2725 |
| far 50% | 50.0% | 94 | (0.94) | 1586 | (0.02) | 2120 | 906 | 1412 | 5645 |

### SIFT 300k (128d, L2), sq8, QPS@0.95, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 59274 | >=29 | >=29 | 66 | (0.13) | (0.04) | (0.05) | >=74657 |
| random 1% | 1.0% | 4103 | >=196 | >=186 | 435 | 330 | (0.04) | (0.10) | >=19603 |
| random 5% | 5.0% | 622 | >=655 | >=656 | 1555 | >=846 | (0.87) | 569 | >=14454 |
| random 20% | 20.0% | 184 | >=1951 | >=1959 | 4479 | >=1311 | 2116 | 2667 | >=10828 |
| random 50% | 50.0% | 90 | >=3958 | >=4009 | 6371 | 2202 | 3691 | >=2565 | >=9152 |
| near 1% | 1.2% | 2666 | >=2300 | >=2323 | >=568 | >=1533 | >=4571 | >=3083 | >=9492 |
| near 5% | 6.0% | 588 | >=4089 | >=3444 | >=2446 | >=2331 | >=4160 | >=2314 | >=10007 |
| near 20% | 21.0% | 187 | >=5482 | >=5567 | >=6935 | >=3501 | >=3722 | >=2450 | >=8601 |
| near 50% | 50.0% | 93 | 6585 | 6613 | 7419 | 5554 | >=3470 | >=2410 | 7463 |
| far 1% | 1.9% | 1670 | >=8 | >=192 | (0.01) | 684 | 1148 | 1081 | 4996 |
| far 5% | 5.4% | 633 | >=9 | 293 | (0.02) | 469 | 490 | 653 | 3829 |
| far 20% | 20.2% | 180 | >=10 | >=494 | (0.00) | 713 | 1248 | 1184 | 3517 |
| far 50% | 50.0% | 89 | >=12 | >=825 | (0.01) | 2499 | 1330 | 1824 | 7700 |

SIFT 300k (128d, L2), graphs (memory aur build):

| graph | quantizer | build_s | bytes_per_vec |
|---|---|---|---|
| base | none | 43.1 | 689 |
| gamma2 | none | 70.9 | 816 |
| gamma4 | none | 147.2 | 1072 |
| per_value0 (4 graphs / 228020 rows) | none | 26.1 | 689 |
| per_value1 (96 graphs / 292208 rows) | none | 21.1 | 689 |
| per_value2 (20 graphs / 300000 rows) | none | 25.1 | 689 |
| per_value3 (5 graphs / 300000 rows) | none | 33.2 | 689 |
| per_value4 (2 graphs / 300000 rows) | none | 39.7 | 689 |
| base | Sq8 |  | 305 |
| gamma2 | Sq8 |  | 432 |
| gamma4 | Sq8 |  | 688 |

### DBpedia 50k (1536d, cosine), f32, QPS@0.9, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 73897 | >=46 | >=44 | 38 | (0.29) | (0.12) | (0.13) | >=77840 |
| random 1% | 1.0% | 6781 | >=163 | >=163 | 152 | 1320 | (0.08) | (0.18) | >=6628 |
| random 5% | 4.9% | 721 | >=550 | >=573 | 473 | 2257 | (0.86) | 1445 | >=6379 |
| random 20% | 20.2% | 200 | >=1628 | >=1631 | 1364 | 2128 | 2712 | 2749 | 5006 |
| random 50% | 49.9% | 90 | 2666 | 2757 | 2303 | 1980 | 2548 | >=2178 | 3350 |
| near 1% | 1.3% | 2432 | >=2239 | >=2236 | >=169 | >=3083 | >=4427 | >=2974 | >=3155 |
| near 5% | 6.5% | 605 | 2692 | 2752 | >=565 | >=2769 | >=3702 | >=2578 | 5192 |
| near 20% | 21.2% | 202 | 3030 | 3030 | >=1610 | 2700 | >=3237 | >=2166 | 4167 |
| near 50% | 53.3% | 94 | 3145 | 3168 | >=3010 | 2465 | >=2738 | >=1780 | 3375 |
| far 1% | 1.0% | 3907 | >=22 | >=176 | 19 | >=3276 | 3851 | >=2861 | >=3998 |
| far 5% | 3.5% | 1011 | >=30 | >=361 | 21 | 1615 | 1656 | 1459 | 3442 |
| far 20% | 18.0% | 255 | >=63 | 436 | (0.86) | 758 | 792 | 759 | 1811 |
| far 50% | 46.7% | 106 | 72 | 448 | (0.73) | 586 | 682 | 557 | 997 |

### DBpedia 50k (1536d, cosine), f32, QPS@0.95, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 73897 | >=46 | >=44 | 34 | (0.29) | (0.12) | (0.13) | >=77840 |
| random 1% | 1.0% | 6781 | >=163 | >=163 | 122 | 825 | (0.08) | (0.18) | >=6628 |
| random 5% | 4.9% | 721 | >=550 | >=573 | 372 | 1453 | (0.86) | 872 | 4814 |
| random 20% | 20.2% | 200 | 1495 | 1502 | 1101 | 1369 | 1714 | 1879 | 3633 |
| random 50% | 49.9% | 90 | 1769 | 1935 | 1874 | 1203 | 1719 | 1810 | 2425 |
| near 1% | 1.3% | 2432 | 1756 | 1766 | >=169 | >=3083 | 3758 | >=2974 | >=3155 |
| near 5% | 6.5% | 605 | 1608 | 1779 | >=565 | 1984 | 2684 | >=2578 | 3905 |
| near 20% | 21.2% | 202 | 2097 | 2091 | >=1610 | 1852 | 2302 | >=2166 | 2922 |
| near 50% | 53.3% | 94 | 1871 | 2066 | 2039 | 1749 | 2031 | >=1780 | 2349 |
| far 1% | 1.0% | 3907 | >=22 | >=176 | 19 | 2951 | 3238 | 2815 | >=3998 |
| far 5% | 3.5% | 1011 | 29 | >=361 | 20 | 1212 | 1219 | 1166 | 2587 |
| far 20% | 18.0% | 255 | 54 | 325 | (0.86) | 510 | 519 | 559 | 1237 |
| far 50% | 46.7% | 106 | 66 | 322 | (0.73) | 408 | 434 | 415 | 689 |

### DBpedia 50k (1536d, cosine), sq8, QPS@0.95, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 78590 | >=32 | >=32 | 50 | (0.29) | (0.12) | (0.13) | >=77495 |
| random 1% | 1.0% | 6503 | >=102 | >=99 | 193 | 897 | (0.08) | (0.18) | >=6766 |
| random 5% | 4.9% | 722 | >=296 | >=308 | 605 | >=1236 | (0.86) | 1084 | >=5194 |
| random 20% | 20.2% | 203 | >=896 | >=902 | 1800 | >=1122 | 2427 | >=2544 | >=3229 |
| random 50% | 49.9% | 96 | >=1574 | >=1491 | 3007 | >=1351 | >=2404 | >=1715 | >=3068 |
| near 1% | 1.3% | 2512 | >=1229 | >=1204 | >=271 | >=1856 | >=3313 | >=2592 | >=3128 |
| near 5% | 6.5% | 592 | >=1541 | >=1446 | >=880 | >=1492 | >=2258 | >=1827 | >=3656 |
| near 20% | 21.2% | 198 | >=2032 | >=2007 | >=2254 | >=1618 | >=2045 | >=1365 | >=2611 |
| near 50% | 53.3% | 94 | >=2628 | >=2504 | 3157 | >=2311 | >=1754 | >=1153 | >=3012 |
| far 1% | 1.0% | 3924 | >=29 | >=69 | 26 | >=2714 | >=3197 | >=2844 | >=3790 |
| far 5% | 3.5% | 1076 | >=37 | >=211 | 28 | >=1643 | 1995 | >=1755 | 4316 |
| far 20% | 18.0% | 245 | >=65 | >=308 | (0.87) | 812 | 807 | 857 | 2092 |
| far 50% | 46.7% | 104 | 101 | >=454 | (0.74) | 663 | 712 | 692 | 1192 |

DBpedia 50k (1536d, cosine), graphs (memory aur build):

| graph | quantizer | build_s | bytes_per_vec |
|---|---|---|---|
| base | none | 29.5 | 6321 |
| gamma2 | none | 51.7 | 6448 |
| gamma4 | none | 113.3 | 6704 |
| per_value0 (3 graphs / 37533 rows) | none | 18.0 | 6321 |
| per_value1 (5 graphs / 6593 rows) | none | 2.0 | 6322 |
| per_value2 (16 graphs / 47238 rows) | none | 15.7 | 6321 |
| per_value3 (5 graphs / 50000 rows) | none | 22.8 | 6321 |
| per_value4 (2 graphs / 50000 rows) | none | 27.5 | 6321 |
| base | Sq8 |  | 1718 |
| gamma2 | Sq8 |  | 1845 |
| gamma4 | Sq8 |  | 2100 |

### GloVe 300k (100d, cosine), f32, QPS@0.9, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 71614 | >=44 | >=45 | 36 | (0.17) | (0.04) | (0.04) | >=72352 |
| random 1% | 1.0% | 4048 | 210 | 208 | 182 | 107 | (0.02) | (0.09) | 17795 |
| random 5% | 5.0% | 639 | 439 | 433 | 450 | 236 | (0.71) | 154 | 7348 |
| random 20% | 20.0% | 192 | 793 | 762 | 769 | 335 | 521 | 713 | 3296 |
| random 50% | 50.0% | 88 | 1035 | 1029 | 1110 | 398 | 908 | 1037 | 2091 |
| near 1% | 1.4% | 2215 | 516 | 549 | >=353 | 830 | 1570 | 1794 | 9795 |
| near 5% | 7.8% | 410 | 721 | 734 | 655 | 600 | 1140 | 1309 | 4152 |
| near 20% | 25.8% | 156 | 907 | 907 | 906 | 598 | 1147 | 1248 | 2490 |
| near 50% | 53.8% | 92 | 1015 | 1009 | 1175 | 654 | 1131 | 1249 | 1839 |
| far 1% | 0.6% | 4556 | >=8 | 47 | (0.20) | 684 | 1400 | 1526 | 16580 |
| far 5% | 2.2% | 1505 | (0.90) | 101 | (0.84) | 339 | 662 | 667 | 6054 |
| far 20% | 15.1% | 236 | 51 | 104 | (0.89) | 123 | 214 | 270 | 1298 |
| far 50% | 46.2% | 93 | 155 | 250 | 148 | 260 | 447 | 527 | 1200 |

### GloVe 300k (100d, cosine), f32, QPS@0.95, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 71614 | >=44 | >=45 | 29 | (0.17) | (0.04) | (0.04) | >=72352 |
| random 1% | 1.0% | 4048 | 123 | 123 | 120 | 66 | (0.02) | (0.09) | 12071 |
| random 5% | 5.0% | 639 | 221 | 225 | 216 | 138 | (0.71) | (0.91) | 4450 |
| random 20% | 20.0% | 192 | 415 | 425 | 445 | 164 | 291 | 402 | 1807 |
| random 50% | 50.0% | 88 | 518 | 513 | 545 | 172 | 470 | 523 | 1015 |
| near 1% | 1.4% | 2215 | 366 | 371 | >=353 | 459 | 763 | 909 | 7084 |
| near 5% | 7.8% | 410 | 416 | 416 | 352 | 342 | 565 | 715 | 2697 |
| near 20% | 25.8% | 156 | 453 | 467 | 439 | 269 | 591 | 640 | 1386 |
| near 50% | 53.8% | 92 | 516 | 497 | 584 | 326 | 615 | 664 | 946 |
| far 1% | 0.6% | 4556 | (0.94) | 27 | (0.20) | 450 | 824 | 1033 | 11243 |
| far 5% | 2.2% | 1505 | (0.90) | 61 | (0.84) | 216 | 310 | 367 | 3921 |
| far 20% | 15.1% | 236 | 37 | 64 | (0.89) | 72 | (0.95) | 159 | 864 |
| far 50% | 46.2% | 93 | 108 | 139 | (0.92) | 150 | 234 | 280 | 665 |

### GloVe 300k (100d, cosine), sq8, QPS@0.95, 1 thread

| filter | asli hissa | pre | post | switch | over | acorn1 | gamma2 | gamma4 | per_value |
|---|---|---|---|---|---|---|---|---|---|
| random 0.1% | 0.1% | 76598 | >=18 | >=18 | 35 | (0.16) | (0.04) | (0.04) | >=74635 |
| random 1% | 1.0% | 4022 | >=116 | >=118 | 155 | 72 | (0.02) | (0.09) | 11923 |
| random 5% | 5.0% | 631 | 271 | 258 | 287 | 147 | (0.71) | (0.91) | 4996 |
| random 20% | 20.0% | 164 | 485 | 495 | 526 | 164 | 311 | 454 | 2409 |
| random 50% | 50.0% | 92 | 605 | 601 | 674 | 202 | 495 | 631 | 1321 |
| near 1% | 1.4% | 2326 | 421 | 418 | >=430 | 504 | 856 | 1024 | 8355 |
| near 5% | 7.8% | 462 | 497 | 498 | 424 | 372 | 640 | 825 | 3576 |
| near 20% | 25.8% | 155 | 547 | 553 | 552 | 312 | 710 | 754 | 1741 |
| near 50% | 53.8% | 86 | 605 | 618 | 742 | 399 | 719 | 781 | 1220 |
| far 1% | 0.6% | 5174 | >=6 | >=18 | (0.37) | 457 | 980 | 1179 | 11363 |
| far 5% | 2.2% | 1553 | (0.94) | 68 | (0.83) | 232 | 347 | 390 | 3445 |
| far 20% | 15.1% | 247 | 44 | 70 | (0.89) | 77 | (0.94) | 183 | 1151 |
| far 50% | 46.2% | 99 | 125 | 155 | (0.91) | 176 | 287 | 340 | 850 |

GloVe 300k (100d, cosine), graphs (memory aur build):

| graph | quantizer | build_s | bytes_per_vec |
|---|---|---|---|
| base | none | 54.9 | 625 |
| gamma2 | none | 113.5 | 752 |
| gamma4 | none | 298.4 | 1008 |
| per_value0 (4 graphs / 228020 rows) | none | 34.5 | 625 |
| per_value1 (94 graphs / 296954 rows) | none | 25.2 | 625 |
| per_value2 (20 graphs / 300000 rows) | none | 32.6 | 625 |
| per_value3 (5 graphs / 300000 rows) | none | 42.3 | 625 |
| per_value4 (2 graphs / 300000 rows) | none | 49.4 | 625 |
| base | Sq8 |  | 281 |
| gamma2 | Sq8 |  | 408 |
| gamma4 | Sq8 |  | 664 |

### DB ke andar (`bench_ann_filter`): secondary index, storage, snapshot ke saath

1 thread, 200 queries tak (dheeme modes 20+), `k` 10, cache garam, target tak pahunchne wala sabse tez `ef` (20-256). Filter ek
indexed column par `==`. Ek hi run: do runs ke beech storage read ka waqt 11 se 34 us tak hila (`PreFilter` 0.1% par 293 aur 878
QPS), isliye 2 guna se chhota farq shor maano. `haar maani` = `None`, tab list wala raasta chalta hai.

QPS@0.90:

| sift100k | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 293 | 44 | (0.235) | 4.3 | 5988 |
| random_0.01 | 34 | 157 | 89 | 40 | 3663 |
| random_0.05 | 7.2 | 88 | 72 | 166 | 2717 |
| random_0.2 | 1.5 | 25 | 23 | 515 | 3436 |
| random_0.5 | 0.7 | 10 | 9.9 | 1894 | 3226 |
| near | 1.3 | 21 | 20 | 1189 | 3236 |
| far | 1.5 | 23 | 24 | haar maani 100% | 2755 |

| sift100k_sq8 | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 878 | 29 | (0.238) | 1.9 | 3663 |
| random_0.01 | 103 | 122 | 93 | 21 | 2513 |
| random_0.05 | 21 | 67 | 59 | 95 | 1748 |
| random_0.2 | 3.6 | 18 | 24 | 324 | 1739 |
| random_0.5 | 1.7 | 9.9 | 10 | 908 | 1727 |
| near | 3.0 | 21 | 21 | 649 | 1748 |
| far | 3.5 | 21 | 23 | haar maani 100% | 1802 |

| dbpedia50k | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 234 | 24 | (0.284) | 2.0 | 4484 |
| random_0.01 | 33 | 72 | 72 | 15 | 2016 |
| random_0.05 | 4.5 | 102 | 94 | 66 | 1538 |
| random_0.2 | 1.1 | 46 | 34 | 238 | 1179 |
| random_0.5 | 0.5 | 20 | 20 | 533 | 1088 |
| near | 1.0 | 44 | 44 | 392 | 1046 |
| far | 1.2 | 36 | 35 | haar maani 76% | 1183 |

| sift300k | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 291 | 27 | (0.154) | 3.4 | 5376 |
| random_0.01 | 31 | 80 | 39 | 32 | 2933 |
| random_0.05 | 3.6 | 33 | 28 | 144 | 3509 |
| random_0.2 | 1.1 | 8.4 | 8.4 | 522 | 2890 |
| random_0.5 | 0.6 | 3.4 | 3.1 | 1969 | 3125 |
| near | 1.0 | 8.0 | 8.1 | 956 | 2959 |
| far | 0.9 | 6.4 | 6.1 | haar maani 100% | 1560 |


QPS@0.95:

| sift100k | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 293 | 44 | (0.235) | 4.3 | 5988 |
| random_0.01 | 34 | 157 | 66 | 40 | 3663 |
| random_0.05 | 7.2 | 88 | 72 | 166 | 2717 |
| random_0.2 | 1.5 | 25 | 23 | 515 | 3436 |
| random_0.5 | 0.7 | 10 | 9.9 | 1894 | 3226 |
| near | 1.3 | 21 | 20 | 1189 | 3236 |
| far | 1.5 | 21 | 19 | haar maani 100% | 1783 |

| sift100k_sq8 | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 878 | 29 | (0.238) | 1.9 | 3663 |
| random_0.01 | 103 | 122 | 36 | 21 | 2513 |
| random_0.05 | 21 | 67 | 59 | 95 | 1748 |
| random_0.2 | 3.6 | 18 | 24 | 324 | 1739 |
| random_0.5 | 1.7 | 9.9 | 10 | 908 | 1727 |
| near | 3.0 | 21 | 21 | 649 | 1748 |
| far | 3.5 | 21 | 20 | haar maani 100% | 1325 |

| dbpedia50k | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 234 | 24 | (0.284) | 2.0 | 4484 |
| random_0.01 | 33 | 72 | 43 | 15 | 2016 |
| random_0.05 | 4.5 | 102 | 70 | 66 | 1538 |
| random_0.2 | 1.1 | 46 | 34 | 238 | 1179 |
| random_0.5 | 0.5 | 20 | 19 | 533 | 1088 |
| near | 1.0 | 44 | 44 | 392 | 1046 |
| far | 1.2 | 28 | 28 | haar maani 76% | 930 |

| sift300k | PreFilter | FilteredAnn | Acorn | PostFilter | Partition |
|---|---|---|---|---|---|
| random_0.001 | 291 | 27 | (0.154) | 3.4 | 5376 |
| random_0.01 | 31 | 80 | 21 | 32 | 2933 |
| random_0.05 | 3.6 | 33 | 26 | 144 | 3509 |
| random_0.2 | 1.1 | 8.4 | 8.4 | 522 | 2890 |
| random_0.5 | 0.6 | 3.4 | 3.1 | 1969 | 3125 |
| near | 1.0 | 8.0 | 8.1 | 956 | 2959 |
| far | 0.9 | 5.7 | (0.920) | haar maani 100% | 906 |

Baatein:
- Sirf graph dekhein to bejod filter par ~1-2% se neeche brute force, upar `post` / `over`. DB mein crossover alag hai: wahan
  mehnga graph nahi, **matching rows ki list (2 us per pk) aur row read (11-34 us)** hai. Isliye 5% se upar bina list wala `PostFilter`,
  aur 1% par filtered graph (exact nahi).
- `far` (filter aur query ulte) par `post` 7-60 QPS aur `over` target tak pahunchta hi nahi. `switch` 47-1700 QPS: isi liye DB mein hai.
  4 guna beam ke bina SIFT 300k `far` 20% par DB recall (`ef` 64) 0.70 thi, ab 0.92, waqt lagbhag wahi.
- ACORN-1 akela 0.1% par toot jaata hai (recall 0.13-0.29). DBpedia par 1-5% bejod filter mein `post` se 2.6-5 guna, par wahan DB mein
  list + row reads ke baad farq nahi bachta.
- ACORN-gamma query se bandhe filter par ek-graph raaston mein aksar sabse tez (`near` / `far`, GloVe aur DBpedia par 1.2-3 guna),
  par 5% se neeche bejod filter par toot jaata hai (`M` badhane se bhi 1-hop padosi nahi bachte), har vector par +127 / +383 bytes
  aur 1.6-5.4 guna build. `per_value` lagbhag har jagah usse aage hai, bina extra links ke.
- Planner ne in DB cases mein se har ek mein sabse tez ya uske 1.6 guna ke andar wala raasta chuna (sabse kharab: DBpedia 5%,
  102 ki jagah 66 QPS), `far` chhod kar: wahan pehle `PostFilter` 4-8 ms gawata hai, phir list.

**Bina filter ki search:** SIFT 200k par Day 62 (7373766) aur ab, teen-teen baari-baari runs: raftaar, recall, distance ginti barabar
(`vector-results/day63/ab`). Partitioned index par bina filter ki search har group mein: 6 groups par 1.2-1.8 guna dheemi.

**Naapa nahi:** poora 1M / DBpedia 100k / GloVe 1.18M, thanda cache, hazaron partitions, kai threads par DB QPS, `k` 10 ke alawa,
asli (banaye hue nahi) filters, parser / executor samet poora statement, paper wala asli ACORN-gamma construction, pq / binary filter
ke saath bade data par (sirf chhote tests).

## Day 64: IVF-Flat vs HNSW vs flat, aur drift

`vecbench run --variants ivf_flat@x1,ivf_flat@x4,ivf_flat@x16` (`xN`: `nlist = N * sqrt(n)`), `scripts/vecbench/ivf.ps1`. `k` 10, 1000
queries (Day 58 ke ground truth ke saath), 3 runs ka median, build aur "kai threads" 6. Flat: 100 queries, ek run. HNSW: M 16,
efC 200. Har khane mein `QPS 1 thread / QPS 6 threads / p99 ms`, do naape hue points ke beech (log) se nikaala. Kachcha data:
`docs/vector-results/day64/`.

### SIFT1M (128d, L2)

| index | build s | bytes/vector | recall 0.90 | 0.95 | 0.99 |
|---|---|---|---|---|---|
| ivf x1 (nlist 1000) | 9.6 | 556 | 1054 / 4469 / 1.6 | 675 / 2781 / 2.4 | 304 / 1187 / 4.9 |
| ivf x4 (nlist 4000, default) | 33.0 | 558 | 1242 / 5766 / 1.4 | 857 / 3719 / 1.9 | 425 / 1773 / 3.7 |
| ivf x16 (nlist 16000) | 206.1 | 565 | 862 / 3212 / 1.7 | 708 / 2473 / 2.2 | `nprobe` 128 par bhi 0.965 |
| hnsw f32 | 177.3 | 689 | 5816 / 24061 / 0.3 | 3760 / 16487 / 0.4 | 1764 / 7675 / 0.8 |
| hnsw sq8, rerank x4 | 177.3 | 305 + f32 rerank ke liye | (0.928 par 6448 / 29172 / 0.25) | 4937 / 22976 / 0.3 | 2353 / 10896 / 0.7 |
| flat | 0.8 | 560 | | | exact: 9 / 45 / 134 |

`nlist` 4000: `nprobe` 16 -> 0.832, 32 -> 0.923, 64 -> 0.972, 128 -> 0.991. Khud chuna hua `nprobe` (target 0.90 / 0.95 / 0.99): x1 0.882 /
0.941 / 0.992, x4 0.894 / 0.949 / 0.986, x16 0.869 / 0.938 / 0.985. Yaani aksar target se neeche (default x4 par 0.1-0.6%, x16 par 0.5-3.1%): tuning stored vectors par hoti hai.

### Drift (SIFT1M, nlist 4000, ek run)

Aadhe data par training, baaki aadha ek-ek karke daala. "Bejod": koi bhi aadha. "Hata hua": naya aadha doosre clusters ka.

| kram | haalat | recall@`nprobe` 32 / 64 | QPS 32 / 64 (1 thread) | p99 ms @64 | imbalance | error ratio | kitna waqt |
|---|---|---|---|---|---|---|---|
| bejod | insert ke baad | 0.917 / 0.970 | 1286 / 781 | 2.2 | 10.5 | 1.02 | 48 s (500k inserts, 1 thread) |
| bejod | lists baanti (split) | 0.912 / 0.967 | 1349 / 840 | 1.6 | 2.0 | 1.02 | 2.8 s |
| bejod | retrain | 0.923 / 0.972 | 1332 / 786 | 2.2 | 8.5 | 1.00 | 31.3 s |
| hata hua | insert ke baad | 0.941 / 0.972 | 252 / 160 | 15.9 | 104 | 1.70 | 46.6 s |
| hata hua | lists baanti (split) | 0.879 / 0.948 | 1412 / 860 | 1.7 | 2.0 | 1.70 | 17.4 s |
| hata hua | retrain | 0.920 / 0.971 | 1139 / 693 | 2.4 | 7.9 | 1.00 | 31.3 s |

- Drift ka nuksaan **recall mein nahi, raftaar mein** hai: naye vectors kuch hi lists mein thunste hain, wo bahut badi ho jaati hain,
  utni hi `nprobe` par QPS 4-5 guna girti hai.
- Split sasta hai aur raftaar lauta deta hai, par recall retrain se 2-4% neeche. Isliye retrain default, split flag ke peeche.
- Bejod inserts par retrain se kuch khaas nahi milta.

### DBpedia (1536d, cosine): sirf 50k ka **subset**, 500 queries

Laptop battery par tha (SIFT1M charger par), isliye poora 100k nahi; ek hi table ke andar tulna theek, SIFT ke numbers se nahi.

| index | build s | bytes/vector | recall 0.90 | 0.95 | 0.99 |
|---|---|---|---|---|---|
| ivf x1 (nlist 224) | 11.5 | 6206 | 786 / 1749 / 2.0 | 349 / 768 / 4.3 | 137 / 274 / 10.5 |
| ivf x4 (nlist 894) | 10.0 | 6290 | 924 / 2161 / 1.6 | 451 / 971 / 3.1 | `nprobe` 128 par 0.977 |
| ivf x16 | 33.7 | 6626 | 547 / 1269 / 2.5 | 368 / 852 / 3.6 | nahi pahuncha |
| hnsw f32 | 36.5 | 6321 | 3162 / 8828 / 0.6 | 2046 / 5620 / 0.8 | 772 / 2117 / 2.1 |
| hnsw sq8, rerank x4 | 36.5 | 1718 + f32 rerank ke liye | (0.965 par 2853 / 9175 / 0.5) | | 1289 / 4685 / 1.2 |
| flat | | 6192 | | | exact: 25 / 87 / 45.6 |

Default `nprobe` 64 par yahan recall sirf 0.945: recall chahiye to target do. Drift (ek run), `nprobe` 32 par recall / QPS: hata hua insert ke baad
0.930 / 388, retrain (8.5 s) ke baad 0.911 / 855. SIFT jaisa hi, thoda halka (imbalance 32).

### DB ke andar (`bench_ann_ivf`): SIFT 50k, 1 thread, ek run, battery par

90% rows par build, phir 10% (5,000) aur commit.

| index | build + tune s | RAM bytes/vector | file MB | load s | 5,000 naye index mein s |
|---|---|---|---|---|---|
| hnsw f32 | 3.3 | 817 | 30.2 | 0.14 | 2.4 |
| hnsw sq8 | 3.6 | 433 | 12.9 | 0.10 | 1.9 |
| ivf | 1.1 | 684 | 24.5 | 0.08 | 0.2 |

| `ef` / `nprobe` | hnsw f32: recall, QPS, p99 ms | hnsw sq8 | ivf |
|---|---|---|---|
| 20 / 16 | 0.944, 3545, 0.4 | 0.982, 1940, 0.8 | 0.887, 4800, 0.4 |
| 40 / 32 | 0.983, 1719, 0.9 | 0.982, 1804, 0.9 | 0.960, 3755, 0.5 |
| 80 / 64 | 0.997, 909, 1.7 | 0.997, 1767, 1.0 | 0.993, 2589, 0.8 |
| 160 / 128 | 1.000, 461, 3.1 | 1.000, 1479, 1.0 | 0.999, 1657, 0.9 |

- Yahan IVF f32 HNSW se **aage** hai, sirf-index wali naap ke ulta. HNSW f32 har `ef` candidate ko storage se jaanchta hai, IVF sirf
  `k` ko. HNSW ka ye raasta sudhar sakta hai (sirf aakhri `k` jaanchna); is din nahi chhua.
- 1M rows par DB ke andar naapa nahi: wahan IVF ka list scan (~1 ms) khud mehnga hai.
- Target 0.95 par khud chuna `nprobe` 22: test recall 0.925 (HNSW `ef` 21: 0.947).

### HNSW pehle jaisa hi

Day 63 (d921577) aur ab, `ef` 80. SIFT 50k, ulta-seedha kram (ABBA), 4 + 4 baar: pehle 5089-5335 aur ek baar 4844, ab 5003-5298; median 5152 -> 5180 QPS,
recall aur distance ginti wahi. SIFT 200k (3 + 3, "ab" hamesha baad mein): 3553 -> 3373 QPS (-5%), graph ka kaam bilkul wahi; ABBA mein
farq nahi dikha, isliye wajah kram / garmi lagti hai, pakka nahi. DB raasta (SIFT 20k, 2 + 2): farq shor ke andar.

**Naapa nahi:** GloVe-100, poora DBpedia 100k, DB ke andar 1M rows aur kai threads, `k` 10 ke alawa, filter ke saath IVF ki raftaar, IVF-PQ (bana nahi).

## Day 65: DiskANN / Vamana vs HNSW

SIFT1M (128d, L2), `k` 10, `scripts/vecbench/diskann.ps1`, build 6 threads. Windows laptop, ek SSD. Kachcha data:
`docs/vector-results/day65/`. DiskANN: `R` 64, `L` 100, `alpha` 1.2, PQ 32 bytes, file 811 MB.

### DiskANN (beam width 1, 3 runs, 200 queries)

| `L` | recall@10 | reads/query | OS cache: QPS 1 / 6 threads, p99 ms | cache bina (`direct`): QPS 1 / 6, p99 ms |
|---|---|---|---|---|
| 20 | 0.879 | 22 | 1655 / 2949, 0.9 | 186 / 1031, 8.9 |
| 60 | 0.986 | 61 | 1055 / 1294, 1.5 | 74 / 335, 18.9 |
| 160 | 0.9995 | 160 | 313 / 401, 4.9 | 29 / 122, 61 |

"OS cache" wale numbers SSD ki raftaar nahi batate (file RAM mein aa jaati hai). Data RAM se bada ho to haal `direct` ke paas hoga.

### HNSW (`M` 16, efC 200, 3 runs, 1000 queries)

| `ef` | recall@10 | f32: QPS 1 / 6 | sq8 rerank x4: QPS 1 / 6 |
|---|---|---|---|
| 40 | 0.929 | 5092 / 25165 | 5784 / 30955 |
| 80 | 0.974 | 3024 / 14318 | 3791 / 18758 |
| 160 | 0.993 | 1715 / 8600 | 2215 / 11145 |

Build 162 s. RAM: f32 689 bytes/vector, sq8 305. DiskANN: 40 (database ka pk naksha alag).

### RAM mein graph: Vamana vs NSG jaisa vs HNSW (`M` 32, efC 100, 3 runs)

| graph | build s | padosi (ausat) | `ef` 40: recall, QPS 1 / 6 | `ef` 80: recall, QPS 1 / 6 |
|---|---|---|---|---|
| vamana (`alpha` 1.2) | 247 | 42.8 | 0.981, 3076 / 13732 | 0.995, 1766 / 8126 |
| nsg jaisa (`alpha` 1) | 106 | 24.3 | 0.934, 4348 / 14928 | 0.979, 2487 / 9530 |
| hnsw_flat | 178 | | 0.965, 3248 / 12104 | 0.990, 1949 / 9145 |

Vamana barabar `ef` par sabse ooncha recall; NSG jaisa sabse sasta build. Farq itna bada nahi ki database ka default badle.

### Shards wala build (`--build-mb` 400, 7 shards; 1 run, 200 queries)

| build | time | peak RSS (vecbench) | recall `L` 20 / 60 / 160 |
|---|---|---|---|
| ek saath | 520 s | 1606 MB | 0.879 / 0.986 / 0.9995 |
| 7 shards | 655 s | 873 MB | 0.883 / 0.987 / 0.998 |

Aadhi RAM, ~26% zyada waqt, recall lagbhag wahi.

**Naapa nahi:** 10M+, SATA, tez NVMe, 768d / 1536d, database ke andar DiskANN ki raftaar, merge ke dauran latency.

## Day 66: kaunsa index kab

Naye benchmark nahi chale; ye Day 58-65 ke upar ke numbers ka saar hai. Auto-select ka niyam: decision 0066.

| Haalat | Best (naape hue mein se) | Kis naap se |
|---|---|---|
| RAM mein aaye (default) | HNSW + sq8, rerank x4 | Day 62: SIFT1M, DBpedia 100k; Day 64 DB ke andar SIFT 50k |
| RAM se bada / budget tang | DiskANN | Day 65: SIFT1M (1536d naapa nahi) |
| Baar-baar bulk build, RAM kaafi | IVF-Flat (build 33 s vs 177 s, QPS HNSW se kam) | Day 64: SIFT1M |
| Tenant / category filter | HNSW partition column par | Day 63: SIFT, DBpedia, GloVe subsets |
| Exact jawab chahiye | index nahi (flat) | Day 64: SIFT1M 9 QPS, chhoti table ke liye |

IVF-PQ bana nahi, isliye table mein nahi. Flat aur HNSW ka row-count crossover naapa nahi.
