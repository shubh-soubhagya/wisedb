# 0002: WAL ke design faisle

**Status:** Accepted (Day 3)

## 1. Replay ke baad adhoora tukda hata do
> **Day 6 update:** ab `Db::open` WAL ko kaatne ki jagah replay ka data nayi SSTable mein flush karke purane WAL hata deta hai ([decisions/0004](0004-lsm-engine-design.md)). Niche ki wajah wahi hai.

**Kyun:** warna crash ka adhoora aakhri record file mein pada rehta aur naye records uske baad likhe jaate. Agle replay mein wo "bad crc, uske baad sahi data" dikhta aur galat se `Corruption` ban jaata. (Test: `torn_write_loses_only_the_last_record`.)

## 2. Har `append` ke baad `flush()`
**Kyun:** `BufWriter` ka buffer process ke saath marta hai. `flush()` data ko OS ko de deta hai, jisse process crash par data nahi khota. `sync_all` (power-cut safety) `SyncMode` se tay hota hai.
**Nuksaan:** `BufWriter` ka faida ab kam hai (record ek hi `write_all` mein jaata hai). Spec mein `BufWriter` tha, isliye rakha.

## 3. Aakhri record ka bad crc = torn write, beech ka bad crc = Corruption
**Kyun:** crash sirf file ke **aakhir** ko adhoora chhod sakta hai. Bad crc ke baad bhi sahi record ho, to wo crash se nahi hua.
**Seema (jaanbujh kar):** ye check bad record ki `len` field par bharosa karta hai. Agar `len` hi kharab ho jaaye, to record "adhoora" jaisa dikh sakta hai aur uske baad ka data chup-chaap chhut sakta hai. Ise pakadne ke liye har record ke beech resync marker chahiye hota, jo abhi nahi hai.

## 4. Lock WAL append aur MemTable apply dono ke beech
**Kyun:** do threads ek hi key likhein to WAL order aur MemTable order same hona chahiye, warna reopen ke baad alag value aa sakti hai. (Test: `concurrent_writes_survive_reopen`.)

## 5. Live write aur replay dono `apply_record` use karte hain
**Kyun:** ek hi code path, to "jo likha wahi replay hua" ki guarantee code mein hi hai.

## 6. `Db::scan` abhi saara nateeja `Vec` mein leta hai
**Kyun:** `Engine::scan` ka iterator `+ '_` hai (sirf `&self` se bandha), par `MemTable::range` `start`/`end` ko bhi borrow karta hai. Vec banane se wo borrow khatam ho jaata hai. Badi range par ye memory leta hai; SSTable ke saath is par dobara sochenge.

## 7. Poisoned lock `Corruption` error deta hai
**Kyun:** agar koi thread WAL lock pakde hue panic kare, to WAL ki haalat (shayad adhoora record) nahi pata. Isliye aage likhna surakshit nahi.
