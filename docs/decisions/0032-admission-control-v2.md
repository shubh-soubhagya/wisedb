# 0032: Admission control v2

Day 38 (`docs/plan/master-plan.md`).

## Faisla
- Har class (read / write) ka semaphore + bounded queue. `--max-inflight` default **cores x 4** (min 8; pehle 256), `--max-queued` inflight x 4, `--queue-timeout-ms` 50.
- **BUSY** = gRPC `RESOURCE_EXHAUSTED` + metadata `wisedb-code: 10`, `retry-after-ms`. Plan mein alag code tha; status wahi rakha taaki purane client chalte rahein, aur saare RPC (stream, Prepare, OpenSession) ek jaisa jawab dein. Row-limit wale `RESOURCE_EXHAUSTED` mein ye metadata nahi.
- **Class request ke `consistency` field se** (EVENTUAL aur `FetchMore` = read). Parse karke tay karna matlab bhare server par pehle kaam karna. Seema: koi write EVENTUAL ke saath bheje to read lane mein jayega; `SET consistency` statement se banaya session-level write lane mein hi rehta hai.
- **Blocking pool** = dono lanes ka jod + 32 (plan: barabar). Barabar rakhne par andar ka blocking kaam requests ke peeche atak sakta tha.
- CLI BUSY par `retry-after-ms` se badhte backoff ke saath 5 baar tak (BUSY request chali hi nahi, isliye safe). "Doosra node" nahi: CLI ke paas ek hi address hai.
- Metrics: `Gate::stats()`; BUSY badhe to server har 10 s par log karta hai. Metrics endpoint abhi nahi.

## Little's law
`L = lambda x W`: ek saath chalte requests = aane ki raftaar x har ek ka waqt. 5 ms ki request aur 2,000 req/s ke liye L = 10. Queue ~ `lambda x queue_timeout` = 2,000 x 50 ms = 100.
Tune karne ka tareeka: apne load par `bench_admission` (ya apna load) alag `--max-inflight` par chalao; throughput badhna band ho aur p99 badhne lage wahi seema.

## Naap (dekho benchmark)
Plan ki umeed (chhota inflight = behtar p99) **aadhi hi** sahi nikli: 64 clients par p99 behtar; 256 clients par per-attempt p99 behtar par throughput ~20% kam aur retries samet p99 kharab. Default cores x 4 rakha (plan ke mutabiq) par bhaari, chhoti requests wale load par bada `--max-inflight` / `--max-queued` behtar ho sakta hai.

## Seema
- Stream poori der permit rakhta hai: `cores x 4` dheeme stream clients us lane ko bhar sakte hain (idle timeout 30 s, stream timeout 600 s).
- `OpenSession`, `Prepare` bhi write lane se guzarte hain.
- Queue ginti se bandhi hai, request bytes se nahi.
