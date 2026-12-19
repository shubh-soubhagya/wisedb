# LSM engine: write path, read path, flush, recovery

## Layers (upar se neeche, nayi se purani)

```
Active MemTable        <- naye writes yahin (RAM)
Immutable MemTables    <- bhar gaye, flush ka intezaar (RAM), newest pehle
L0 SSTables            <- disk par, newest pehle
```

## Write path
```
put(k, v)
  1. WAL mein record likho              (crash safety)
  2. Active MemTable mein daalo         (RAM, tez)
  3. MemTable memtable_size_limit se bada? -> rotate
```
**Rotate**: active MemTable "immutable" ban jaata hai, naya khaali MemTable aur naya WAL shuru hota hai, aur background flusher ko jagaya jaata hai. Writer ruka nahi rehta.

**Ek lock, teen kaam**: WAL append, MemTable apply aur rotate ek hi `write` lock ke andar hote hain, taaki WAL ka order aur MemTable ka order hamesha same rahe (warna reopen par alag value aa sakti hai).

## Read path (pehla match jeet-ta hai)
```
get(k): Active MemTable -> immutables (newest pehle) -> L0 SSTables (newest pehle)
```
- `Some(Put)` mila: wahi value.
- `Some(Delete)` (tombstone) mila: "nahi mila", **neeche mat dekho**.
- Kahin nahi mila: `None`.
- SSTable mein disk error / kharabi ho to `Err` do, `None` nahi: `None` ka matlab "key hai hi nahi" hota, jo jhooth hota.

SSTable ke `get` mein pehle range check aur bloom filter lagta hai, isliye zyadatar absent keys par disk nahi padhta ([bloom-filter.md](bloom-filter.md)).

## Snapshot: readers lock ke bina kaise padhte hain
Db ki poori haalat ek `LsmState` (Arcs ka bundle) hai. Reader `Arc<LsmState>` ka clone leta hai (sasta) aur usi par padhta hai. Writer/flusher badlav ke waqt **naya poora `LsmState`** banakar pointer swap karta hai. Isse:
- Reader kabhi aadhi-badli state nahi dekhta.
- Purana MemTable tab tak zinda rehta hai jab tak koi reader use pakde hue hai.

## Flush ka kram (aur har kadam ke beech crash safe kyun)
| # | Kadam | Agar yahan crash ho |
|---|---|---|
| 1 | SSTable `.tmp` mein likho, `sync_all`, rename | SSTable manifest mein nahi hai: orphan, startup par hat jaati hai. Data WAL mein hai. |
| 2 | Manifest mein ek atomic edit: "table jodo + purane WAL bekaar" (`sync_all`) | Edit adhoora to ignore (torn tail). Poora to table live hai aur WAL bekaar ginte hain. |
| 3 | In-memory state swap: table jodo, immutable hatao, **ek saath** | Memory hai, restart par manifest se wapas banta hai. |
| 4 | Purana WAL file hatao | Bacha WAL `min_log` se chhota hai, startup par hat jaata hai. |

Kadam 3 ko ek saath karna zaroori hai: pehle immutable hatate aur baad mein table jodte to us beech readers ko data gayab dikhta.

## Manifest
Append-only, har record crc se bandha ([manifest.rs](../../crates/wisedb-storage/src/manifest.rs)). Ek record = ek atomic badlav (`add_tables`, `remove_tables`, `min_log`, `next_file_id`). Startup par replay karke "kaun si SSTable live hai" pata chalta hai. Directory ki files dekhkar nahi bata sakte, kyunki crash ke baad adhoori/bekaar files bhi hoti hain.

**`min_log`**: "is id se chhote WAL bekaar hain, unka data SSTable mein pahunch chuka hai."

## Recovery (`Db::open`)
1. Directory `LOCK` lo (ek folder, ek Db).
2. Manifest replay karo (adhoora aakhri record kaat do).
3. Manifest ki saari SSTables kholo. Koi gayab ya kharab ho to **open fail** (chupchaap data chhodna galat hota).
4. Manifest mein na hone wali `.sst` aur saari `.tmp` hata do.
5. `min_log` se chhote WAL hata do, baaki ko id ke order mein replay karo.
6. Replay ka data nayi L0 SSTable mein likho, manifest edit, purane WAL hata do.
7. Naya khaali WAL shuru karo aur flusher thread chalao.

## Backpressure
Flush writes se dheema ho to frozen MemTables jama hote jaate aur memory bharti. Isliye `max_immutables` se zyada hon to naye writes ruk jaate hain jab tak flush jagah na bana de.

## Fail-stop
Background flush fail ho (disk full, permission) to error yaad rakha jaata hai aur **aage ke saare writes `Err` dete hain**. Data surakshit hai (WAL abhi bhi hai), aur reads chalte rehte hain. Chupchaap aage badhna aur baad mein data khona is se bura hai.

## Abhi nahi hai
- Compaction (Day 8): L0 files badhti jaati hain, har `get` ko zyada tables dekhni padti hain (bloom madad karta hai).
- Lazy merge iterator (Day 7): `scan` abhi saari layers ki range ek map mein milata hai.
- Block cache.
