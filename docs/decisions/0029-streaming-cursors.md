# 0029: Lazy pipeline, streaming RPC aur cursors

**Faisle:**
1. **Executor lazy pipeline** (`wisedb-exec`): `source -> filter -> take(limit) -> project`. Source model layer ka lazy iterator hai (`scan_rows_iter`, `find_by_index_iter`, `scan_partition_iter`, `scan_docs_iter`). `Fetch`, `execute_stream` aur cursor teeno wahi pipeline chalate hain.
2. **`ExecuteStream`** (server stream): chunk = max `--stream-chunk-rows` (1000) rows ya `--stream-chunk-bytes` (1 MiB). Aakhri chunk par `end_of_stream`; stream uske aur `error` ke bina khatam ho to client use adhura maane. Galti aakhri chunk mein (`error`, `code`, `leader_addr`). Streaming par `--max-result-rows` lagu NAHI (bade nateeje hi iska maqsad hain); poore stream par `--stream-timeout-secs` (600).
3. **Backpressure:** producer (blocking thread) bounded channel (`--stream-buffer-chunks`, 4) par rukta hai. Receiver gaya to `send` fail -> scan aur snapshot turant chhootte hain. Client zinda par padh nahi raha to `--stream-idle-secs` (30) baad chhod dete hain.
4. **Cursor** (`OpenCursor/FetchMore/CloseCursor`): sirf named session mein, ek `Fetch` statement. Snapshot txn pakadta hai; har `FetchMore` pichhli row ki raw key ke BAAD se scan dobara kholta hai (iterator txn ko udhaar leta hai, isliye struct mein rakh nahi sakte). Seemayein: `--cursor-idle-secs` (60), umar `--txn-max-secs`, `--max-cursors` (8) per session, `--max-fetch-rows`. Aakhri page par khud band.
5. **Cluster:** STREAM aur cursor par wahi read-rules (STRONG = leader + read barrier; follower redirect; EVENTUAL = local). Stream ke andar write statement Raft se jaata hai. Cursor node-local hai.

**Format:** storage/WAL format nahi badla. Proto mein sirf naye RPC/messages (purane client chalte hain).

**Backpressure ka naap (release, alag processes, 100k rows x 2 KB = ~200 MB nateeja, client ek chunk padh kar ruk gaya):**

| client HTTP/2 window | server memory (baseline ke upar) | client memory |
|---|---|---|
| 64 KiB | +15 MB, phir flat | 8 MB |
| 1 MiB | +4 MB, phir flat | 9 MB |

**Jo samajh nahi aaya:** ek hi process mein server+client wale debug test mein ruka hua scan window se bahut aage nikalta hai (16 KiB window: ~5.6 MB, 64 KiB: ~19 MB, 128 KiB: ~35 MB, 256 KiB: 40 MB ki poori table). Alag processes mein server memory flat thi, isliye use bound maana hai; par wajah pata nahi, aur maine default client window par alag-process naap nahi kiya. Test `slow_client_holds_...` isi liye 16 KiB window use karta hai.

**Limits:**
- `Remove`/`Modify` abhi bhi saari matching rows memory mein jama karte hain; hybrid `nearest` ka filter bhi (Day 37: work_mem).
- `nearest` aur `kv get` ek hi chunk mein (stream nahi).
- Stream poori der session ka lock aur ek in-flight slot rakhta hai: usi session ki doosri request intezaar karti hai.
- CLI: bade nateeje ki column chaudai pehle chunk se tay hoti hai; aage ki lambi cells border se bahar nikalti hain.
