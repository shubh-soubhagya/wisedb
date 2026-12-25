# 0039: Range + composite secondary index, ORDER BY via index (Day 52)

## Context
Secondary index sirf ek column aur sirf `==` samajhta tha. Range, ORDER BY aur "user ke latest N" ke liye poori table
padhni padti thi, aur unique constraint tha hi nahi.

## Faisle
1. **Key layout wahi, bas lamba:** `05 index_id enc(c1) enc(c2) ... enc(pk)`. Descending column ke bytes ulte. Single
   ascending index ki keys pehle jaisi hi byte-by-byte hain, isliye koi data migration nahi.
2. **Catalog format v2** sirf tab likha jaata hai jab schema mein composite / desc / unique index ho; baaki v1 hi.
   v1 aur v2 dono padhe jaate hain. Purana binary v2 par error deta hai (fields chupchap ignore karke index kharab
   nahi karta).
3. **Range = `[start, end)`** (`KeyRange`): kuch leading columns `==`, agle column par lower / upper. Desc column par
   bytes mein seemayein palat jaati hain. Primary key par bhi yahi (pk prefix scan).
4. **Planner niyam-adharit** (stats Day 56): poori pk -> get; warna (poora unique match, `==` columns ki ginti, range,
   ORDER BY mel, pk) ke hisaab se sabse achha path. Sirf ORDER BY ke liye index tabhi jab `limit` ho.
5. **ORDER BY:** path ka order mel khaye to sort nahi, lazy pipeline `limit` par ruk jaati hai. Warna sort, aur
   `limit` / page ho to sirf utni hi rows yaad (top-k), `work_mem` ke andar. Reverse scan nahi hai: ulti disha chahiye
   to index mein `desc` column banao.
6. **Cursor pagination:** resume key = index entry ki key, ya sort wale plan mein sort key (order columns + pk). OFFSET
   kahin nahi.
7. **Null:** ascending mein sabse pehle, descending mein sabse aakhir (index encoding aur sort dono mein ek jaisa).
8. **Float zero:** tulna mein `-0.0 == 0.0` par keys alag hain, isliye zero wali shart hamesha dono ko dhakne wali
   range banti hai.
9. **Unique:** key = `index_id + values` (pk ke bina), value = pk. Duplicate value = wahi key, to concurrent txns ko
   MVCC write-write conflict rokta hai. Kisi column mein Null ho to pk key mein judta hai (kai Null chalte hain,
   Postgres jaisa). Jaanch row likhne se PEHLE hoti hai. Violation = `ModelError::UniqueViolation` -> `INVALID`.
10. **Language:** `le` / `ge` / `between` operators aur `[ordering] asc / desc` optional hain (purani language files
    load hoti rehti hain). Naya slot kind `order_list`; unique ke liye `index = "unique"` wala command.

## Seemayein
- Stats nahi: chaudi range par index ke random lookups full scan se mehenge ho sakte hain (Day 56 cost planner).
- Sort wale cursor ka har page source dobara scan karta hai (memory chhoti, CPU O(N) per page).
- ORDER BY mein barabar values ka aapsi order plan par nirbhar hai (index: baaki index columns phir pk; sort: pk).
  Pakka order chahiye to ORDER BY mein unique column bhi do.
- Document field sort mein numbers f64 ban kar tulna hote hain.
- Purana gap ab zyada maayne rakhta hai: index banate waqt chal rahi doosri transaction ki insert us index mein nahi
  aati (schema read par conflict detection nahi). DDL ko writes ke saath mat chalao. **(0042 mein band hua: commit guards.)**
