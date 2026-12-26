# 0053: Vector quantization aur rerank (Day 62)

## Faisla
- **Teen quantizers**, trait `Quantizer` (`quant.rs`): `sq8` (har dimension 1 byte), `pq` (har 4 dimensions 1 byte, 256
  centroids), `binary` (har dimension 1 bit + RaBitQ jaisa correction). Index par DDL option, schema mein
  `HnswSettings::quantization`.
- **Default `none`.** Purane index, schema aur graph files byte-dar-byte waise hi. Memory kam karni ho to pehli pasand
  **`sq8`**: teeno datasets par f32 jaisi recall, graph 27-45% size, train + encode ek second se kam. Sirf graph + RAM se
  rerank ho to 1.3-1.5 guna QPS; DB ke andar (storage se rerank) 0.95 recall par lagbhag barabar se 1.3 guna, bade `ef` par 3-4 guna.
  `pq` jab usse bhi chhota chahiye; `binary` sirf bade dimension par (1536d par sabse tez, 100-128d par bekaar).
- **f32 vectors RAM mein nahi rehte.** Graph f32 par banta hai (links utne hi achhe), phir codes, phir f32 free. Rerank ka
  vector storage ke snapshot se aata hai. DB har candidate ko MVCC ke liye waise bhi storage se padhta tha, isliye rerank
  ka alag kharcha lagbhag nahi. Agar f32 bhi RAM mein rakhte to total memory badhti, ghatti nahi.
- **Lautaya distance hamesha exact.** Graph sirf candidates deta hai. Abhi graph mein na lage badlav (delta) aur apne
  uncommitted writes bhi usi exact score se judte hain.
- **Kitne candidates** (`Quantization::candidates`): `sq8` 4k; `pq` aur `binary` poori beam (kam se kam 4k). Fixed 4k par
  `pq` / `binary` ki recall ek had ke upar jaati hi nahi, `ef` kitna bhi badhao. 4 se upar `sq8` ko kuch nahi mila.
- **Quantizer sirf squared L2 ka andaaza deta hai.** Dot aur cosine us se `|v|^2` (4 bytes per vector) ke saath nikalte
  hain: ek hi raasta, aur zero vector ka cosine distance 1 hi rehta hai.
- **Dot search mein query pehle data ki aam lambai tak scale hoti hai** (distance wapas asli paimane par). Codec data ke
  paimane par seekha hai: review mein 1000 guna chhoti query par `sq8` ko 400 mein se 41 aur `binary` ko 17 sahi nateeje
  mile the, ab 400. Dot ki ranking scale se nahi badalti. Lambai file mein nahi, load par rows se nikalti hai.
- **1,000 vectors se chhota index f32 hi rehta hai**; badhne par upkeep thread codec train karke graph badal deta hai.
- **Retrain:** training ke baad jude vectors kam se kam 1,000 (aur 20%) hon, aur unka average quantization error training
  wale ka 1.5 guna ho. Training wala error un ~10% vectors par naapa jaata hai jo training mein nahi the. Retrain = Day 61
  wala cleanup rasta (storage se naya graph, log se barabari, swap): codes aur codec kabhi alag-alag nahi badalte.
- **`ef` auto-tune usi raaste se jisse search:** codes + storage se rerank, truth storage ke poore scan se. Codec badle to
  turant dobara.
- **Graph file version 2** (sirf quantization wale index): VECTORS ki jagah QUANT (parameters, drift) aur CODES. Version ya
  quantization mel na khaye to file rad, storage se dobara build. **Schema format 5** bhi sirf tab: purana binary aisi
  table kholne se saaf mana kare.
- `sq8` mein sab dimensions ka ek hi step: isse distance poora integer mein hota hai (AVX2 `l2sq_u8`).

## Kami
- Build, cleanup aur retrain ke dauran poore f32 (aur purana graph) thodi der RAM mein hote hain, memory budget ke bahar.
  Yaani RAM ki **chhoti** machine par bhi build ke waqt f32 jitni jagah chahiye.
- Rerank tabhi tez hai jab vectors block cache / OS cache mein hon. Thande disk par har candidate ek read hai: naapa nahi.
- Codec ke baad aaye inserts apne padosi codes se chunte hain: `pq` / `binary` par links f32 jitne achhe nahi. Bahut inserts
  ke baad recall kitni girti hai, bade data par naapa nahi.
- Drift average par hai: kuch bahut bade outlier vectors bhi retrain shuru kara sakte hain (har 20% badhat par ek hi baar).
- Quantized index ka tune ek MVCC snapshot pakad kar rakhta hai jab tak chale.
- `pq` ka `m` DDL se nahi badalta (dim / 4).
- Quantization badalna = index dobara banna (DDL phir se), jaise `m` badalne par.
