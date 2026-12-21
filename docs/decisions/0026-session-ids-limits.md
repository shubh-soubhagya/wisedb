# 0026: Server-diye session ids aur request limits

**Faisle:**
1. Session id sirf server banata hai (`OpenSession`, 128-bit OS-RNG). Anjaana id `NOT_FOUND`, kabhi auto-create nahi: warna guess/typo chupchap naya khaali session bana deta aur transaction kho jaati.
2. Cluster mein session node-local rakha (transaction buffer us node ki memory mein). Replicate karne se Raft log mein txn-state aata; abhi nahi. Price: leader badalne par client naya session kholta hai.
3. Executor deadline cooperative (scan har 256 items par dekhta hai). Timeout par khuli txn rollback nahi hoti: session ka reaper (max txn age) karta hai; client ko `DEADLINE_EXCEEDED`/`TIMEOUT` milta hai. Cluster `propose` timeout par "outcome unknown" (write ho bhi chuka ho sakta hai).
4. Result rows seema par error, kaatna nahi (silent truncation galat nateeja hai).
5. Server message limit 256 MiB: Raft usi service par hai aur `GrpcTransport` 256 MiB tak bhejta hai (tonic ka default 4 MiB hota to bada Raft message mana ho jaata). Execute ki 16 MiB seema parser (`MAX_SCRIPT_BYTES`) lagata hai. Alag limit tab jab Raft alag port par jaaye.
6. Error code enum alag se; purana `error` string compat ke liye rehta hai. `ModelError`/`TxnError` `#[non_exhaustive]` hain, isliye unke match mein wildcard (-> `Internal`) zaroori; `ExecError`/`ErrKind` ke match exhaustive.
7. Shutdown aur fail-stop ek hi raasta (`serve()`): drain, in-flight, gRPC, Raft, flush.
