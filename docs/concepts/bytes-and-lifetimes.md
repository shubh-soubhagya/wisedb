# Bytes ka cheap clone aur `impl Iterator + 'a`

## `bytes::Bytes` ka cheap clone
`Vec<u8>` ko clone karne par poora data copy hota hai. `Bytes` andar ek reference-counted buffer rakhta hai, to `clone()` par **sirf refcount badhta hai**, data copy nahi hota.

MemTable mein key/value kai jagah dikhte hain (map mein, `range` ke output mein, `get` ke result mein). `Bytes` ke saath har baar clone sasta hai, isliye hum `e.value().clone()` bina chinta ke karte hain.

## `get(&[u8])` mein alloc kyun nahi?
`Bytes: Borrow<[u8]>` hai, isliye map mein `&[u8]` se seedha lookup ho jaata hai. Alag se `Bytes` banane (allocate karne) ki zaroorat nahi.

## `impl Iterator<Item = (Bytes, Entry)> + 'a`
`range` ek iterator lautata hai jo MemTable ke andar se **chal kar** data deta hai (pehle se Vec mein copy nahi karta, to memory bachti hai). Magar iterator tabhi tak valid hai jab tak MemTable zinda hai.

```rust
pub fn range<'a>(&'a self, start: &'a [u8], end: &'a [u8])
    -> impl Iterator<Item = (Bytes, Entry)> + 'a
```

- `impl Iterator`: "koi bhi iterator type, bas Item ye ho", asli type chhupa rehta hai.
- `+ 'a`: ye iterator `'a` jitne der tak zinda hai.
- Iterator `self` ke saath-saath `start` aur `end` slices ko bhi borrow karta hai, isliye teeno ko ek hi lifetime `'a` diya. Agar sirf `+ '_` (self ki lifetime) likhte, to compiler bolta ki `start`/`end` ki lifetime bhi capture ho rahi hai.

## `start..end` kyun nahi chala
`Range<&T>: RangeBounds<T>` ka impl sirf `Sized` `T` ke liye hai, aur `[u8]` unsized hai. Isliye `(Bound::Included(start), Bound::Excluded(end))` tuple use kiya, jo unsized types ke liye bhi `RangeBounds` hai.

## `start >= end` par guard
Ulti range par skiplist ka range panic kar sakta hai. `BTreeMap` bhi aisa karta hai. Isliye pehle hi check karke khaali iterator de dete hain.
