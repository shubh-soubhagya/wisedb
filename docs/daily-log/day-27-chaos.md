# Day 27: Chaos test

**Banaya:** `wisedb-raft/tests/cluster.rs` mein `chaos_kill_and_partition_never_lose_acked_writes`. Test network mein `isolated` set (partition) pehle Day 26 mein aaya tha; ab har `MemTransport` ko apna address pata hai.

**Test kya karta hai (3 seeds, har seed 10 round):**
- Har round ek node kharab (kill ya partition) ya theek (restart / heal). Ek waqt mein sirf ek, to majority hamesha zinda.
- Har round 6 single-row writes, zyada-tar jo node khud ko leader maanta ho (kata hua purana leader bhi, jo timeout deta hai), 4s timeout.
- Har write teen tarah ka nateeja: **acked** (Ok mila), **maybe** (timeout/error: laga ya nahi pata nahi), saaf `NotLeader` (pakka nahi laga).
- Har round ke baad har zinda node par STRONG barrier try; jis ka barrier paas ho, uski local read mein **har acked id** honi chahiye (linearizability).
- Aakhir mein sab theek, sentinel write, phir: teeno nodes ke rows identical, har acked row maujood, har row ya acked ya maybe (koi anjaani row nahi).

**Numbers (per seed):** ~37-47 acked, 0-3 maybe; final rows == acked.

**Mutation (confirmed laaga):** `read_barrier` hamesha `Ok` -> chaos test fail: "node 3 ka STRONG read acked writes [48..53] nahi dekh paya" (seed 0x9E37..., round 8).

**Pehle hollow tha (meri galti):** pehle version mein target random node tha, to 40 mein se sirf ~10 write acked hue (baaki follower ne mana kiya) = kamzor chaos. Leader ko target karne se ~40 acked. Saath mein pehli mutation apply hi nahi hui thi (`cargo fmt` ne wo line tod di thi, python assert fail); dobara sahi laga kar check kiya.

**Limits:** in-process network (asli TCP/gRPC chaos nahi), ek saath ek hi fault, message delay/reorder/drop-random nahi, sirf partition aur kill.

**Agle din (28):** benchmark + demo app.
