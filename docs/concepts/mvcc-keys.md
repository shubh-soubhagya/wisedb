# MVCC keys

## Idea
Key ko overwrite karne ke bajay har write ek **naya version** banata hai, timestamp (`ts`) ke saath. Phir "ts=7 par ye key kya thi?" ka jawab diya ja sakta hai. Transactions (Day 10) aur snapshots (Day 11) isi par bante hain.

## Internal key
`escape(user_key) ++ 00 00 ++ (u64::MAX - ts)` (big-endian).

- `u64::MAX - ts`: bada ts = chhota number = **naya version pehle** sort hota hai. `get_at(key, 7)` = `(key, 7)` par seek karo aur pehla item lo.
- Big-endian: bytes ka order = number ka order.

## Escaping aur "length-prefix" kyun nahi
Length pehle rakhne se `"b"` (len 1) `"aa"` (len 2) se pehle aa jaata hai: user keys ka sorted order tut jaata hai aur `scan(start, end)` ki range kaam nahi karti. Isliye order-preserving escape: user key ke har `00` ko `00 FF`, end `00 00`. Check: `"a" < "a\0" < "ab"` internal mein bhi:
`61 00 00 ..` < `61 00 FF 00 00 ..` < `61 62 00 00 ..`.

## Value
Tag byte: `1` + value (Put) ya `0` (delete). Delete ek **asli version** hai jo us ts ke baad purani values ko chhupata hai, par purane ts par purani value dikhti rehti hai.

## Scan
Internal keys user key ke hisaab se aati hain, har key ke naye version pehle. Har user key ke liye pehla version jiska `ts <= read_ts` ho, wo jeetta hai (delete ho to key chhodo). Baaki versions skip.

## Abhi ki seema
Purane versions kabhi nahi hatte; compaction `Db` ke level par hai aur versions nahi samajhti. GC Day 11 mein watermark ke saath.
