# 0001: Crate ka naam `wisedb-storage`

**Status:** Accepted (Day 2)

## Context
Pehle `crates/storage` naam ka khaali crate bana tha. Day 2 ke spec mein path `crates/wisedb-storage` hai. Day 1 ka code (`Engine` trait, `WriteBatch`) is repo mein maujood nahi tha, to us par depend karne wali koi cheez nahi thi.

## Decision
`crates/storage` ko `crates/wisedb-storage` rename kiya (`git mv`), aur package name bhi `wisedb-storage` kiya.

## Kyun
- Spec ke path/naam se match karta hai.
- `wisedb-` prefix se baad mein crates.io ya doosre crates ke saath naam nahi takrayega.
- Crate khaali tha, to rename ka koi nuksaan nahi.

## Dhyan rakhne wali baat
Agar Day 1 ka code kisi aur branch ya machine par hai aur `crates/wisedb-storage` mein hai, to merge ke waqt `Cargo.toml` mein conflict aa sakta hai. Us waqt dono ko milana hoga.
