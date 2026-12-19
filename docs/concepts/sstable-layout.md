# SSTable: file ka layout (v2)

## SSTable kya hai?
**Sorted String Table**: MemTable bhar jaane par uska sorted data disk par ek file mein likha jaata hai. File **immutable** hai: ek baar likhi, phir kabhi badli nahi jaati. Naya data nayi file mein jaata hai.

KYON immutable: padhne wale ko lock nahi chahiye, crash par adhoori file ko fenk sakte hain, aur sequential likhna disk par tez hota hai.

## Layout

```
[ Data block 0 ][ Data block 1 ] ... [ Data block N ]
[ Index block ]
[ Bloom filter block ]
[ Footer (36 bytes) ]
```

| Hissa | Kya hai | Kyun |
|---|---|---|
| Data block (~4 KB) | `entries \| crc32 (4B)`. Entry: `key_len (4B) \| key \| tag (1B) \| val_len (4B) \| val` | Chhote tukde, taaki ek key ke liye poori file nahi padhni padti |
| Index block | `count`, har block ki `first_key`/`offset`/`len`, phir `last_key`, phir `crc32` | Binary search se pata chalta hai kaun sa ek block padhna hai; `last_key` se range ke bahar ki keys turant `None` |
| Bloom block | `k (1B) \| bits`, phir `crc32` | Key nahi hai to file padhe bina `None` ([bloom-filter.md](bloom-filter.md)) |
| Footer | `index_offset (8B) \| bloom_offset (8B) \| entries (8B) \| crc32 (4B) \| magic (8B)` | Reader pehle yahi padhta hai, isliye iski jagah fixed (file ka aakhir) |

`tag`: 1 = Put, 2 = Delete (tombstone, `val_len` = 0). Saare numbers little-endian.

## Checksums kyun (v2 mein naya)
Har hissa (har data block, index, bloom, footer) apne crc32 se bandha hai. Disk par bit rot ya adhoori likhai ho to padhte waqt `Corruption` error aata hai, galat data chupchaap nahi milta. Test mein file ka **har ek byte** alag-alag badla gaya: kharabi hamesha pakdi gayi.

crc sirf *entries* par hai, crc ke apne 4 bytes par nahi. `BlockMeta.len` mein crc ke 4 bytes shaamil hain.

## Magic number aur version
Footer ke aakhri 8 bytes ASCII `WISEDBS2`. `S2` = SSTable format v2. Day 4 ka v1 format (bina checksum) alag tha; wo files ab nahi khulti (koi production data nahi tha). Format badla to magic badlo.

## Ek key dhoondhna (`SsTable::get`)
1. Key `[first_key, last_key]` ke bahar? Turant `None`.
2. Bloom filter "pakka nahi" bole? `None`, disk nahi.
3. Index par binary search: sabse badi `first_key <= key` wala block.
4. Sirf wo ek block padho (~4 KB), crc check karo, usme dhoondho.

## Blocks 4 KB par band kyun, aur entry kabhi do blocks mein kyun nahi bantti
Block tab band hota hai jab uska size `>= block_size` ho jaaye, entry add hone ke **baad**. Isliye block thoda bada ho sakta hai (ek entry jitna). Bahut badi entry (jaise 20 KB value) apna alag bada block le leti hai. Isse ek entry ke liye do block nahi padhne padte.

`block_size` badalne ka asar: bada block = chhota index (kam RAM), par har lookup mein zyada bytes padhne padte hain.

## Tombstones SSTable mein kyun likhte hain
Neeche ki purani SSTable mein wahi key ho sakti hai. Tombstone na ho to wo purani value wapas dikh jaayegi. Tombstone tabhi hat sakta hai jab wo sabse neechi level par pahunch jaaye (compaction, Week 2).

## Crash-safe likhna
File pehle `naam.tmp` mein likhte hain, `sync_all` karte hain, phir rename. Isse crash par adhoori file kabhi asli naam par nahi dikhti.

## Padhne ki suraksha
Reader file par bharosa nahi karta: har length bounds-check hoti hai, index ki keys sorted hain ya nahi dekhta hai, aur count ko bytes se compare karta hai (taaki jhoote `count = 4 billion` se bada allocation na ho). Kharab file par panic nahi, sirf `Corruption`.

## Positional reads (threads)
Reader file ko `read_at` (unix) / `seek_read` (windows) se padhta hai, jo file ka cursor nahi chhoota. Isliye `Arc<SsTable>` ko kai threads bina `Mutex` ke use kar sakte hain.
