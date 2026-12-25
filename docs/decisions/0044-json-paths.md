# 0044: Nested JSON paths, contains, nested projection aur partial update (Day 54)

## Context
Filter sirf top-level field samajhta tha aur document badalne ke liye poora doc dobara insert karna padta tha. AI / app
data nested hota hai (`address.city`, `meta.tags[]`).

## Faisle

1. **Syntax language file se:** `[meta] path_sep`, `[operators] contains` / `exists` (teeno optional, purani files load
   hoti hain). `[index]` wale brackets fixed punctuation hain. Separator ke baad reserved word bhi key hai. Adhiktam 32
   segments. Push ke liye naya word **nahi**: Day 41 ka set-append operator (`{{KW_SET_APPEND}}`) hi push hai, to push
   set jaisa hai (jo value pehle se hai wo dobara nahi judti).
2. **Path param nahi ho sakta** (sirf value). Planning aur index choice (Day 55) ko path fix chahiye, aur user input se
   field chunna injection jaisa hai.
3. **`JsonPath`** (`wisedb-model::json_path`): `Vec<PathSeg>` (`Key` | `Index`). Day 55 yahi use karega.
4. **Filter semantics** (MongoDB jaisa): path gayab = match nahi; alag kism (string vs number) = match nahi, error nahi,
   relational JSON column mein bhi. `== null` sirf JSON `null` par sach (gayab path par nahi). `exists` JSON `null` par
   sach. `contains` sirf array par, scalar barabari (1 == 1.0). Object / array se `==` kabhi match nahi (top-level
   field jaisa pehle se). `not (...)` gayab path par sach hai. Relational table mein nested path sirf JSON column par;
   anjaana column / non-JSON column = error.
5. **Projection:** result column ka naam poora path; gayab = Null.
6. **Partial update = ek transaction mein read-modify-write.** Do txns ek row ke alag paths badlein to ek ko `CONFLICT`
   milta hai; koi update chupchap nahi khota. Row lock (Day 42) ke saath taaza locked value par lagta hai. Document par
   blind merge **nahi** (Day 41 operator row bytes samajhta hai, JSON nahi); relational ke poore column par blind merge
   pehle jaisa.
7. **Gayab raasta banta hai:** beech ke object / array apne aap (JSON `null` = gayab). Array mein index `len` = append,
   usse aage error (null padding nahi). Scalar ke andar jaana error: purana data overwrite nahi hota. `add` sirf integer,
   `max` / `min` sirf number-number ya string-string; galat kism par error (blind column merge jaisa chup nahi).
8. **Statement atomic:** pehle saari nayi rows banti hain, phir likhti hain. Ek row par error = statement ka kuch nahi.
   `a` aur `a.b` ek statement mein mana. `id` badal nahi sakta; poora `doc` insert se.
9. **Gehrai:** nateeja 127 level se gehra ho to mana (serde_json usse dobara padh nahi sakta).
10. **Value:** text literal JSON string hi rehta hai (parse nahi). Object / array likhne ke liye JSON param. `[1,2]`
    (vector literal) path ke andar mana, warna int chupchap f32 ban jaate.
11. **Encoding:** `Expr` (`PathCmp`, `Contains`, `Exists`), `Projection::Paths`, `Op::Update` sab enum ke aakhir mein.
    Seedhe column wale statements pehle wale variants hi banate hain, to purane Raft log entries waise hi padhe jaate
    hain (test). WAL / SSTable / manifest / snapshot format nahi badla. Cluster mein `Update` write hai (Raft se).

## Seemayein
- Nested path par index nahi (Day 55): filter = scan.
- `ORDER BY` aur `nearest` ke vector column mein path nahi.
- Array ke andar apne aap ghoomna nahi (`tags.name` array of objects par match nahi).
- Dot / space wali JSON keys likhi nahi ja sakti.
- `last_writer_wins` table par do partial updates row-level LWW hain (column modify jaisa).
- Rolling upgrade: purana node naye variants decode nahi kar sakta; naye syntax sab nodes upgrade ke baad.
