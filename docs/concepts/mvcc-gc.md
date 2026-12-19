# MVCC GC aur watermark

## Problem
MVCC mein har write ek naya version banata hai. Purane versions kabhi na hatein to disk bharta jaata hai. Par hata bhi nahi sakte jab tak koi chalta transaction unhe dekh sakta ho.

## Watermark
`watermark` = chalte transactions/snapshots mein sabse purana `read_ts` (koi nahi to aakhri commit). Har reader ka `read_ts >= watermark`. Isliye har key ke liye:
- `ts > watermark` ke saare versions rakho (koi reader inhe dekh sakta hai).
- `ts <= watermark` mein se sirf **sabse naya** rakho (wahi readers ko dikhta hai). Usse purane bekaar.
- Wo sabse naya version agar delete (tombstone) hai to use bhi hata do: key us point par hai hi nahi.

Watermark kabhi peeche nahi jaata: naya transaction `last_committed` par shuru hota hai, jo purane watermark se chhota nahi.

## Tombstone hatana khatarnak kyun hai
Tombstone hata do aur purana Put kisi aur file mein bacha ho, to wo Put wapas zinda ho jaata. Isliye compaction ko ek logical key ke **saare versions ek saath** dekhne chahiye.
- L0 ki saari tables hamesha input hoti hain.
- L1 mein boundary ki key ke versions do files mein bant sakte hain, isliye `expand_range`: L0 range ko us key ke pehle version se aakhri version ke baad tak failao (filter ka kaam).

## Lazy GC
GC sirf tab hota hai jab data compaction mein shamil ho. Watermark badhne se L1 apne aap saaf nahi hota. Poori safai ke liye `Db::compact_all()` (poora data dobara likhta hai, mehnga).

## Snapshot API
`TxnManager::snapshot()` read-only `Snapshot` deta hai (`get`, `scan`). Jab tak wo zinda hai watermark aage nahi badhta, to compaction uske versions nahi hatati.
