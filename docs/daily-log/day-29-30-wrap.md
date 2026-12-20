# Day 29-30: Buffer, docs, cleanup

**Kiya:**
- Benchmark ki galat vyakhya sudhari (hybrid ka asli kaaran: filter column par index nahi); bench ab index ke saath/bina dono naapta hai.
- `README.md` poora naya: sahi status, "jaldi shuru karo" commands (server, CLI, 3-node cluster, demo, bench) aur maloom limits ki list. Quickstart ko asli binaries se chala kar verify kiya (server + CLI script: create, insert, get theek).
- CI: Day 19 se Day 28 tak ke saare GitHub Actions runs green.

**Aapke liye baaki (maine nahi kiya, aapka kaam hai):**
- `lang/wisedb.lang.toml` ke 42 `{{...}}` placeholders bharna: apni language ke shabd. Tab tak server/CLI `lang/test.lang.toml` (dummy words) se chalte hain.

**Khule sawaal / aage ke kaam:**
- Bina index wale filter ka scan sasta karna (sirf filter column decode).
- HNSW graph persistence (restart par rebuild).
- Dynamic cluster membership, Raft RPC par TLS/auth, cluster mein transaction ke andar reads.
- `EveryN` WAL trade-off aur `#[non_exhaustive]` options par aapka faisla.
- Ek purana unidentified flaky storage test (Day 21 aur CI Day 15 par ek-ek baar dikha) Day 22 ke baad kisi run mein nahi dikha.
