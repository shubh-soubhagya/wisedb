# Performance: kahan se speed aayi

Pehle naapo, phir badlo. Baseline `cargo bench` se liya (criterion), har badlav ke baad dobara.

## 1. EveryN: har append par syscall nahi
Pehle har WAL append ke baad `flush` (= ek `WriteFile` syscall, ~5 us). `EveryN(n)` mein ab records BufWriter mein jama hote hain aur n-wen append par ek write + ek fsync. Sequential put 76k -> ~150k ops/s.
**Kimat:** process crash par bhi aakhri ~N-1 acknowledged writes ja sakte hain (pehle sirf power cut par). `EveryWrite` aur `OsDecides` waise hi rahe.

## 2. Block cache
Garam `get` ka kharcha: block ka `pread` syscall + 4 KB ka crc + parse. `BlockCache` (16 shards, har ka apna Mutex, LRU) crc-verified block ko `Arc<Vec<u8>>` mein rakhta hai. Key `(table id, block index)`: file ids kabhi dobara use nahi hote, to stale entry galat data nahi de sakti. Get 63k -> ~280k ops/s, scan 2x.
- Compaction aur `verify` (poori table padhna) cache **bypass** karte hain, warna ek compaction garam blocks nikaal deti.
- Default 32 MiB (`DbOptions::block_cache_bytes`), 0 = band.

## 3. Group commit (`EveryWrite`)
Har write par fsync sabse surakshit hai par fsync ~2.7 ms. Kai writers ek fsync baant sakte hain:
- Writer `write` lock ke andar record ko **memory buffer** (`pending`) mein daalta hai, MemTable apply karta hai, lock chhodta hai, aur durable hone ka intezaar karta hai.
- Jo pehle aaye wo **leader**: poora `pending` ek `write_all` + ek `sync_all` se, bina lock ke. Is dauran naye writers agle `pending` mein daalte rehte hain.
- Pehla try (file mein seedha likhna, sync alag thread se) fail hua: Windows mein fsync ke dauran appends ruk jaate hain, to batching hi nahi hui (479 sync / 480 write). Memory buffer se 120 sync / 480 write.
8 threads: ~365 -> ~1,430 ops/s.

## Kya nahi badla
Ek thread ka `EveryWrite` fsync-bound hai (~365 ops/s); group commit sirf concurrent writers ko batata hai. `wisedb-txn` ka commit lock abhi commits ko serialize karta hai, to transactions ko iska fayda nahi milta (agla kadam).
