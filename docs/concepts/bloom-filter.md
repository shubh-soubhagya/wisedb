# Bloom filter

## Kya karta hai?
Ek chhota RAM mein rehne wala data structure jo batata hai: "ye key is SSTable mein **pakka nahi** hai" ya "**shayad** hai".

- "Nahi hai" kabhi galat nahi hota (**koi false negative nahi**).
- "Shayad hai" kabhi galat ho sakta hai (**false positive**). Tab bas ek block extra padhna padta hai.

KYON: LSM mein ek key ke liye kai SSTables dekhni padti hain, aur zyadatar mein wo key hoti hi nahi. Har baar disk par block padhna mehenga hai. Bloom filter "nahi hai" ka jawab RAM se de deta hai.

## Kaise?
Ek bit vector (shuru mein sab `0`). Key daalte waqt `k` jagah ke bits `1` karte hain. Lookup mein un `k` bits mein se koi bhi `0` mila to key pakka kabhi nahi daali gayi.

```
daalo "a": bits 3, 17, 40 ko 1 karo
daalo "b": bits 8, 17, 51 ko 1 karo
dhoondo "c": bits 3, 9, 40 -> bit 9 abhi 0 hai -> "pakka nahi hai"
dhoondo "d": bits 3, 8, 51 -> sab 1 hain -> "shayad hai" (par "d" kabhi daali nahi thi: false positive)
```

## Parameters
| Parameter | Matlab | Humare default |
|---|---|---|
| `bits_per_key` | Har key ke liye kitne bits | 10 |
| `k` | Har key ke kitne bits set hote hain | `0.69 * bits_per_key` = 6 ya 7 |
| False positive | Galat "shayad hai" ki dar | ~1% (10 bits), ~0.1% (15 bits) |

`bits_per_key = 0` ka matlab filter band: har key par "shayad hai". Jab sab keys ka hamesha ek hi table mein hona ho (ya memory bachaani ho) tab kaam aata hai.

## Double hashing
`k` alag hash functions chalane ke bajaye ek 64-bit hash se `k` jagahein nikaalte hain: `position_i = h1 + i * h2`. Isse har key ke liye sirf **ek** baar hash karna padta hai (tez). `h2 | 1` isliye ki step kabhi `0` na ho.

## Hash stable kyun hona chahiye
Filter disk par likha jaata hai. Agar kal ko hash function ka output badal gaya (jaise Rust ka `DefaultHasher` version ke saath badal sakta hai), to purani files ka filter galat jawab dega, aur **false negative** aa jaayenge (mojood key "nahi hai" kahi jaayegi: data khota hua dikhega). Isliye `xxh3` use kiya, jiska output spec se tay hai. Test `key_hash_is_stable` ek known value check karta hai.

## Humare tests
- 100k keys daali, sab "shayad hai" (koi false negative nahi).
- 100k absent keys par false positive 2% se kam. Plan ka checkpoint.
- Table-level: absent keys par disk block reads bloom ke false positives se zyada nahi hue (`block_reads()` counter se naapa).
- Band filter, ek hi key, bahut bada `bits_per_key`, galat bytes decode: sab theek.
