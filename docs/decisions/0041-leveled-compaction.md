# 0041: Leveled compaction L0..L6 (Day 47-48)

## Context
Ek hi L1 hone par random writes mein har L0 compaction lagbhag poora L1 dobara likhta tha: data badhne ke saath
write amplification bhi seedha badhta.

## Faisle

### 1. Levels aur scoring
`max_levels` (7, yaani L0..L6), `l1_bytes` (64 MiB), `level_multiplier` (10); flags `--max-levels`, `--l1-bytes`,
`--level-multiplier`. Score: L0 = files / `l0_compaction_trigger`, Ln = bytes / lakshya. Sabse bada score jo 1 se
upar ho wo chalta hai (barabari par upar wali level). Aakhri level ka koi score nahi.

Picker `CompactionPicker` trait ke peeche `LeveledPicker` hai (`L0Picker` hata diya). L0 se saari files; Ln se ek file,
round-robin `compact_pointer` ke baad wali, aur L(n+1) ki overlap wali.

### 2. Ek user key kabhi adhoori nahi uthti
MVCC mein ek user key ke versions alag storage keys hain, to wo do files mein bant sakte hain. Sirf naye versions wali
file neeche bhej dene se "upar wali level naya data rakhti hai" wala niyam toot-ta. Isliye:
- picker chuni hui range ko filter ke `expand_range` se failata hai aur source aur output dono level mein tab tak files
  jodta hai jab tak set na thame;
- executor yahi shart job par dobara jaanchta hai (galat job = `Corruption`, data chhue bina);
- output files ek logical key ke beech kabhi nahi kat-ti (bahut versions wali hot key ki file target se badi ho sakti
  hai).

### 3. Tombstone aur merge operand: sirf "bottommost" par hatao
Har key ke liye executor dekhta hai ki output level ke **neeche** kisi table ki range us logical key ko chhooti hai ya
nahi (`bottommost`). Ye jawab naye defaulted method `CompactionSession::process_leveled` se filter tak jaata hai.
- Storage tombstone (`Entry::Delete`) aur MVCC delete version: bottommost ho tabhi hatte hain.
- Merge operand jiska base is compaction mein nahi mila: bottommost ho to gira do (row hai hi nahi, 0038 jaisa); warna
  operands **waise hi** likh do. Operand bina base ke kabhi nahi hatta.
- Merge ka base tombstone ho: operands gir sakte hain, tombstone neeche data ho to rehta hai.
- Base mil jaaye to kisi bhi level par fold (watermark par ya neeche wale versions hi, 0038 ke niyam wahi).
- Default `process_leveled`: filter ne koi entry hataayi aur neeche data ho sakta hai to uski jagah tombstone, warna
  neeche ki purani value wapas dikhti.

Check file ki range par hai, key ki maujoodgi par nahi: thoda conservative (tombstone der se hat sakta hai).

### 4. Output splitting aur trivial move
Output `target_file_size` par, ya jab file L(n+2) ke `10 * target_file_size` se zyada bytes dhak le, tab kat-ti hai.
Ln (n >= 1) ki file ke neeche agli level mein kuch overlap na ho, grandparent overlap seema mein ho, aur aur neeche data
ho, to file dobara likhe bina sirf manifest mein level badalta hai. Sabse neeche jaate waqt rewrite hota hai, taaki
tombstones aur purane versions hat sakein.

### 5. Manifest version 3
- Naya flag bit (`0x08`): compact pointers. Replay ab edit ke andar **pehle remove, phir add** karta hai (move = same id
  dono mein). Purane edits mein aisa overlap nahi hota, to unka matlab nahi badla.
- Level 2+ ya pointer wala pehla edit likhne se pehle manifest `CURRENT` wale layout mein v3 header ke saath naya likha
  jaata hai (crash-safe, 0035 wala hi raasta). Purana binary "version 3 samajh nahi aata" keh kar rukta hai; wo move ko
  "table hata di" samajh kar file nahi mita sakta.
- Sirf L0/L1 wala database v1/v2 hi rehta hai aur purana binary use khol sakta hai. Purane data dir bina migration ke
  khulte hain (test: v1 aur v2).
- SSTable format nahi badla.

### 6. Read path aur recovery
`get`: memtables, L0 ki saari files, phir har level mein binary search se ek file. `scan`: har level ka ek lazy
iterator (agli file tabhi padhi jaati hai jab pichhli khatam ho). Open par har level (L1+) key order mein lagta hai aur
overlap ho to `Corruption`. `max_levels` ghata kar kholne par gehra data padha jaata hai; 63 se gehra level = kharab
manifest.

### 7. Ek waqt par ek compaction
Day 46 jaisa hi. `compaction_threads > 1` abhi bhi koi speed nahi deta; alag levels saath chalane ke liye busy files ka
hisaab chahiye.

## API
`DbOptions`: `max_levels`, `l1_bytes`, `level_multiplier`. `DbStats`: `level_table_ids`, `level_bytes`.
`MetricsSnapshot`: `flush_bytes_written`, `compaction_bytes_written`, `trivial_moves` (0012 freeze mein jaan-boojh kar).
`Db::compact` = L0 -> L1 (gehri levels background ka kaam). `Db::compact_all` = sab kuch sabse gehri bhari level mein.

## Seemayein
- Upar/neeche wala niyam maanta hai ki ek hi key ke versions ts order mein likhe jaate hain (0038 ka faisla 4).
- Lakshya fixed hain (RocksDB jaisa dynamic level sizing nahi), to aakhri level aadha bhara ho to space amplification
  zyada ho sakta hai.
- Koi compaction priority nahi: gehri level chal rahi ho to L0 thodi der jama ho sakta hai (stall brake wahi).
- Jo file gehri level mein shaant padi hai uske purane versions tab hi hatte hain jab wo kisi compaction mein aaye
  (ya `compact_all`).
