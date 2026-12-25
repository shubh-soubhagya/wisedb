# 0040: Row locks (lock-for-update), Day 42

0033 (sharded conflict check) aur 0038 (merge) ke upar. Dikkat: hot key par optimistic transactions baar-baar conflict kha kar dobara chalti hain.

## Faisle

1. **`Op::LockRows`** (`{{KW_LOCK_ROWS}}`): sirf khuli transaction mein. Matching rows lock karta hai aur unki **abhi ki** committed values lautata hai. Relational aur document; wide-column mana (row = kai cell keys, naya cell lock se bahar reh jaata).
2. **Lock table conflict history ke 64 shards mein** (`locks.rs`): key -> owner + FIFO queue. Commit ka "kisi aur ka lock hai?" + conflict check + record ek hi shard lock mein, to beech mein koi naya lock nahi ghus sakta. Lock transaction ke khatam hone tak (commit: WAL append + register ke baad; fsync se pehle chhoot sakta hai, agla locker `await_durable` se wahi fsync chalata hai; ek request wali transaction ye intezaar jawab tak taalti hai, dekho 0055).
3. **Locked key ka apna read ts.** Lock milne par pichhle commit ke durable hone tak ruko, value `at` ts par padh kar pin karo. Aage ke `get`/`scan` pinned value dete hain; conflict check us key par `at` se hota hai, `read_ts` se nahi. Baaki keys par Snapshot Isolation pehle jaisa. Locked row likhte waqt uske index / unique / vector keys bhi lock + pin hote hain.
4. **Optimistic writer** (bina lock) commit par, locked key mile to, usi line mein rukta hai (blind merge aur LWW tables bhi, warna maalik ka likha unka kaam mita deta). Phir aam conflict check:
   - blind merge / LWW: conflict nahi.
   - auto-commit statement: `LockedConflict` mile to executor us key ko pehle lock karke statement dobara chalata hai; client ko conflict nahi dikhta.
   - khuli transaction jisne row purane snapshot se padhi: conflict (`CONFLICT`). Warna lost update hota. Isse bachna ho to wo bhi lock kare.
5. **Deadlock:** wait-for graph; har txn ek hi key ke liye rukta hai, to naya wait zyada se zyada ek cycle banata hai aur wahin pakda jaata hai. Victim = sabse kam locks + writes wala (barabar par sabse naya). Victim ke saare locks turant chhootte hain, session ki transaction rollback, code `CONFLICT`.
6. **Lock wait timeout:** `--lock-wait-ms` (default 5000), code `CONFLICT`, transaction rollback. Request ka deadline pehle aaye to `TIMEOUT` aur transaction (locks samet) khuli rehti hai, baaki fail statements ki tarah.
7. **Admission:** rukne wale statements permit aur blocking thread ghere rehte hain. Lock pakde session ki agli request lane ki seema se bahar (`Gate::admit_holder`) aur apne thread par chalti hai, warna holder ka Commit andar hi nahi aata.
8. **Idle / lambi holder:** `--txn-max-secs` aur session TTL transaction giraate hain, locks usi ke saath.
9. **Cluster mode: row lock mana (saaf `INVALID` error).** Plan "leader par" kehta tha, par cluster transaction mein read hi nahi hota aur writes Raft apply par bante hain: leader ka lock na padhai ko rok sakta hai na apply ko (apply ko rokna replicas ko alag kar deta). Interactive cluster transactions aane par: locks sirf leader par, leader badalne par locks khatam aur txn abort.

## Seema

- Lock statement candidates apne snapshot se chunta hai; snapshot ke baad match karne lagi row nahi milti (range / gap lock nahi). Lock hui row par filter dobara lagta hai; jo match nahi karti wo nateeje mein nahi par locked rehti hai.
- Shared (read) lock, `nowait` / `skip locked` nahi.
- Secondary index se query: locked rows ki snapshot entries chhodi jaati hain aur unki abhi ki value wali entries index order mein milayi jaati hain (kharch O(locked rows) per query; lock na ho to kuch extra nahi).
- Pipelined script mein holder ka lock fsync se pehle chhootta hai; visibility ka niyam 0033 wala hi hai.

## Format

WAL / SSTable / manifest / snapshot nahi badla. `Op` mein naya variant aakhir mein joda (purane Raft log entries ka encoding wahi).

## Cluster mode (faisla, 2026-12-25)

Row locks cluster mein reject hi rahenge. Sirf leader par lock koi suraksha nahi deta (writes Raft apply par bante hain, txn ke andar read nahi). Pehle leader-side read set + conflict check banega; uske baad locks. Tab tak hot keys: merge operators (replicated, conflict-free).
