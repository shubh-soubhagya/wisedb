# 0057: Cluster transaction mein read aur conflict check

0022 (statement replication) aur 0023 ke upar. Pehle cluster mein `Begin .. Commit` ke andar read mana tha, to safe read-modify-write ho hi nahi sakta tha (bahar padh kar andar likhne par lost update).

## Faisle

1. **Read leader par, STRONG** (read barrier), writes se **pehle**. Buffered writes apply se pehle kahin nahi hote, isliye write ke baad read saaf `INVALID` (purana data dikhane se behtar). Sirf `fetch`, `aggregate`, `kv get`; ANN search har node ke apne graph par hai, dobara jaanchne layak nahi.
2. **Check = padhi hui storage keys / ranges + unke content ka 128-bit hash** (xxh3). `Commit` par ye `Op::CheckReads` ban kar writes ke **pehle**, usi atomic command mein jaate hain. Apply par har replica dobara hash karta hai; farak ho to poori command `CONFLICT` aur kuch nahi likha jaata.
3. **Kyun content hash, na ki ts ya query dobara chalana:** commit ts har node par alag hai (MVCC ts = log index nahi); query dobara chalane ka nateeja planner ke node-local stats par nirbhar ho sakta tha, yaani replicas ka faisla alag. Stored bytes aur command ki ghadi (`now`, TTL ke liye) sab par ek hain.
4. **Read-only transaction** log mein nahi jaati: barrier ke baad leader ek snapshot par sab check jaanchta hai.
5. **`StaleRead` node-local error nahi:** wo command ki deterministic "fail" hai, node fail-stop nahi hota.
6. **Seema:** check hone wala data `--max-txn-bytes` mein ginta hai (apply isko serially dobara padhta hai).

## Nateeja (isolation)

Jis transaction ne padha hai wo serializable hai: commit ke waqt uske saare reads wahi hain (phantoms samet, kyunki poori scanned range hash hoti hai), aur writes usi point par atomic lagte hain. Leader badalna safe hai: faisla log ke andar ke data par hai, leader ki memory par nahi. Purane leader par commit `NOT_LEADER` aur buffer gaya (client dobara chalaye). Bina read wali transaction ka bartaav pehle jaisa.

## Row locks cluster mein: mana hi

Lock leader ki memory mein hota; apply ko wo rok nahi sakta (rokne se replicas alag ho sakte hain) aur auto-commit writes use dekhte hi nahi. Sahi banane ke liye lock ko replicated state banana padta (lock/unlock log entries, expiry, deadlock detection deterministic). Isliye `INVALID` hi; hot counters ke liye merge operators, baaki ke liye conflict par retry.

## Seema

- Hot key par optimistic retry (conflicts badhte hain).
- Bade scan ko transaction mein padhne par apply bhi wahi scan dobara karta hai (state machine serial): throughput par asar **naapa nahi**.
- Range poori hash hoti hai, chahe `limit` pehle ruk gaya ho: kuch jhoothe conflicts ho sakte hain (galat commit nahi).
- Streaming / cursor transaction ke andar pehle jaisa nahi.

## Format

Raft log mein naya `Op::CheckReads` variant (aakhir mein). Purani entries waise hi decode hoti hain. Purana binary naya entry decode nahi kar sakta, to check ke bina apply nahi karta, ruk jaata hai: rolling upgrade mein saare nodes badalne se pehle cluster transaction ke andar read use na karein.
