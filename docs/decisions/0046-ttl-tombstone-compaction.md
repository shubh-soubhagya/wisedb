# 0046: TTL aur tombstone-heavy compaction (Day 51)

## Context
Data ko apne aap expire karna hai (sessions, events), aur delete-heavy ranges mein scan ko tombstones par waqt nahi
ganwana chahiye. Sirf level score dekhne wali compaction chhoti, tombstone se bhari file ko kabhi nahi chhooti.

## Faisle

### 1. TTL MVCC value ka hissa hai
Naya value tag 3: `[3][1 (TTL format version)][expire_at u64 LE][value]`. Tags 0/1/2 jaise the, to purana data waise hi
padha jaata hai; WAL format nahi badla. Purana binary tag 3 par saaf error deta hai.
- Expired = delete: neeche ka purana version wapas nahi dikhta.
- Index, inverted index aur vector entries par wahi `expire_at` likha jaata hai jo row par, isliye har read path bina
  alag jaanch ke unhe chhupaata hai. Baad mein bana index (backfill) row ki expiry copy karta hai.
- Update / upsert / merge purani expiry rakhte hain. Sirf insert nayi expiry deta hai: `insert ttl`, warna table default.

### 2. Har transaction ka "abhi" ek hi
Waqt begin par tay hota hai aur pin rehta hai: transaction ke beech mein row gayab nahi hoti. Ghadi inject hoti hai
(`MvccDb::set_clock`), tests mein sleep nahi.

### 3. Compaction kab physically hataati hai
Horizon = `min(ghadi, sabse purane chalte transaction ka waqt, ceiling)`. Horizon se pehle expire hui value compaction
mein MVCC tombstone ban jaati hai, phir aam watermark / bottommost niyam. Watermark ka alag intezaar nahi: purane
snapshot ko pin bachata hai.

### 4. Raft: waqt log se aata hai
Leader `Command::now` likhta hai; state machine `now = max(pichhla, cmd.now)` chalati hai aur marker mein rakhti hai.
Har replica apni ghadi alag hone par bhi wahi faisla leta hai, aur naye leader ki peeche ghadi waqt ko wapas nahi le
jaati. Ceiling = aakhri apply hua waqt, to peeche chal rahe node ka data samay se pehle nahi hatta. Snapshot mein
`version = 1`, expiries aur cluster ghadi; purana snapshot (bina fields) padha jaata hai, naya version error.

### 5. SSTable v3 sirf zaroorat par
Tombstone ya expiring entry wali table hi v3 (`WISEDBS3`, 44-byte footer, props block: version, tombstones, expiring,
min/max expire_at, CRC) likhti hai. Baaki files byte-byte v2 jaisi. v2 padhi jaati hai.

### 6. Teen extra compaction jobs
- **Drop**: poori file mar chuki (saari entries expiring/tombstone, `max_expire_at <= horizon`, neeche koi purana
  overlapping data nahi): bina padhe/likhe hata do. TWCS mein poora purana window isi se jaata hai.
- Phir strategy ka apna picker.
- **Tombstone**: (tombstones + expired estimate) / entries > `--tombstone-ratio` (0.2) aur file
  `--tombstone-min-age-secs` (600) se purani. Ek file rewrite (ya neeche data ho to ek level neeche). `0` = band.

Metrics: `expired_dropped`, `expired_files_dropped`, `tombstone_compactions`, `tombstones_skipped_per_scan` (histogram);
ek scan 1000 se zyada skip kare to warn log.

## Seemayein
- Expired vectors in-memory HNSW graph mein rebuild tak rehte hain; search beam chaudi karke bharpai karti hai.
- Recovery mein flush hui L0 files (filter lagne se pehle) par properties nahi hoti.
- Scan histogram sirf skip hui deleted/expired keys ginta hai, purane versions nahi.
- Khaali pada cluster data tabhi physically hataata hai jab agla write ceiling aage badhaaye.
- Purana binary v3 SSTable aur tag 3 value nahi khol sakta; rolling upgrade mein TTL tab tak use na karein jab tak saare
  nodes naye na hon (purana node snapshot ki expiries chupchaap chhod deta).
- Expiry bachaane ke liye upsert / modify ek extra lookup karte hain; TTL wala snapshot dump har key par point lookup.
- Raw KV put par TTL nahi. Leader ki ghadi bahut aage ho to cluster ka waqt aage hi reh jaata hai.
