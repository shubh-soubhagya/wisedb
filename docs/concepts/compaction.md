# Compaction

## Problem
Har flush ek naya L0 SSTable banata hai. Overwrite/delete se purani values aur tombstones disk par jama hoti rehti hain, aur read ko har L0 table dekhni padti hai. Bina compaction ke disk aur read cost dono badhte jaate hain.

## Levels
- **L0:** seedhe flush se aayi tables. Aapas mein **overlap** kar sakti hain (same key kai mein). Newest pehle.
- **L1:** compaction ka output. Key ke hisaab se sorted, ek dusre se **overlap nahi**. Isliye ek key ke liye sirf ek table (binary search se).

## Kab
L0 mein `l0_compaction_trigger` (default 4) se zyada tables ho jaayein, ya `Db::compact()`.

## Kaise
1. Saari L0 tables + wo L1 tables jo L0 ki key range se overlap karti hain, `MergeIterator` se milao (L0 newest pehle, phir L1).
2. Output ~`target_file_size` (default 8 MiB) ki files mein todo; tombstones skip karo.
3. Manifest mein **ek atomic edit**: "remove A,B,C; add D,E" (fsync).
4. State swap (readers ko ek jhatke mein naya haal).
5. Purani files delete.

Crash kahin bhi ho: step 3 se pehle manifest purana hai (inputs live, outputs orphan, startup par hat jaate hain); baad mein naya hai (inputs orphan, hat jaate hain).

## Tombstone kab hat sakta hai
Jab neeche kisi purani value ke chhupne ka khatra na ho. L1 abhi sabse neeche ki level hai, aur snapshots abhi hain nahi, isliye hata dete hain. MVCC (Day 9-11) aane par yahan watermark dekhna hoga: koi active snapshot purana version dekh raha ho to wo bachana padega.

## Chalte readers
Reader `Arc<SsTable>` pakadta hai, isliye file delete hone par bhi uska iterator apni file padh leta hai.
