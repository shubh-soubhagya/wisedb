# 0033: Commit pipeline (sharded conflict check + pipelined commits)

0028 (group commit) ke upar. Do dikkatein thi: conflict check ek global `Mutex` ke andar tha, aur ek akela client har commit par apne fsync ka intezaar karta tha.

## Faisle

1. **Conflict history 64 shards mein** (`wisedb-txn/src/pipeline.rs`). Commit apni write keys ke shards **shard index ke badhte order** mein lock karta hai (deadlock nahi), check + record + ts allot un locks ke andar, phir chhod deta hai.
2. **`commit_ts` atomic se**, shard locks ke andar. Plain `fetch_add` ke bajaye CAS loop hai: ring bhara ho (`ts - durable > 8192`) to ts kharch nahi hota (chhed nahi banta); commit locks chhod kar purane ko durable karwata hai aur check dobara karta hai.
3. **Do prefix trackers** (ring + atomic `upto`, CAS se aage): `applied` (WAL + MemTable mein) aur `durable` (= `last_committed`). Ring slot mein `bool` nahi, **ts** rakha hai (`slot[n % N] == n`): bool ko saaf karna agle chakkar ke mark se race karta.
4. **`Txn::commit_async() -> TxnResult<CommitHandle>`**; `commit()` = `commit_async()?.wait()`. Phase 1 + WAL append (fsync nahi); conflict turant `Err`. Storage mein naya `write_batch_deferred` / `wait_durable` / `durable_ticket`.
5. **Koi bhi waiter drive karta hai.** `pending` map (WAL ticket -> ts): fsync ke baad `advance()` us ticket tak ke **saare** ts durable mark karta hai, chahe unke handle par koi `wait` na kar raha ho. `wait()` apne ts tak ka sabse bada pending ticket sync karwata hai, isliye handles kisi bhi order mein wait ho sakte hain. Handle drop = wait.
6. **`TxnManager::begin_after(ts)`**: pipeline ka agla txn pichhle (abhi fsync na hue) commits dekhta hai. `ts` tak sab **applied** hone ka intezaar (fsync ka nahi).
7. **Executor:** `execute_script` ek request ke saare statements ke commits pipeline karta hai aur jawab se pehle sabka `wait`. gRPC `Execute` (local mode) yahi use karta hai. Naya Op / proto field nahi.
8. **GC watermark** = `min(sabse purana chalta read_ts, durable prefix)`. Bina clamp ke `begin_after` wala txn watermark ko durable prefix se aage le jaata aur agle aam `begin` ke versions mit sakte the.
9. **Metrics:** `TxnManager::commit_metrics()`: phase 1 latency, fsync wait, shard lock contention, window stalls.

## Proof: ek hi key ke do commits ka order = ts order

A aur B dono key `k` likhte hain; `k` ka shard `S` hai. Check, ts allot aur record teeno `S` ka lock pakde hue hote hain, isliye dono critical sections ek ke baad ek hain. Maan lo A pehle: `ts_A` atomic se A ke section mein mila, B ko `ts_B` baad wale section mein, to usi atomic ke modification order mein `ts_B > ts_A`. B ka check `recent[k] = ts_A` dekhta hai: agar `ts_A > read_B` to B `Conflict` paata hai; warna B ka snapshot A ko dekh chuka hai. Yaani dono commit tabhi hote hain jab `read_B >= ts_A` aur `ts_B > ts_A`. Entry `recent` se tabhi hatti hai jab `ts_A <= horizon <=` har chalte/aage ke txn ka `read_ts`, to hatne se check ka jawab nahi badalta. Test: `same_key_commit_order_equals_ts_order`, model tests (16/64 threads).

**Visibility order, chhed nahi:** `read_ts` = `durable.upto`, jo ts `n` par tabhi pahunchta hai jab `1..=n` sab mark hon. Ack (`wait` ka `Ok`) bhi `upto >= ts` par hi. `append_log` keys (0030) isi ts se banti hain aur isi batch mein hain, to unka contract wahi hai; ANN indexer ko khabar `wait()` ke baad milti hai.

**`begin_after` safe kyun:** `read_ts = after` tak sab applied hai (snapshot poora). Us snapshot par likha txn bada ts paata hai, uska ack prefix rule se `after` ke baad hi hota hai; aur uska WAL record pichhle ke baad append hua, to crash par baad wala bacha aur pehle wala gaya aisa nahi ho sakta. Script ka jawab saare `wait` ke baad hi jaata hai.

## Fail-stop

Pehle jaisa: write/fsync fail -> poisoned, naye commit `Poisoned`. Fail hue ts se **chhote**, likhe ja chuke commits ab bhi ack ho sakte hain: `wait` pehle pending ko drive karta hai, poison baad mein dekhta hai. `execute_script` mein `wait` fail ho to us statement aur uske baad ke nateeje nahi lautte.

## Format

WAL / SSTable / manifest nahi badla; version byte nahi badla.

## Seema / jo nahi kiya

- `begin` / commit ke ant mein `active` map ka ek chhota global `Mutex` abhi bhi hai (watermark ke liye), aur WAL append storage ke `write` lock se serial hai. Sirf conflict check sharded hua hai.
- `execute_stream` aur cluster mode (Raft: ek script = ek command = ek txn) pipeline nahi karte.
- Pipelined commit ka data MemTable mein fsync se pehle aa jaata hai. `read_ts` ke peeche chhupa rehta hai; par seedha storage (`get_at(u64::MAX)`) padhne wale ko dikhta hai (pehle bhi aisa tha).
- ANN backpressure (`throttle`) ko script ke andar ke na-waited commits ka backlog nahi dikhta.
- Asli fsync failure ka test nahi (inject hook append ko fail karta hai).
