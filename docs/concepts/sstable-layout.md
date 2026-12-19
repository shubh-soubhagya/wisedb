# SSTable: file ka layout

## SSTable kya hai?
**Sorted String Table**: MemTable bhar jaane par uska sorted data disk par ek file mein likha jaata hai. File **immutable** hai: ek baar likhi, phir kabhi badli nahi jaati. Naya data nayi file mein jaata hai.

KYON immutable: padhne wale ko lock nahi chahiye, crash par adhoori file ko fenk sakte hain, aur sequential likhna disk par tez hota hai.

## Layout

```
[ Data block 0 ][ Data block 1 ] ... [ Data block N ]
[ Index block ]
[ Bloom filter block ]     <- Day 4 mein khaali, Day 5 mein bharega
[ Footer: index_offset (8B) | bloom_offset (8B) | magic (8B) ]
```

| Hissa | Kya hai | Kyun |
|---|---|---|
| Data block (~4 KB) | Entries: `key_len (4B) \| key \| tag (1B) \| val_len (4B) \| val` | Chhote tukde, taaki ek key ke liye poori file nahi padhni padti |
| Index block | Har block ki `first_key`, `offset`, `len` | Binary search se pata chalta hai kaun sa ek block padhna hai |
| Bloom block | "Ye key is file mein shayad hai ya pakka nahi" | Nahi hai to file padhe bina `None` (Day 5) |
| Footer (24 bytes) | Index/bloom kahan hain, aur `magic` | Reader pehle yahi padhta hai, isliye iski jagah fixed (file ka aakhir) |

`tag`: 1 = Put, 2 = Delete (tombstone, `val_len` = 0). Saare numbers little-endian.

## Magic number
Footer ke aakhri 8 bytes `0x5749534544425354` (ASCII "WISEDBST"). Koi aur file (ya adhoori file) kholne par turant pakad mein aata hai.

## Ek key dhoondhna (Day 5 mein banega)
1. Footer padho, index RAM mein load karo.
2. Index mein binary search: sabse badi `first_key` jo `<= key` ho, wahi block.
3. Sirf wo ek block padho (~4 KB), usme key dhoondho.

## Blocks 4 KB par band kyun, aur entry kabhi do blocks mein kyun nahi bantti
Block tab band hota hai jab uska size `>= 4096` ho jaaye, entry add hone ke **baad**. Isliye block thoda bada ho sakta hai (ek entry jitna). Bahut badi entry (jaise 12 KB value) apna alag bada block le leti hai. Isse reader ko ek entry ke liye do block nahi padhne padte.

## Tombstones SSTable mein kyun likhte hain
Neeche ki purani SSTable mein wahi key ho sakti hai. Tombstone na ho to wo purani value wapas dikh jaayegi. Tombstone tabhi hat sakta hai jab wo sabse neechi level par pahunch jaaye (compaction, Week 2).

## Crash-safe likhna
File pehle `naam.tmp` mein likhte hain, `sync_all` karte hain, phir rename. Isse crash par adhoori file kabhi asli naam par nahi dikhti.
