# 0038: Merge operators aur conflict mode (Day 41)

## Context
Counter jaise hot keys (likes, views, stock) par har transaction read-modify-write karta hai, to Snapshot Isolation
mein ek jeet-ta hai aur baaki `Conflict` paate hain (retry storm). Increment commutative hai: agar "n = 5 likho" ki
jagah "+1" likhein, to do increments kabhi takrane ki zaroorat nahi.

## Faisla

### 1. Merge MVCC ka ek version-tag hai, naya `Entry` variant nahi
Plan mein `Entry::Merge` likha tha. `Db` versions jaanta hi nahi: MVCC layer har version ko alag normal key-value
rakhti hai, aur pehla value byte tag hai (0 delete, 1 put). Merge ko tag `2` banaya:
`[2][format=1][count][len operand]*`. WAL, memtable, SSTable aur manifest ka byte format **badla hi nahi**; purana data
waise hi padha jaata hai (test), purana binary naye tag par `Corruption` deta hai (chup-chaap galat value nahi).
`Entry::Merge` banata to `Db::get`, scan, merge-iterator, bloom aur compaction sab ko fold sikhana padta, bina fayde.

Operand ka matlab storage ko nahi pata: `MergeOperator` trait (model ka `RowMerge`) encoded row par lagata hai.
Ops: `AddInt` (saturating), `Max`, `Min`, `SetAppend` (JSON array, unique). Fold order = commit ts order.
Base row na ho (kabhi bani nahi / delete ho chuki) to merge ka koi asar nahi: merge row ko zinda nahi karta.

### 2. Lambi chain nahi (`MAX_SUCCESSIVE_MERGES = 16`)
Sirf operands jama karte to hot key ka har read O(increments) hota (aur modify pehle row padhta hai: O(n^2)). Commit
ke waqt agar chain 16 tak pahunch rahi ho to operand ki jagah poori value (Put) likhi jaati hai (RocksDB ka
`max_successive_merges`). Read hamesha <= 16 versions.

### 3. Conflict rule
| Key par likha | Is txn ne wo key padhi? | Conflict check |
|---|---|---|
| sirf merge | nahi | **nahi** (blind commutative write) |
| merge | haan (point get ya scan range) | haan |
| put / delete | koi farak nahi | haan |
| kuch bhi, `last_writer_wins` table | koi farak nahi | nahi |

Skip hone wali keys bhi conflict history mein **likhi** jaati hain, isliye aam read-modify-write merge se takrata hai
(lost update nahi).

`modify` row dhoondhne ke liye padhta hai. Ye read tabhi read set se bahar hai jab statement sirf merge ho aur filter
sirf **primary key columns** dekhe. `stock > 0` jaisa filter value par faisla hai, to normal check (warna do txns baasi
value dekh kar stock negative kar dete). Padhne wali list scan range ke level par hai (thodi zyada conservative).
Wide-column table aur "set + merge ek saath" wala statement aam read-modify-write hai.

### 4. Append order = ts order (skip wali commits ke liye)
Pipelined commit mein ts 6, ts 5 se pehle WAL mein ja sakta tha. Do blind merges ek hi key par saath chalte hain, to
materialize adhoori chain dekhta, aur compaction base ke bina operand gira sakti thi. Isliye jo commit kisi key ka check
skip karta hai wo apne WAL append se pehle saare chhote ts ke **append** hone ka intezaar karta hai (fsync ka nahi).
Raft apply pehle se sequential hai.

### 5. Compaction
`CompactionSession` mein `process`/`finish` (default = purana `keep`). Watermark par/neeche ka sabse naya version merge
ho to use roka jaata hai, purane operands jama hote hain, base milte hi ek `Put` usi ts par likha jaata hai. Base na ho
to sab gira dete hain. Watermark ke upar ke versions jaise the. Operator register na ho to kuch nahi hataate.

### 6. Conflict mode
`TableSchema::conflict_mode` = `Strict` (default) | `LastWriterWins`, `Op::SetConflictMode` se. LWW schema format
version **2** likhta hai (strict aaj bhi 1); purana binary 2 ko mana karta hai. LWW table par secondary index mana
(do blind writers ki purani index entry baasi bach jaati).

### 7. Index wale columns par merge mana
Index entry purani value se banti hai; bina padhe use theek nahi kar sakte. Saaf error.

### 8. Cluster
`Op::Merge` enum ke aakhir mein joda (purane Raft log entries ka encoding nahi badla). Apply log order mein, to fold har
node par ek jaisa.

### 9. Metrics
`TxnManager::conflict_stats` / `ModelDb::conflict_report` / `Op::ShowConflicts`: table-wise ginti aur count-min sketch
(4 x 1024) se top 10 garam keys. Sirf conflict raaste par lock. Restart par reset.

## Seemayein
- Merge commit ek key par serialize hote hain (WAL lock waise bhi serial hai); har ek <= 16 versions padhta hai.
- `CREATE INDEX` aur usi column ke saath chal rahe merge ke beech wahi DDL/DML write-skew hai jo aam update aur
  `CREATE INDEX` mein pehle se hai; schema-lock aane par dono theek honge.
- `AddInt` overflow par `i64` seema par ruk jaata hai (commit ke baad error nahi de sakte).
- Har transaction ka read set (point keys + scan ranges) ab yaad rakha jaata hai; `max_txn_bytes` / memory budget
  mein nahi gina jaata. Read-only `Snapshot` ise jama nahi karta.
