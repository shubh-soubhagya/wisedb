# 0043: Column families aur per-table compaction strategy (Day 49-50)

## Context
Saari tables, indexes aur vectors ek hi LSM mein the: ek compaction niyam sab par. Write-heavy data (events) ko
size-tiered chahiye, read/update-heavy ko leveled, time-series ko time window. Iske liye data alag SSTables mein hona
zaroori hai, par multi-model transaction atomic bhi rehni chahiye.

## Faisle

### 1. Ek shared WAL, har family ka apna MemTable / SSTables / compaction
Kai families wala batch WAL ka ek hi record hai, to crash ke baad poora dikhta hai ya bilkul nahi.

### 2. Family key **prefix** se tay hoti hai, WAL mein cf id nahi (plan se alag)
Manifest mein "storage prefix -> family" route table. Har write, get aur scan isi se apni family dhoondhta hai.
- WAL ka format badla hi nahi; purane WAL waise hi replay hote hain.
- txn, Raft apply, snapshot, model: sab plain keys par hi chalte hain. Har op ke saath cf id le jaane ki zaroorat nahi,
  aur "galat cf mein likh diya" wala bug ho hi nahi sakta.
- Shart: route sirf **khaali** prefix par banta hai (default family mein tombstone tak na ho), prefix ek doosre ke andar
  nahi hote, aur route kabhi hatta / badalta nahi. `Db::declare_family` yahi jaanchta hai; shart na ho to family nahi
  banti aur keys default mein rehti hain (sahi, bas strategy wahi).

### 3. WAL kab hatta hai, aur replay kya chhodta hai
- Ek family ka MemTable freeze hota hai to naya WAL shuru hota hai; baaki families ka MemTable waisa rehta hai.
- `min_log` = **saari** families ke bina-flush data ka sabse purana WAL.
- Har family ka apna log number bhi manifest mein. Replay us se purane WAL ke uske ops chhod deta hai: warna compaction
  se fold hua merge / hataaya version purane record se dobara aakar data bigaad deta.
- Kam likhne wali family WAL ko hamesha na pakde: purane WAL `max_wal_bytes` paar karein to sabse purana pakadne wali
  families freeze hoti hain. Time checkpoint (`max_wal_age_secs`) har family par alag.
- Kai families hon to saare active MemTables `4 x memtable_size_limit` se bade nahi hote (sabse bada freeze).

### 4. Strategies (`CompactionPicker` trait)
| Strategy | Files | Kab merge |
|---|---|---|
| Leveled | L0..L6 (0041 jaisa) | level score > 1 |
| Size-tiered | sab L0, "runs" | 4..32 **lagataar** runs, size bucket average ka 0.5x..1.5x |
| Time window | sab L0, "runs" | band window ke saare runs ek; khuli window mein size-tiered |

- Universal (size-tiered / time window) mein sirf **age mein lagataar** runs merge hote hain. Cassandra kisi bhi set ko
  merge kar sakta hai kyunki wahan har cell ka timestamp hai; yahan "nayi file jeet-ti hai", to beech ka run chhodna
  purana data upar le aata. Har table ki `age` (run ka order) aur `time` manifest mein hai.
- Run `target_file_size` ki kai files mein bant-ta hai (builder memory mein file banata hai).
- Bucket na bane aur runs `2 x l0_slowdown_trigger` se zyada hon to sabse sasta lagataar 4 merge (ginti bina seema nahi).
- Window flush ke waqt ki ghadi se (row ka apna timestamp storage nahi jaanta). `compact_all` bhi window nahi todta.

### 5. Tombstone / merge operand: har family mein wahi "sirf bottommost" niyam
Leveled mein neeche ki levels, universal mein chune runs se **purane saare** runs. Wahan key ki range ho to tombstone
aur bina base ke operand rehte hain.

### 6. Scheduler, brake, rate limiter
- Background thread saari families ke jobs mein sabse bade score wala uthata hai. Har family ka apna compaction lock,
  to `compaction_threads > 1` ab alag families ki compaction saath chalata hai (0035 / 0041 wali seema hati).
- Rate limiter aur block cache saari families mein saanjhe.
- Write brake sirf us family par lagta hai jisme write ja rahi hai. Universal mein ginti files ki nahi runs ki hai
  (time window: har window ke ek se zyada runs), aur seema 3 guna.

### 7. Manifest version 4
Flag bit `0x10`: family paribhasha, table -> (family, age, time), family log numbers, family compact pointers. Pehli
family banane par hi manifest v4 header ke saath naya likha jaata hai (0035 wala crash-safe raasta). Bina family wala
database v1/v2/v3 hi rehta hai. v4 ke baad purana binary "version 4 samajh nahi aata" kehkar rukta hai.

### 8. DDL
- `Op::CreateTable.compaction` (lang slot `compaction` + optional `window`). Strategy na bataayi to default family.
- Entry catalog key `01 "cmp" name` par (format byte 1 + JSON), schema format nahi badla. Raft snapshot mein jaati hai;
  khaali node par restore family dobara banata hai.
- Family **commit ke andar** banti hai (conflict check ke baad, WAL append se pehle): haarne wali DDL kuch nahi banati,
  aur usi transaction ka data seedha nayi family mein jaata hai.
- Table ke rows/cells/docs aur vectors, aur baad ke secondary indexes usi family mein.

## Seemayein
- Maujooda table ki strategy badal nahi sakte (data rehte route nahi badalta).
- Purane database ki maujooda tables default family mein hi rehti hain.
- Drop table ke baad family (khaali, tombstones ke saath) manifest mein reh jaati hai.
- Time window mein purani window ki files tombstone ke saath kabhi nahi milti, to delete se jagah tabhi nahi bachti
  (poori window expire / drop Day 51 mein).
- Per-family metrics sirf library `Db::family_stats()` mein; server ka koi metrics endpoint abhi nahi.
- Commit ke beech crash (route likha, WAL record nahi) ek khaali family chhod sakta hai; wahi table id agli table ko
  mile to uski keys us family mein jaati hain (data sahi, strategy alag ho sakti hai).
