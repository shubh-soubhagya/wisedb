# 0035: Alag compaction thread, time-based checkpoint, L0 stall, rate limit, manifest rewrite (Day 46)

0006 ka faisla 3 (compaction flusher thread par) ab badal gaya hai; baaki 0006 waisa hi hai.

## Faisle
1. **Flusher sirf flush karta hai.** `wisedb-compact-N` threads (`compaction_threads`, default 1) alag hain; flush ke baad flusher unhe condvar se signal deta hai (flag + 1 s ka timeout, taaki signal chhoote nahi).
2. **Ek waqt par ek hi compaction.** L0 -> L1 job hamesha saari L0 leti hai, to do jobs saath chal hi nahi sakti; `compaction` Mutex isko pakka karta hai. `compaction_threads > 1` abhi koi speed nahi deta; knob Day 47 (alag levels ki jobs) ke liye hai, jahan "kaunsi files busy hain" ka hisaab jodna hoga.
3. **Picker hook** (`compaction.rs`, crate ke andar): `CompactionPicker::pick(PickInput) -> Option<CompactionJob>`. Executor job ko check karta hai: L0 ke sabse purane tables hi, aur overlap karti koi L1 table bahar nahi; warna `Corruption`, data chhue bina. Abhi output sirf level 1.
4. **Checkpoint:** `max_wal_age_secs` (300) active MemTable ke pehle write se ginta hai; flusher har 500 ms dekhta hai. `max_wal_bytes` (64 MiB) write ke raaste mein check hota hai. 0 = band. Flusher kabhi jagah ka intezaar nahi karta.
5. **L0 brake:** `>= l0_slowdown_trigger` (12) par har write ko `l0_slowdown_micros` (1 ms) ka delay, lock ke bahar; `>= l0_stop_trigger` (20) par writes rukte hain. Dono seemayein andar se `l0_compaction_trigger + 1` se neeche nahi jaati: compaction `len > trigger` par hi chalti hai, to usse pehle rokna deadlock hota. Explicit `flush()` brake se nahi rukta.
6. **Rate limiter** (`rate_limiter.rs`): token bucket, 100 ms burst, udhaar allowed. Compaction ke padhe aur likhe **key+value bytes** dono gine jaate hain (disk par index/bloom ka overhead nahi). `compaction_rate_bytes`, default 0 = band. Flush par limit nahi.
7. **Drop** chalti compaction ko chhod deta hai (adhoori outputs hata kar), taaki dheemi rate par band hona na atke.

## Manifest format v2
- Seema (`max_manifest_bytes`, 4 MiB) paar hone par: `MANIFEST-NNNNNN` (version header + poori state ek edit mein), `sync_all`, `sync_dir`, phir `CURRENT` ko `tmp + rename` se badlo (commit point), phir `sync_dir`.
- Version header: record payload `0x04 | version u32 = 2`.
- **Purana format padha jaata hai:** `CURRENT` na ho to `MANIFEST` v1 ki tarah. Layout sirf pehle rewrite par badalta hai.
- **Downgrade surakshit:** rewrite ke baad `MANIFEST` sirf version stub hai; purana binary use `Corruption` maanta hai. Stub na hota to wo khaali state maan kar saari SSTables orphan samajh kar mita deta. Ek chhoti si khidki: `CURRENT` rename aur stub likhne ke beech crash ke baad, naya binary chalne se pehle purana binary chalaya to purana `MANIFEST` padhega.
- `CURRENT` gayab/kharab, ya jis file ko wo dikhaye wo gayab/khaali: open fail (khaali database nahi).
- Rewrite commit se pehle fail ho to warning aur purana manifest chalta rehta hai.

## API
`DbOptions` aur `MetricsSnapshot` mein naye fields (0012 ke freeze mein jaan-boojh kar badlav; `api_surface.rs` update). `..DbOptions::default()` likhne wale callers par asar nahi.

## Seemayein
- Stall metrics sirf library `Db::metrics()` mein hain; server ka koi metrics endpoint abhi nahi.
- Ek badi L0 compaction abhi bhi lambi ho sakti hai aur saari L1 overlap dobara likhti hai (Day 47-48).
- Slowdown fixed delay hai, L0 ki gehrai ke hisaab se badhta nahi.
- Time checkpoint ki precision ~500 ms; bahut dheemi flush ke dauran (immutables bhare) checkpoint tal jaata hai.
