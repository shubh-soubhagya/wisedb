# 0047: Table stats, cost-based planner aur EXPLAIN (Day 56)

## Context
Planner niyam-adharit tha: index ka `==` hamesha jeet-ta tha, chahe value 99% rows mein ho. Secondary index inverted
index se hamesha aage tha. Hybrid search ki PreFilter seema tay (1000 rows) thi.

## Faisle
1. **Stats** (`wisedb-model::stats`): table ki rows aur average row size; pk aur secondary index ke har column ke liye
   NDV (HyperLogLog, 4096 registers), nulls, min / max, 64-bucket equi-depth histogram aur sabse aam values (skew ke
   liye histogram akela kaafi nahi). Inverted index ke liye entries, alag terms aur sabse aam terms. Histogram 30,000
   rows ke reservoir sample se (memory bandhi), NDV / min / max poore data se.
2. **Storage:** key `01 "stat" table_id`, value `version (1) + JSON`. Naya format hai, purana koi data nahi badalta;
   stats na hon to planner purane niyam hi chalata hai. Catalog range mein, to Raft snapshot mein jaata hai.
3. **`ANALYZE`** (`Op::Analyze`) aam write hai: transaction ke saath commit / rollback, cluster mein Raft log se. Uska
   scan read set mein nahi jaata (warna har saath chalta writer use `Conflict` deta).
4. **Auto-analyze:** pichhle analyze ke baad `max(1000, rows/10)` rows badlein to background thread. **Nateeja sirf memory
   mein**, storage mein nahi: background write chal rahe `DROP` / Raft apply se write-write conflict bana sakta tha
   (ek node par apply fail = replicas alag). Restart par pichhle `ANALYZE` wale stats rehte hain.
5. **Cache:** decode hue schema / stats tabhi use hote hain jab storage ke bytes wahi hon. Har baar point read hota hai,
   bas JSON decode bachta hai. Version-number invalidation nahi chuna: purana snapshot naya schema dekh leta.
6. **Cost** (`wisedb-exec::cost`): padhe jaane wale blocks + rows ki CPU; index / inverted ki har row par alag point
   lookup mehnga. `limit` aur order mel khaaye to scan jaldi rukta hai; warna sort ki cost. Primary key puri mili to
   tolte hi nahi.
7. **Stats na hon** (kabhi analyze nahi, ya 0 rows) to Day 52-55 wale niyam bina badle.
8. **Hybrid:** PreFilter seema `sqrt(ef * 16 * rows)` (dono raston ke distance-computations ki barabari); stats na hon to
   1000 jaisa pehle.
9. **`EXPLAIN`** (`Op::Explain`, naya slot kind `statement`): sirf fetch / nearest. Statement chalta hai, ek row
   `plan, estimated_rows, actual_rows`. Stats na hon to andaaza `Null`.
10. **Locks:** planner sirf maujooda raston mein se chunta hai. Scan wale raste (`SeqScan`, `PkPrefix`, `PkRange`) locked
    rows ki abhi ki value `Txn::scan` se dekhte hain; inverted `locked_keys` jodta hai.

## Seemayein
- Sirf pk / index columns ke stats; baaki column ki shart ka andaaza tay (`==` 10%, range 33%).
- Columns ko azaad maana jaata hai (correlated shartein andaaza bigaad sakti hain).
- Range andaaza bucket jitna mota (~1.5% rows).
- `ANALYZE` poori table ek snapshot par padhta hai; badi table par der tak GC watermark rukta hai.
- Cost ke constants naape hue nahi, andaaze hain (benchmark baad mein).
- Wide-column mein sirf row count; planner ke paas wahan chunne ko kuch nahi.
- `and` mein secondary aur inverted index ka intersection ab bhi nahi: cost dono mein se ek chunta hai.
