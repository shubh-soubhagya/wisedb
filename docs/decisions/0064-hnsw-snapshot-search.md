# 0064: HNSW search transaction ke snapshot par sahi

## Kya galat tha (29a7eeb par test se dohraya)
Graph taaza commits ka hota hai, snapshot kisi bhi waqt ka. `vector_search_ann`, `hybrid_search` aur `checked_search` graph se beam bhar
kar phir snapshot par jaanchte the. Isse jawab sirf chhota nahi, **galat rows** wala aata tha:
- paas wali rows door chali gayin par graph mein (delta), ya apni uncommitted write mein: beam unhi se bhar jaata, `k` poore dikhte;
- rows snapshot ke baad paas aayin: beam unse bharta, aur snapshot par wo door hain;
- rows snapshot ke baad delete / update hui: purane snapshot ko milti hi nahi, bina kisi ishaare ke.

## Faisla
IVF wala niyam (decision 0059) HNSW par bhi, usi code se (`ann_search.rs`):
- teeno tarah ki rows ke nodes beam mein nahi gine jaate (raaste ke liye chalte hain), aur alag se snapshot ke vector par jaanchi jaati hain.
  Aam haal (koi aisa node nahi, naye inserts samet) mein koi filter hi nahi lagta;
- "`k` mile?" sirf graph ki ginti se. Kam hon to beam double, graph ke tukde hon to exact;
- index ko snapshot ke baad ke badlav yaad na hon (4,096 tak yaad) to commit log se poochho (naya: IVF ko bhi faayda, jaise index usi
  transaction ke dauran bana). Log bhi trim ho chuka ya badlav zyada hon to exact scan / matching list.
- `checked_search` ka Day 63 wala niyam bacha hai: purane snapshot par `k` se kam mile to `None`.

## Kami
- Bahut purana snapshot + bahut badlav: har search poora scan. Sahi par dheemi.
- Delta mein bahut saare **updates** hon to har dekhe gaye node par ek hash lookup.
- Naapa / badla nahi: f32 par sirf aakhri `k` ko storage se jaanchna (alag kaam).
- Alag purani kami dikhi: Sq8 codes ki training range se bahut bahar gayi rows par zabardasti chuna `Acorn` raasta galat jagah atakta hai
  (29a7eeb par bhi wahi jawab).
