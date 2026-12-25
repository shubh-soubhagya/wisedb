# 0037: Durability levels (Strict / Async / periodic)

0028 (group commit) aur 0033 (commit pipeline) ke upar. Pehle `SyncMode` poore DB ke liye ek tha; ab har commit ka apna level hai. (Plan mein ye doc "0029" tha; wo number lag chuka hai.)

## Levels

| Level | Ack kab | Crash (process ya power) mein kya ja sakta hai |
|---|---|---|
| `Strict` (default) | WAL fsync ke baad (group commit) | kuch nahi |
| `Async` | record WAL ke memory buffer mein pahunchte hi | aakhri `--async-sync-ms` (default 10) + do fsync ke waqt ke writes (atki disk par seema ke liye dekho 0056) |
| periodic (`--durability periodic`) | jis commit ne level nahi bataya wo `Async` | wahi, poore DB par |

`Async` record abhi **user-space buffer** mein hai, OS ke paas nahi. Isliye sirf power cut nahi, **process crash** mein bhi wo window ja sakti hai. Saaf band (`Db` drop) buffer ko disk par likh kar jaata hai.

## Faisle

1. **Storage:** `Durability { Async < Strict }` har write batch par. `EveryWrite` mein dono usi `pending` buffer mein jaate hain; Strict `wait_durable` karta hai, Async nahi. Naya thread `wisedb-walsync` pehli bina-fsync Async write ke `async_sync_ms` baad fsync chalata hai (Strict leader pehle sync kar de to kaam khatam).
2. **Ordering:** WAL ek hi sequence hai, to ek Strict fsync usse pehle append hue **saare** Async records ko bhi pakka karta hai.
3. **Buffer seema:** 4 MiB bina-fsync data hone par likhne wala Async writer khud sync karwata hai (RAM bina seema nahi badhti).
4. **Visibility (txn):** `durable` prefix ab "ack layak" prefix hai: Strict ts fsync ke baad mark, Async ts append par. Prefix niyam wahi hai, isliye Async `wait()` apne se chhote ts wale **pending Strict** commits ke fsync ka intezaar karta hai. Fayda: koi reader bina-fsync Strict commit nahi dekhta, aur read-your-writes bana rehta hai. Keemat: mixed load mein Async latency ek fsync tak ja sakti hai; "10x" wala fayda Async-bhari load mein hi hai. (Vikalp, Async ko turant dikhana, Strict ko bhi fsync se pehle dikha deta: nahi liya.)
5. **Level ka faisla:** likhi gayi tables ke saaf levels aur client (request > session) ke level mein se sabse strict. Jis table ne kuch nahi bataya wo client ke level par, na ho to default par. Isliye:
   - table `strict` + session `async` = Strict;
   - table `async`, client chup = Async;
   - ek txn mein `async` table aur bina-level table, client chup = Strict (bina-level table default maangti hai).
6. **DDL** (create/drop table, index) hamesha Strict.
7. **Periodic = sirf default badalta hai.** Saaf `strict` kehne wala session, request ya table periodic DB par bhi fsync paata hai: table ka wada server flag se chupchaap kamzor nahi hota.
8. **Client raaste:** `Op::SetDurability` (language placeholder), `ExecuteRequest.durability` (field 6, sirf us request par), `CreateTable` ka optional durability slot.

## Cluster mein Async ka matlab

Aaj: **kuch nahi badalta, har ack Strict jaisa hi hai.** Do alag sync hain:

- **Raft log sync:** har append par fsync, majority ke baad commit. Durability yahi deta hai.
- **State machine (apply) sync:** `--apply-sync batch` mein batch ke baad ek sync; crash par marker se entries dobara chalti hain, to ye sync durability ke liye zaroori nahi (0028).

Async ko cluster mein tez karne ka matlab Raft log ka fsync dheela karna hai: node power cut ke baad apna diya hua vote / append bhool sakta hai, jo Raft ki safety todta hai jab tak majority ek saath na girne ka bharosa na ho. Isliye abhi nahi kiya (plan ka `--raft-log-sync` flag nahi bana). `SetDurability` aur request field cluster mein maan liye jaate hain (galat value phir bhi error). Table ka option schema mein har node par jaata hai.

## Metrics

`Db::metrics()`: `strict_writes`, `async_writes` (WAL records per level), `group_syncs` (fsyncs; per second do snapshots ke farq se), `async_lag_ms` (abhi sabse purani bina-fsync Async write ki umar), `async_lag_max_ms`.

## Format

WAL, SSTable, manifest, snapshot **nahi badle** (level disk par nahi likha jaata). Catalog schema: `durability` wale schema ka version byte `2`; bina level wala pehle jaisa `1` (bytes hu-ba-hu). Purana binary v2 par saaf error deta hai, `strict` wada chupchaap nahi girata.

## Seema / jo nahi kiya

- Background fsync fail ho to pehle se ack ho chuke Async writes kho sakte hain; uske baad saare writes Err (fail-stop, sticky).
- `EveryN` / `OsDecides` sync modes mein level ka koi asar nahi.
- Table ka level badalne ka `ALTER` nahi hai.
- Embedded `Db::put` / `write_batch` hamesha Strict (level ke liye `write_batch_with`).
- Metrics abhi network par expose nahi (sirf `Db::metrics()`).
