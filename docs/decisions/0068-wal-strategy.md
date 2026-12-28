# 0068: WAL strategy (single WAL, cluster mein Raft log hi WAL)

## Sandarbh

Cluster node par har write do logs mein jaata tha: Raft log (fsync) aur state machine ka WAL (`--apply-sync batch`: har
apply batch par ek aur sync, decision 0028).

## Faisla

1. **Har node par ek hi WAL.** Kai WAL files hon to multi-model txn ko kai files mein atomic likhna padta (2PC ya global
   LSN). Partition sharding ke saath aayega: har range ka Raft log hi uska WAL.
2. **Cluster mein state machine ka WAL band** (`DbOptions::wal_disabled`, `--apply-sync none`, opt-in; default `batch` hi). `batch` /
   `every` pehle jaise hain. Single-node mein kuch nahi badla; wahan `none` mana hai.
3. **Raft log group commit:** `append` entries likh kar turant lautta hai, `wisedb-raftlog` thread jama appends ko ek fsync
   se pakka karke callbacks kram mein chalata hai. `save_committed` ab `Async` hai (openraft ise optional maanta hai).

## Sahi rehne ke niyam (`wal_disabled`)

- **Flush = poora cut.** Rotation saari families freeze karta hai; flusher us cut ki saari SSTables banakar manifest ka ek
  edit likhta hai. Isliye disk par hamesha writes ka poora prefix hota hai, aur `raft.applied` marker apne data ke saath.
  Alag-alag flush hota to entry aadhi bachti ya dobara apply hoti.
- **Purge <= flushed.** `build_snapshot` marker padhta hai, phir `Db::sync` (= flush), phir wahi index lautata hai.
- **`Db::sync` = flush:** vector graph checkpoint aur JSON snapshot install wahi bulate hain, to unki file data se aage
  nahi ja sakti.
- **TTL expiry seema** sirf flush ho chuke marker ki ghadi tak badhti hai (startup, snapshot build/install).
- **Restart:** SSTables kholo, openraft `applied + 1` se `committed` tak Raft log dobara apply karta hai.
- **Akele kholna mana:** folder mein `NOWAL` marker; server bina cluster flags ke use kholne se inkaar karta hai.

On-disk formats (WAL, SSTable, manifest, Raft log) nahi badle.

## Keemat / jokhim

- Crash ke baad replay lamba (aakhri flush se; seema: MemTable size aur `max_wal_age_secs`, default 300 s).
- `committed` `Async` hai: power cut ke baad node thodi der purana state dikha sakta hai (EVENTUAL reads), jab tak cluster
  commit dobara na aaye.
- Expired data ka safai `snapshot_every` (5000 entries) tak ruk sakti hai; kam likhne wale cluster mein lambe samay tak.
- Majority nodes ka Raft log hi durability hai; Raft log kharab = us node ka aakhri flush ke baad ka data gaya.
- Purani binary is folder ko akele khole to `NOWAL` nahi maanti aur purana data dikhati hai.

## Nahi kiya

WAL preallocation + `sync_data` (Kaam A: WSL2 par 2.7x, Windows par ~3%): Linux par engine bench / crash test abhi nahi chale.

## Tests

`db_tests.rs` (Day 69 hissa), `db/nowal_tests.rs` (flush ke beech crash), `store.rs` (group commit, torn tail),
`tests/nowal.rs` (restart replay, purge).

## Benchmark

Abhi baaki: cluster writes/s (16 clients) aur fsyncs per write, pehle (`--apply-sync batch`) vs baad (`none`).
