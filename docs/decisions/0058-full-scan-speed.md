# 0058: Poore table ka scan tez (projection, kam allocation, chhote batches)

Dikkat: bina index wala `sum(col)` 200k rows par 2.2 microseconds/row leta tha (20 columns par 5). Numbers: `docs/benchmark.md`
"Non-improved items: diagnosis + fix".

## Wajah (naapi hui)

Har layer alag naapi (`Db::scan`, + MVCC, + Txn, + decode, + executor), phir har option ek flag ke peeche rakh kar akela aur
"sab minus ek" chalaya. (Profiler nahi chala: `samply` ko `xperf` + Administrator chahiye.) Waqt ka bada hissa **heap allocation**
tha: ek row par key ki 3-4 copies, value ki copy, `Vec<Datum>`, har text column, group key. `Box<dyn Iterator>` ki
call row-by-row bhi naapne layak mehngi nahi nikli.

## Jo rakha

1. **Projection (C1).** `pipeline` batata hai kaunse columns padhe jaayenge (projection + filter + sort + pk); baaki `skip_datum`
   se laanghe jaate hain aur `Null` rehte hain (column ka index nahi badalta). Sirf poore table scan par; index / pk range / wide /
   document pehle jaise.
2. **Kam allocation (C2).** SSTable ki key / value block ke slices (`Bytes`, copy nahi); text theek utni jagah mein ek baar;
   `project` values ko move karta hai; aggregate column ka index ek baar dhoondta hai aur group key ka ek hi buffer rakhta hai; giri
   ya jud chuki row ka `Vec` agli row ko milta hai (`Spare`); jise resume key nahi chahiye uske liye key banti hi nahi
   (`Txn::scan_values`).
3. **Batches storage mein (C3a).** `MemTableCursor` har row par skiplist search karta tha; ab 1, 2, 4 ... 128 entries ek saath.
4. **MVCC fast path (C4).** Versions ki tulna escaped key par, bina unescape aur clone ke. Merge mein ek hi source bache to heap nahi.
5. **Readahead (C5).** Scan ke pehle do read ek block ke, phir 2, 4 ... 32 blocks (adhiktam 128 KB) ek read mein. `end` ke aage nahi.
   Aage ka kharab block tabhi error deta hai jab scan wahan pahunche.

## Jo naapa aur hata diya

- **Executor mein 1024-row batches (C3b):** baaki sab ke upar count barabar, `sum` 511 -> 794 ns/row (200k, 3 columns): andaaza
  (alag se naapa nahi): 1024 rows ek saath rakhne se buffer ka dobara istemal nahi hota aur CPU cache kam kaam aata hai. Isliye pipeline row-by-row hi hai.
- **`memchr` se text ka terminator dhoondna:** adhiktam 9-10%, niyam 10% se zyada ka tha. Dependency nahi jodi.

## Jo nahi badla

Disk format, query keywords, snapshot, conflict / read tracking (range scan kholte hi read set mein, column decode ho ya na ho), TTL.

## Jo badla aur seemayein (dhyan do)

1. Jis text / json column ko query ne maanga hi nahi, uske **andar** ka kharab UTF-8 / JSON ab us query mein error nahi deta. Row ka
   dhancha (tag, lambai, terminator, aakhri bytes) toota ho to pehle jaisa error, aur block ka crc waise hi jaancha jaata hai.
2. `work_mem` aur stream ka `chunk_bytes` projected row ginte hain, yaani wahi jo RAM mein hai.
3. Scan se mili `Bytes` apne 4 KB block ko zinda rakhti hai; point read copy karta hai.
4. Memtable cursor aage ki 128 entries tak pehle hi utha leta hai, to beech mein aaya naya write use nahi dikhta. Snapshot par asar
   nahi: `read_ts` tak ke saare versions scan khulne se pehle memtable mein hote hain. (Ye tark aur model tests par tika hai, alag
   concurrency test nahi.)
5. `Txn::scan_values` ki item mein key khaali hoti hai. Range mein apni writes / pins hon ya reserved prefix ho to wo khud asli keys
   wala raasta leta hai.
6. Jo block theek `end` se shuru hota hai wo ab padha hi nahi jaata; us block ki kharabi us scan mein nahi dikhegi.

**Readahead ki RAM (`work_mem` mein nahi ginti).** Ek SSTable source par adhiktam 128 KB. Ek scan ke sources = L0 ki tables + har
neeche ke level ka ek (level ki files ek ke baad ek khulti hain). Default par writes 20 L0 tables par rukte hain, to sabse bura haal
(20 + 6) x 128 KB = ~3.3 MB prati scan, aur 100 aise scan ek saath ~330 MB. Aam haal (L0 mein 0-4 tables) 1.3 MB prati scan se kam.
Buffer sirf lambe scan mein badhta hai (1, 1, 2, 4 ... blocks), chhota `limit` ya point read ek-do block hi leta hai. Bahut saare
lambe scan ek saath chalne lagein to `MAX_READAHEAD` ghatana ya use memory budget se jodna agla kadam hai; abhi nahi kiya.

## Streaming: nanhe chunks ki bharti

Tez scan ne ek purani kamzori saamne laayi (dheeme client par ye purane code mein bhi hoti thi): client bina padhe pade 256 byte se chhote HTTP/2 DATA frames ka hisaab rakhta hai
(`h2` crate: had = connection window / 2) aur had par poora connection kaat deta hai (`too_many_data_frames`). 64 KiB window par
~180 nanhe chunks kaafi hain. Isliye server har chunk ko kam se kam 256 bytes karta hai (`ResultChunk.padding`, naya proto field 8; purane
clients anjaana field chhod dete hain, `stream.rs` ka test ise jaanchta hai). Chunk rok kar jodna bhi socha: usme timer aur der judti, aur ruk-ruk kar aane wale chunks phir bhi nanhe
rehte. Default (1000 rows ka chunk) par bharti lagbhag kabhi nahi lagti. Bade chunks chhoti client window (16 KiB) par h2 khud tukdon mein kaat-ta
hai, wo isse theek nahi hota.
