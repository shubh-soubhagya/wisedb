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
