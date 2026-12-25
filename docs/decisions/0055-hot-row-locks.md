# 0055: Hot row par row lock ka throughput

0040 ke upar. Dikkat: 64 threads, ek hot row: ~253 txn/s. Andaaza "fsync ke peechhe serialized" tha, profile nahi hua tha.

## Naapa

Temporary instrumentation (per transaction, interactive raasta): kul 3485 us, fsync **1.00** per txn, jisme 2239-3014 us agla locker pichhle commit ke fsync ka intezaar (`lock_key` -> `await_durable`). Single-thread Strict bhi ~306 commits/s hai (3.3 ms fsync). Yaani andaaza sahi tha. Lock khud WAL append ke baad hi chhoot jaata hai.

Async session (fsync 0.07 per txn) par bhi sirf 720-795 txn/s tha: doosra bottleneck. Har release `notify_all` karta tha, to 63 waiters jaagte the aur 62 wapas sote the (~1.2 ms per handoff).

## Faisle

1. **Har waiter ka apna condvar.** Lock chhootne / deadlock par sirf wahi jaagta hai jise jagana hai.
2. **Ek hi request (script) wali transaction fsync ke intezaar ko aakhir tak taalti hai** (`Txn::defer_lock_durability`). `lock_key` pichhle commit ke sirf WAL + MemTable mein pahunchne ka intezaar karta hai, uski value pin karta hai aur uska ts `barrier` mein likhta hai. `execute_script` jawab dene se pehle `barrier` tak durable hone ka intezaar karta hai, har raaste par (commit, rollback, error, khuli transaction).

## Safe kyun

- **Client ko na-durable data nahi:** script ka koi nateeja `execute_script` lautne se pehle bahar nahi jaata. (Streaming / cursor is raaste se nahi jaate.)
- **Ack:** dependent commit ka ts bada hai; durable prefix ka niyam use predecessor ke baad hi ack karta hai.
- **Crash:** predecessor ka WAL record lock chhootne se **pehle** append hota hai, to dependent record uske baad hai. Replay toote record par rukta hai: dependent bina predecessor ke nahi bach sakta.
- **Fsync / write fail:** manager poisoned; dependent commit ack nahi hota, aur jis statement se na-durable value padhi gayi wahan se nateeje kaat diye jaate hain, khuli txn rollback.
- **Isolation:** lock mere paas hai, to pichhle commit ke baad us key ko koi aur commit nahi kar sakta. Snapshot wale aam readers ko na-durable value pehle jaisi nahi dikhti.

## Jo safe nahi ho sakta (interactive)

`lock` ka jawab client ko milta hai aur wo usi se nayi value banata hai. Niyam: client ko durable data hi dikhe. To `T(n+1)` ka write `T(n)` ke fsync ke **baad** hi ban sakta hai, aur dono ek fsync mein kabhi nahi aa sakte: ek hot row par zyada se zyada 1 commit per fsync. Napa 255-322 txn/s is seema par hi hai. Isse tez chahiye to: poori transaction ek request mein, merge operator (0038), ya `Async` durability.

## Numbers (`bench_locks -- locks`, 64 threads, 3 runs, Windows laptop)

| mode | pehle | baad |
|---|---|---|
| row lock, interactive | 283-290 | 255-322 |
| row lock, ek script | 297-303 | 7,107-8,040 |
| row lock, Async | 720-795 | 3,544-3,677 |

## Seema

- Script literal values hi likh sakta hai (query language mein `n + 1` nahi): fayda un transactions ko hai jinhe padhi value se hisaab nahi karna (status badalna, lock + filter wala update).
- Fsync fail wala poora raasta (script ke beech) test nahi: storage mein fsync failure inject nahi hota; txn level par write failure test hai.

## Format

Disk / wire format nahi badla.
