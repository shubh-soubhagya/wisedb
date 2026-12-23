# 0036: Block cache bina mutex (clock-sweep)

**Status:** accepted (Day 45)

## Problem
Purana cache 16 shards ka LRU tha, har shard ek `Mutex` ke peeche, aur **har hit** par bhi lock (LRU ka `tick` badalta
tha). Ek hi hot block padhne wale saare readers ek shard par serialize hote the.

## Faisla (`wisedb-storage/src/clock_cache.rs`)

- Tay size ki slot table, open addressing. Key apne home slot se shuru 16 slots ki window mein hi rehti hai: tombstone
  ya displacement counter ki zaroorat nahi, miss par zyada se zyada 16 tag loads.
- Slot `meta` (`AtomicU64`): state (EMPTY / BUSY / VISIBLE), usage (0..=3), refs.
- **Hit:** tag match → CAS se `refs + 1` aur `usage + 1` → key jaancho → `Arc` clone → `refs - 1`. Koi lock nahi.
- **Evict:** atomic clock hand. `usage > 0` to ghatao, `usage == 0 && refs == 0` to BUSY karke nikaalo.
- **Capacity:** insert pehle `bytes` reserve karta hai (CAS), phir slot bharta hai.
- **Shrink (`set_capacity`):** pehle clock ke hisaab se, na mile to zabardasti: slot BUSY karo (naye refs band), purane
  refs khatam hone do, nikaalo.
- Public API wahi (`new`, `get`, `insert`, `set_capacity`, `capacity`, `size_bytes`, `hits`, `misses`); jude hain
  `evictions` aur `insert_retries` (`MetricsSnapshot::block_cache_evictions`, `block_cache_insert_retries`).
- Hit/miss counters 16 cache-line stripes mein, taaki counter khud naya jhagde ka point na bane.
- Purana LRU `cache-lru` cargo feature ke peeche (benchmark ke liye).

### Handle nahi, `Arc`
Prompt ke design mein ref count handle ke drop tak rehta hai. Yahan `get` pehle jaisa `Arc<Vec<u8>>` lautata hai, isliye
ref sirf clone jitni der rehta hai. Fayda: `sstable_reader` nahi badla, aur koi caller slot ko lambe samay pin nahi kar
sakta. Keemat: har hit par slot `meta` ke do atomic ops ke alawa `Arc` count ka bhi ek (aur drop par ek); bahut garam
block par ye ek hi cache lines par jaate hain. Isliye hit lock-free hai, contention-free nahi.

### `unsafe`
Slot ke andar `UnsafeCell` hai (bina iske hit par kisi tarah ka lock chahiye). Chaar `unsafe` blocks aur ek
`unsafe impl Sync`, har ek par `// SAFETY:`. Loom models `UnsafeCell` ki har access jaanchte hain.

## Seemayein
- **Overshoot:** `size_bytes()` capacity se upar sirf `set_capacity` chalte waqt, aur zyada se zyada us waqt chal rahe
  inserts ke blocks jitna. Readers ke haath mein pakde `Arc` ginti mein nahi (LRU mein bhi nahi the).
- Slot table construction ki capacity se banti hai (`capacity / 2048`, 2 ki power, 64..1M). Baad mein capacity bahut
  badhane par entries ki ginti table tak hi (engine capacity ko sirf ghata kar wapas laata hai, isliye asar nahi).
- Table ka apna overhead (capacity ka lagbhag 2%) memory budget mein nahi gina (LRU ke maps bhi nahi gine jaate the).
- Window bhar jaaye to bytes khaali hone par bhi usi window se evict hota hai.
- Do threads ek hi key ek saath insert karein to kabhi do copy ban sakti hain (data same; ek baad mein nikal jaati hai).
- Jagah na ban paaye (sab pinned/garam) to insert chhod diya jaata hai aur `insert_retries` badhta hai.
- Behaviour fark: LRU mein `capacity/16` se bada block cache nahi hota tha; ab `capacity` tak hota hai. `capacity()` ab
  16 se round down nahi karta.

## Tests
`cache.rs` (dono implementation par), `clock_cache.rs` (BTreeMap model, clock/pin), loom:

```
RUSTFLAGS="--cfg loom" cargo test -p wisedb-storage --release --lib loom_
cargo test -p wisedb-storage --features cache-lru
```
