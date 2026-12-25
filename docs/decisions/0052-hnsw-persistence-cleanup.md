# 0052: HNSW graph ki checkpoint file, aur deleted nodes ki safai (Day 61)

## Faisla
- **Ek file har vector index ki:** `<data dir>/ann/<index_id>.hnsw`. Format version byte, phir sections (META, NODES,
  LINKS0, UPPER, KEYS, VECTORS, END), har ek par crc32. Vectors bhi file mein: storage se load ke waqt wahi snapshot
  dobara padhna mushkil hai (update ho chuke purane nodes ke vectors raaste ke liye chahiye). Kharcha: disk par do copy.
- **File sirf cache hai.** Load par index id, dim, metric, params (`m`, `ef_construction`, seed), epoch, ts, trim ka
  nishaan, crc aur graph ke niyam jaanche jaate hain. Kuch bhi galat: warning + storage ke vectors se poora build.
- **Kab:** 50,000 badlav (ya graph ka 10%, jo bada) ya 5 minute; do checkpoints ke beech pichhle ke waqt ka 20 guna
  aaram. `ModelDb::set_ann_checkpoint` se badalta hai. Server flag nahi.
- **Kaise, bina searches roke:** (1) indexer ka `maint` lock lekar badalne wala hissa (deleted, links, keys) `.tmp` mein;
  (2) lock chhod kar vectors 1 MB ke tukdon mein (wo kabhi nahi badalte); (3) fsync, **WAL fsync**, rename, folder sync.
- **WAL fsync kyun:** `Async` commit file mein pahunch kar power cut mein WAL se kho jaaye to wahi ts naye commit ko
  milta, aur replay use "lag chuka" maan leta.
- **Replay:** `last_applied_ts` ke baad ke badlav Day 36 ke index log se; tab tak search unhe delta se padhti hai.
- **Log trim checkpoint se aage nahi jaata.** Do parat: trim ki seema disk wali file ka ts (graph load na hua ho tab
  bhi), aur trim usi transaction mein likhta hai ki kis ts tak ka log gaya. File usse purani nikle to rad.
- **Restore / snapshot install:** restore ka transaction ek `epoch` badhata hai; doosre epoch ki file rad. File hatana
  commit ke baad hota hai, isliye beech ke crash ko epoch hi pakadta hai.
- **Drop table / index settings badalna:** graph aur file commit ke **baad** hatte hain (rollback par nahi). Beech ke
  crash se bachi file agli baar khulte hi catalog dekh kar saaf. `.tmp` files bhi.
- **Cleanup:** deleted > 20% (kam se kam 1,000 nodes): storage se naya graph (aadhe cores), purana search aur inserts
  sambhalta rehta hai, log se barabari, phir swap. Neighbour repair nahi chuna: poora build recall ki guarantee ke
  kareeb hai, aur TTL se expire hue vectors bhi nikal jaate hain.
- **Insert search ko nahi rokta:** insert do hisson mein, `plan_insert` (beam search + heuristic, read lock) aur
  `finish_insert` (sirf memory likhna, write lock). Graph pehle jaisa hi banta hai.
- **Load ki peak RAM (0051 ki kami) theek:** scan se vector seedha graph ke buffer mein; alag list nahi.
- Tuned `ef` aur `rows` file mein: restart par dobara tune nahi.

## Dhyan dene wali baatein
- Cleanup ke dauran RAM mein do graph hote hain; naya wala swap tak memory budget mein nahi ginta.
- Vector buffer `Vec` hai: badhte waqt dugna hokar copy hota hai, aur wo write lock mein. Bade index par ye ek insert
  lamba ho sakta hai (kam baar). Theek karna: chunked buffer.
- Expired (TTL) vectors deleted ratio mein nahi ginte: sirf unki wajah se cleanup shuru nahi hota.
- Band karte waqt checkpoint nahi: agli baar replay thoda lamba.
- Restart ke baad kisi index par search aaye bina 2 lakh badlav ho jaayein to uski file chhod di jaati hai (warna log
  badhta rehta); tab agli search poora build karti hai.
- Ek hi upkeep thread: ek bade index ka cleanup doosre indexes ke checkpoint ko der karta hai.
- Vector table par `ModelTxn` ke bina (`ModelStore` seedha) likhe vectors log mein nahi jaate, aur ab restart bhi unhe
  graph mein nahi laata: uske baad `drop_ann_indexes()` zaroori (file bhi hatata hai).
- Beech mein Day 61 se purana binary chalaya to wo log bina nishaan ke trim karta hai: tab wapas aane se pehle `ann/`
  folder hata do.
