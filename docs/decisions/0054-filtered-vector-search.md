# 0054: Filter ke saath vector search (Day 63)

## Faisla
- **Planner** (`hybrid.rs`: `FilterEstimate::choose`, `prefilter_threshold`) stats (Day 56) se sabse sasta raasta chunta hai.
  Kimat microsecond mein, `bench_ann_filter` se: row padhna 30, graph node 0.6, index se ek pk 2, scan ki ek row 5.

  | raasta | andaazan kimat | kab jeetta hai (100k-300k rows, `k` 10, `ef` 64) |
  |---|---|---|
  | `Partition` | `30 * min(k / baaki filter ka hissa, partition ki rows)` | partition column par `==` ho to lagbhag hamesha |
  | `PostFilter` | `30 * min(k / hissa, rows)` | index wala filter ~4-5% se bada; bina index ka ~0.1% se bada |
  | list + `PreFilter` | `list + 30 * matching` | chhote filter: 100k par ~700, 1M par ~1,800 matching rows tak |
  | list + `FilteredAnn` | `list + 0.6 * min(rows, 60 * (ef / hissa)^0.7)` | beech ka hissa (index wala ~1-4%) |

  `PreFilter` / `FilteredAnn` ka chunaav andaaze se nahi, **asli matching ginti** se hota hai (list ban chuki hoti hai).
  Quantized graph par `k` ki jagah rerank wali ginti (`Quantization::candidates`).
- **`PostFilter` aur `Partition` matching rows ki list banate hi nahi** (`ModelTxn::checked_search`). Bade filter mein wahi list
  sabse mehngi thi: 20% filter par 45 ms mein se ~40 ms. Graph sirf nazdeeki pks deta hai; row transaction ke snapshot se
  graph lock ke **baahar** padhi jaati hai aur poora filter usi row par chalta hai. Delta (index log) aur apne uncommitted
  writes bhi isi jaanch se guzarte hain.
- **Kam rows par chupchap adhoora jawab nahi.** `checked_search` ko `k` rows na milein to `None`, aur executor list wala raasta
  chalata hai. Yaani galat / purane stats ya query se door wala filter sirf dheema karta hai (door wale 20% par 4-8 ms bekaar).
- **`FilteredAnn` khud raasta badalta hai:** ummeed se 4 guna nodes dekh kar bhi `ef` nateeje na milein (matching rows query se
  door), ya graph ka juda hua hissa khatam ho jaaye, to ACORN-1 (sirf matching nodes, 2-hop padosi, 4 guna beam). Uske
  baad bhi kam hon to `PreFilter`.
- **Partition column** (DDL: `{{KW_PARTITION_BY}} <column>`): har value ka apna HNSW graph, ek hi `Hnsw` ke andar
  (`hnsw/groups.rs`): links group ke bahar nahi jaate, har group ka apna entry. Vectors, codec, pk naksha, log aur
  checkpoint saajhe; RAM sirf +8 bytes per vector. Column badle to row doosre group mein jaati hai.
- **Formats:** partition ho tabhi graph file version 3 aur schema format 6 (purana binary saaf mana kare). Index log ki value
  mein partition value (kind 2). Bina partition sab bytes pehle jaise.

## Jo DB mein nahi gaya
- **ACORN-gamma** (gamma 2 aur 4): sirf harness mein. Query se bandhe filter par ek-graph raaston mein aksar sabse tez (1.2-3
  guna), par 5% se chhote bejod filter par recall toot jaata hai (0.02-0.18), har vector par +127 / +383 bytes, build 1.6-5.4 guna.
  Partition graph lagbhag har jagah usse tez hai (+8 bytes), aur DB mein waqt graph mein nahi, list aur row reads mein jaata hai.
  Hamara roop saada hai (bada `M`, 1-hop filter), paper ka neighbour chunaav nahi.
- **ACORN-1 akela** planner kabhi nahi chunta: bikhre filter par `PreFilter` / `FilteredAnn` / `PostFilter` mein se koi hamesha
  behtar tha, aur 1% se neeche 2-hop raasta toot jaata hai (recall 0.24). Sirf upar wala fallback.

## Kami
- Partition sirf `column == value` par lagta hai. `IN` / `or` / range aur bina filter ki search partitioned index par **har group**
  mein chalti hai: kharcha partitions ki ginti ke saath badhta hai. Bahut tenants aur aksar bina-tenant search ho to ye option mat lo.
- Partition column ke saath `{{KW_RECALL}}` (auto-tune) aur us column par merge mana hai.
- Constants ek laptop aur garam cache ke hain. Unka anupaat 128d aur 1536d dono par theek nikla, par 1536d par `PostFilter`
  5% ke paas 1.5 guna der se jeetta hai. Thande disk par naapa nahi.
- Query se door wale filter (OOD) par graph mushkil hai: wahi `ef` par recall kam, partition graph mein bhi. `ef` badhao.
- `dot` metric aur ek hi guchhe wale chhote partition par recall ~0.83-0.92: sirf unhi rows ka aam index bhi itna hi deta hai.
- Stats na hon to (partition ke alawa) list wala raasta hi chalta hai.

## Review ke baad: graph se peeche/aage ke commits

`checked_search` teen haalaton mein galat ya adhoora jawab de sakta tha (graph aur snapshot alag samay par hon):

- Delta mein badli hui rows graph mein purani jagah par milti hain. Unhe candidates ki ginti mein nahi lete, warna asli
  paas wali rows chhoot jaati hain.
- Beam poora graph na dekhe to `k` matching rows **graph se** chahiye. Delta ki door wali rows se bhari ginti nahi chalti.
- Graph ka aakhri badlav (`AnnIndex::changed_ts`) snapshot ke baad ka ho aur `k` se kam mile to `None`: list wala raasta
  snapshot se poora jawab deta hai. Keemat: graph banne se pehle shuru hui transaction mein chhote partition dheeme.
