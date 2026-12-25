# 0045: JSON paths aur array elements par inverted index (Day 55)

## Context
`meta.tags` mein `'travel'` ya `author.id == 7` jaisi shart poori collection / table scan karke JSON parse karti thi.

## Faisle
1. **Key:** `08 index_id enc(path) enc(value) enc(pk)`, value khaali. Path mein har array index ek hi "koi bhi element"
   segment hai: array ka har element alag entry (multikey), `contains(tags, v)` = path `tags[]` par `v`, aur `tags[0] == v`
   bhi wahi entry (candidate).
2. **Index sirf candidates deta hai, filter rows par dobara lagta hai.** Isliye number f64 ban kar (1 == 1.0) aur string ke
   pehle 256 bytes hi key mein: key chhoti rehti hai aur nateeja phir bhi sahi.
3. **Definition:** `{column?, path?}`. Path na ho = saare scalar paths; path ho = wahi path aur uske array elements.
   Path ke beech ka array apne aap nahi khulta (0044 jaisa): `items[0].name` likh kar index banao.
4. **Maintenance usi transaction mein, sirf diff:** jo term gaya wo delete, jo naya wo put. Row / doc key har write mein
   likhi jaati hai, to ek row ke do writers wahin takraate hain. Index na ho to document insert pehle jaisa blind put.
5. **DDL:** backfill + schema ek transaction, `guard_exclusive` (0042). Schema **format 3** sirf tab jab inverted index ho;
   v1 / v2 pehle jaise padhe jaate hain, purana binary v3 par saaf error deta hai.
6. **Merge (0038):** inverted-indexed column par blind merge mana. Andar ke path ka update read-modify-write hai, chalta hai.
   `last_writer_wins` table par index mana.
7. **Row locks (0040):** locked row ki badalti entries bhi lock karke likhi jaati hain. Padhte waqt is transaction ki locked
   rows hamesha candidates mein judti hain (`Txn::locked_keys`): unki value snapshot se nayi ho sakti hai, to snapshot wala
   index akela unhe chhod deta.
8. **Planner (stats Day 56):** `==` (document field / nested path) aur `contains`; `and` = sorted pk lists ka merge-join
   (ek shart bhi index wali ho to kaafi), `or` = union (dono chahiye); `not` / range / `exists` se nahi. Pk / doc id pehle,
   phir `==` wala secondary index, phir inverted, phir sirf-range / sirf-order / full scan. Nateeja pk order mein (scan
   jaisa), lazy, `limit` par ruk jaata hai. Lambi list mein door ki entries padhe bina seek.
9. **Relational column par `==` index se nahi:** JSON column ko literal se compare karna pehle se error hai; index use
   khaali nateeja bana deta.
10. **Language:** `[commands.*] op = "CreateIndex", index = "inverted"`, naya slot kind `path` (optional command: purani
    files load hoti hain). `IndexKind::Inverted` enum ke aakhir mein.
11. **Nearest:** filter ke matching pks ab planner se (yaani inverted index se) aate hain; PreFilter / FilteredAnn wahi.

## Seemayein
- Stats nahi: bahut aam value (jaise har doc ka tag) par index ke point lookups full scan se mehenge ho sakte hain (Day 56).
- `and` mein secondary index wali shart ho to inverted index intersection mein nahi judta.
- Index build ek transaction hai: bahut badi collection par memory / `max_txn_bytes`, aur busy table par `Conflict` (0042).
- Inverted index hatane ka command nahi (table drop par hat jaata hai).
- Range (`>`, `between`) aur `exists` index se nahi.
