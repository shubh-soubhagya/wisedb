# 0042: DDL aur concurrent writers ka conflict

## Context
`CREATE INDEX` apne snapshot ki rows ka backfill karta hai aur schema likhta hai. Saath chal raha writer purana schema
**padhta** hai aur row **likhta** hai. Dono alag keys likhte hain, to Snapshot Isolation ko koi takraav nahi dikhta
(write skew). Nateeja: row index mein nahi (range / ORDER BY / `==` use chhod dete), delete / update ho to index mein
bhoot entry, aur unique index mein duplicate. Merge write (purane schema se "column indexed nahi" validate hua) aur
`DROP TABLE` (anaath rows) mein bhi yahi. 0039 ne ise seema likha tha.

## Faisla: commit guards
Txn layer mein memory wala **guard** (key = table ka catalog key), data mein kuch nahi likhta:

| Call | Kaun | Commit fail kab |
|---|---|---|
| `guard_shared` | har row / wide / doc / merge write | mere snapshot ke baad schema badla |
| `guard_update` | har schema likhna (`Catalog::put_schema`) | mere snapshot ke baad schema badla |
| `guard_exclusive` | `create_index`, `drop_table`, `restore_data` | upar wala, **ya** koi shared writer commit ho gaya |

- Dono disha band: writer baad mein commit kare to wo haarta hai, pehle kar chuka ho to DDL haarta hai.
- `shared` vs `shared` kabhi nahi: writers aapas mein pehle jaise, merge ka conflict-free raasta bhi (merge sirf usi table
  ke DDL se takraata hai).
- `SetConflictMode` / `enable_ann` backfill nahi karte, isliye sirf `update`: wo writers ki wajah se fail nahi hote, par
  unse purane khule writers `Conflict` paate hain (uniform niyam: naya DDL bhoolne par bhi surakshit).
- **Vector index:** asli khatra nahi tha. Vector keys aur ANN log `vector_cols` se banti hain jo `CREATE TABLE` par tay hai;
  `enable_ann` sirf settings badalta hai aur graph storage se banta hai.
- Lock: guard `RwLock` (writers read lock, DDL write lock), check se ts record tak pakda; order guard -> conflict shards.
  Guard na maangne wale commit (raw KV, internal) koi lock nahi lete.
- History memory mein hi (restart par koi chalta txn nahi). DDL commit purani entries (`<= horizon`) saaf karta hai.
- Disk / wire format nahi badla. Raft apply ek-ek entry serial hai aur marker usi txn mein: apply ko guard conflict nahi
  ho sakta.

## Kyun ye, baaki kyun nahi
- **Writer catalog key ko apni write bana le:** ek table ke saare writers aapas mein takraate.
- **Poora read-set validation (SSI):** sirf is bug ke liye bahut mehenga, aur ulti disha (naya insert) ko range
  validation chahiye.
- **Online index build (write-only state, phir backfill):** sahi lambe samay ka hal, par kai transactions aur backfill
  vs writer ka apna protocol chahiye.

## Seemayein
- **Busy table par `CREATE INDEX` / `DROP TABLE` bhookha reh sakta hai:** backfill ke dauran ek bhi writer commit hua to DDL
  `Conflict` paata hai; client retry kare ya writes rok kar chalaye. Pehle ye "safal" hota tha par index adhoora.
- DDL ke aas-paas writers ko retry layak `Conflict` mil sakta hai (auto-commit merge ko bhi, jise pehle kabhi nahi milta tha).
- `ModelStore` ko diya `TableSchema` usi transaction ke snapshot ka hona chahiye. Purane transaction se bacha kar rakha
  schema object pakda nahi jaata (server har statement par andar se padhta hai).
- Benchmark: `bench_guard` (guard ke saath / bina commits/s).
