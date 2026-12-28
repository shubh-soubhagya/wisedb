# 0062: Group commit delay (`commit_delay_us`)

## Sandarbh

Strict commit fsync ka intezaar karta hai. Jaise hi ek leader ka fsync khatam hota hai, jo writer sabse pehle jaagta hai wo
turant agla leader ban jaata hai, jabki baaki abhi apna agla record daal bhi nahi paaye: batch chhote rehte hain (16 threads
par ~8 commits per fsync).

## Faisla

`wait_durable` wala leader `pending` uthane se pehle `commit_delay_us` (default 200) rukta hai, par sirf tab jab kam se kam
`commit_siblings` (default 4) records fsync ke baaki hon (Postgres ke `commit_delay` / `commit_siblings` jaisa).

- Ginti `appended - synced` hai, to Async records bhi ginte hain. Unki wajah se akela Strict writer zyada se zyada
  `commit_delay_us` ruk sakta hai.
- Rukne ke dauran `syncing = true`: doosra leader nahi banta. Rotation (`drain`) bhi itni der ruk sakti hai.
- Intezaar `yield_now` loop se: Windows par `sleep` ka tick microseconds se bahut bada hai. Keemat: leader ka ek core
  itni der busy.
- Background syncer (Async) aur `drain` delay nahi karte. Durability ka wada nahi badla: ack ab bhi fsync ke baad.

## Nateeja

8 / 16 / 64 threads par +34% / +25% / +15% txn/s, p99 lagbhag wahi (`docs/benchmark.md`, Kaam A).

## Nahi apnaya

`sync_data`, WAL preallocation (Windows par <4%; Linux microbench mein dono saath 2.7x, engine mein abhi nahi), write-through
(power-safe cache ke bina durable nahi).

## Seema

200 us ~2.7 ms wale fsync par chuna hai. Bahut tez disk par ye delay fsync se bada ho sakta hai aur raftaar ghata sakta hai:
wahan naapo, zaroorat ho to `--commit-delay-us 0`.
