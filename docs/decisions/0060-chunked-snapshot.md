# 0060: Checkpoint aur tukdon mein snapshot

0022 (Raft) ke upar. Pehle snapshot poore database ka JSON tha: leader ki RAM mein ek saath banta, 256 MB ke ek gRPC message mein jaata, aur 256 MB ke baad naya node jud hi nahi sakta tha.

## Faisle

1. **`Db::checkpoint(dir)` = ek lamhe ki tasveer.** Write lock ke andar sirf: saari families ke memtable badlo, live SSTables pin karo. Files banana (hard link, na ho to copy) aur memtables ko SSTable likhna lock ke bahar. Har batch ek hi baar mein saari families mein jaata hai, isliye Raft ka apply marker data ke saath hi katta hai. Manifest sabse aakhir mein likha jaata hai aur `<dir>.partial` rename hota hai: aadha checkpoint kabhi checkpoint nahi dikhta.
2. **Pin = refcount.** Compaction pinned file ko live set se hata deti hai, par disk se file aakhri pin chhootne par jaati hai. Crash ho to startup par anaath files waise hi saaf hoti hain.
3. **Swap folder rename se nahi, manifest se.** Plan mein "purana dir rename, naya rename" tha. Windows par khuli file wala folder rename nahi hota, aur do rename ke beech crash par koi database hi nahi bachta. Isliye aayi hui SSTables **usi folder** mein naye ids se aati hain, aur `CURRENT` ka ek atomic rename faisla karta hai. Us se pehle crash = poora purana data (nayi files anaath, startup par hatti hain); baad mein = poora naya (purani files anaath).
4. **Chalte handles.** `TxnManager` ka ek generation number swap par badhta hai. Purani transaction / streaming read ka har engine read ke **baad** aur commit ki shuruaat mein check: badla ho to `Replaced` (client ko `CONFLICT`, dobara chalao). Isliye purane aur naye data ka mel kabhi client tak nahi jaata. Commit ts counter naye data ke `LAST_TS_KEY` aur purane counter mein se bade par jaata hai: naya leader kabhi purana ts dobara nahi deta.
5. **Vector index.** Checkpoint mein `ann/` ki files bhi link hoti hain. Lagate waqt purani graph files data ke commit se **pehle** hatti hain, taaki naye data par purana graph kabhi na khule. File na mile ya kharab ho to graph rows se dobara banta hai (sahi, bas dheema).
6. **Wire.** `snap_begin` (meta, files ke naam, size, manifest), `snap_chunk` (29 byte header: version, session, file, offset, file crc, tukde ka crc; phir data), `snap_end`. Ek waqt par ek tukda (default 1 MiB, adhiktam 4), isliye RAM dono taraf database ke size par nirbhar nahi.
7. **Peer par bharosa nahi.** File ke naam ek chhoti list ke dhaanche se milne chahiye (path, `..`, drive kuch nahi chalta); files, manifest aur begin message ki ginti/size ki seema; offset wahi chalega jiska intezaar hai. Tukde ka crc, poori file ka crc, phir har SSTable ka `verify` (saare block), phir marker == bheja hua `last_log_id`. Tab hi swap.
8. **Alag connection.** Snapshot ke messages har peer ke liye apne gRPC channel par, wahi token / mTLS. Heartbeats uske peeche line mein nahi lagte.
9. **Checkpoint tabhi banta hai jab bhejna ho.** Raft ka "snapshot" ab sirf meta hai (log purge ke liye); files `full_snapshot` par, state machine ke task ke bahar banti hain.
10. **Log purge rukta hai** jab tak koi peer catch up kar raha ho: warna lambe transfer ke baad log aage kat chuka hota aur snapshot dobara, hamesha. `snapshot_idle_ms` (60 s) tak **nayi** pragati na ho to rok hatti hai: rok tabhi shuru hoti hai jab peer ne `snap_begin` maana ho, aur sirf tab badhti hai jab usi checkpoint mein pichhli koshishon se aage pahunche. Pehle har koshish ki shuruaat hi pragati ginti thi: ek band node ke retries leader ka log hamesha rok dete the (poore test run 2 mein pakda, `a_dead_peer_does_not_stop_the_log_purge`).
11. **Toota transfer.** Agli koshish mein jo files poori aa chuki thin wo dobara nahi jaatin (usi checkpoint ki). 60 s chup rahe to dono taraf ka folder hat jaata hai, aur startup par bhi (`<db>/snap/`).
12. **`--join` ki 300 s seema** ab pragati ke saath khisakti hai; bada database usme na aaye to join fail nahi hota.

13. **Install ke waqt background kaam.** Install saari families ke compaction lock aur `flush_gate` pakadta hai: aadha flush purani table ko naye manifest mein jod deta. Jo compaction purane lock ka intezaar kar rahi thi wo lock milne par dobara jaanchti hai ki lock abhi bhi us family ka hai (`ctl_current`), warna kaam chhod deti hai.
14. **`--join host:port`** ab bina `http://` ke chalta hai (README mein yahi likha tha, par pehle har koshish "transport error" deti thi). Scheme is node ki peer TLS setting se.

## Alag version wale nodes

| leader | lene wala | kya hota hai |
|---|---|---|
| purana | naya | JSON snapshot aata hai, pehle jaisa lagta hai |
| naya | purana | "anjaana rpc kind" par leader usi checkpoint se JSON banata hai, 64 MiB tak; us se bade par saaf error: pehle us node ko upgrade karo |
| naya | us se bhi naya format | version byte par saaf error |

## Format

- Snapshot stream version 1 (`snap_begin` ke JSON mein aur har tukde ke pehle byte mein). Purana JSON snapshot (bina version = 0, ya 1) padha jaata hai.
- Manifest aur SSTable ka format nahi badla.

## Seema

- Har baar **poora** database jaata hai; nodes ke beech antar (delta) nahi. "Incremental" sirf tooti koshish aur hard links tak hai.
- Tukde ek ke baad ek jawab ka intezaar karte hain: door wale network par raftaar = tukda / RTT.
- Peer catch up kar raha ho to leader ka log badhta hai.
- Disk ki khaali jagah pehle se nahi jaanchi jaati. Lete waqt disk bhare to transfer fail aur folder saaf, database waise hi. Bilkul aakhri kadam (manifest likhna) par bhare to node purane data ke saath ruk jaata hai; restart par theek khulta hai.
- Swap ke dauran writes rukti hain, aur us node ki khuli transactions / cursors `CONFLICT` paati hain (follower par sirf EVENTUAL reads).
