# 0034: Memory budget, work_mem, max txn size

**Status:** accepted (Day 44)

## Problem
Ek badi query ya ek bada transaction poora server gira sakta tha: result buffers, write set, HNSW graph aur cache ki koi
saanjhi ginti ya seema nahi thi.

## Faisla

### 1. `MemoryAccountant` (`wisedb-storage/src/memory.rs`)
Har hisse ka ek atomic counter: `block_cache`, `memtables`, `table_index_bloom`, `hnsw`, `query_buffers`, `txn_buffers`.
`total` hamesha usi snapshot ke hisson ka jod hai.

- **Gauge** (cache, memtables, index+bloom, HNSW): maalik ke paas size pehle se hai; `Executor::memory_usage()` padhte
  waqt `set` karta hai. Flush/compaction ke code mein koi hook nahi.
- **Reservation** (query aur txn buffers): RAII; statement/txn kisi bhi raaste se khatam ho, bytes wapas.

Storage crate mein isliye ki yahi sabse neeche ka crate hai jise model, exec aur server teeno dekhte hain.

### 2. `--work-mem` (default 64 MiB)
Ek statement ke buffers: Fetch ka nateeja, Remove/Modify ka row set, hybrid ke matching keys + candidates + rows,
nearest ke rows, cursor ka ek page. Paar ho to `ExecError::WorkMemExceeded` (`RESOURCE_EXHAUSTED`). Disk spill nahi.
Streaming `Fetch` par nahi lagta: uski memory `--stream-chunk-bytes` se pehle hi bandhi hai.

### 3. `--max-txn-bytes` (default 64 MiB)
`Txn` har `put`/`delete`/log par write set ka hisaab rakhta hai (overwrite do baar nahi gina jaata) aur seema paar karne
wale write ko `TxnError::TooLarge` se mana karta hai, yaani bada statement aadhe mein hi rukta hai. Executor use
`ExecError::TxnTooLarge` banata hai aur poori transaction rollback karta hai (adhoora statement commit na ho sake).
Vector index log commit par judta hai, isliye ye error `Commit` par bhi aa sakta hai.

**Raft apply mein koi seema nahi.** Node-local config se apply fail hona replicas ko alag kar deta. Cluster mode mein
leader propose se PEHLE jaanchta hai (Insert/PutKv/Modify ke data bytes, txn buffer ka jod).

### 4. Budget ke paas: `--memory-budget` (default RAM ka 50%)
Har `Execute`/stream/cursor/prepare/open-session admission se pehle:
1. Block cache ko itna rakho ki total budget ke **80%** mein samaye (dabav hate to wapas asli capacity tak).
2. Phir bhi total **90%** ya upar ho to request `RESOURCE_EXHAUSTED` (`retry-after-ms` ke saath), queue mein lagne se pehle.

Jis session mein transaction khuli hai uske `Execute` ko nahi rokte: warna `Commit`/`Rollback`, jo memory chhodte hain,
bhi atak jaate. Wo txn `max_txn_bytes` se bandhi hai.

Storage defaults budget se **ghat** sakte hain, badhte nahi: cache `min(32 MiB, budget/4)`, memtable
`min(4 MiB, budget/16)` (kam se kam 64 KiB).

### 5. Stats
`Op::ShowMemory` (placeholder `{{KW_MEMORY_STATS}}`): har hissa, total, budget. Server BUSY/memory reject ke log ke
saath `memory:` line bhi chhaapta hai.

## Seemayein
- Ginti andaaza hai (allocator overhead, fragmentation, tokio/gRPC buffers, Raft log shamil nahi). Budget asli RAM se
  chhota rakho.
- Cache ke alawa koi hissa dabav mein chhota nahi hota (memtable ka jabardasti flush nahi, HNSW evict nahi). Agar sirf
  index/bloom/HNSW hi budget ke 90% se upar hon to server naye requests mana karta rahega jab tak bada budget dekar
  restart na ho.
- Cluster mein `Remove`/`Modify` ka asli write set limit nahi hota.
- Index lookup ke pks pehle jama hote hain, phir gine jaate hain.
- RAM detection container (cgroup) limit nahi dekhta.
- Abhi `ORDER BY`/aggregate nahi hain; jab aayein to unke buffers isi `WorkMem` se charge hone chahiye.
