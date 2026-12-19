# 0006: Compaction ke faisle

1. **Do levels (L0, L1).** Plan ka "simple leveled": L0 overlapping, L1 sorted non-overlapping. Teesri level abhi nahi, isliye L1 par tombstone drop surakshit hai.
2. **L0 ki saari tables ek saath compact hoti hain** (sirf overlapping L1 ke saath). Simple aur sahi; badi L0 par ek compaction lambi ho sakti hai.
3. **Compaction flusher thread par chalti hai, har flush ke baad check hoti hai.** Ek hi background thread: flush aur compaction ek dusre se race nahi karte. (Pehle check sirf "flush ka kaam khatam" hone par tha, to lagataar writes mein compaction starve hoti thi; ab L0 kabhi trigger + 1 se upar nahi jaata.) Kami: compaction ke dauran flush ruka rehta hai, to writers backpressure mein rukte hain. Alag thread baad mein, agar zaroorat padi.
4. **`Db::compact()` public**, taaki tests/operators force kar sakein. `compaction` Mutex se ek waqt par ek.
5. **State update atomic.** Pehle `snapshot()` phir `set_state()` alag the: rotate (writer), flush (flusher) aur compaction ek dusre ka badlav mita sakte the. Ab `update_state` ek write-lock ke andar read-modify-write karta hai. (Ye Day 6 ka chhupa hua race tha; compaction se pehle hi theek kiya.)
6. **Error par fail-stop.** Flusher mein compaction fail ho to flush jaisi hi policy; adhoori output files hata di jaati hain aur inputs chhue nahi jaate.
7. **Open par L1 validate:** sorted, non-overlapping, khaali nahi; warna `Corruption`.

## Seemayein
- Write amplification: har compaction overlapping L1 ko dobara likhti hai.
- MVCC snapshot ka dhyan abhi nahi (Day 11 mein).
- Compaction chalte waqt ek hi key range ke liye wait nahi; poori L0 lock-free pehle se snapshot ki hoti hai.
