# Raft replication (`wisedb-raft`)

openraft 0.10 par. 3 nodes ek hi data replicate karte hain; leader write leta hai, majority ke paas log pahunchne par commit.

## Kya replicate hota hai: statement replication
Log ki entry = `Command { ops: Vec<Op> }` (ek **atomic transaction**). Har node apni state machine mein wahi `Op`s **serial order** mein `Executor::execute_atomic` se chalata hai.

Plan mein serialized `WriteBatch` tha (write-set + `ts = log index`). Hum ne nahi kiya, kyunki commit ka conflict-check (`recent` map, GC watermark) har node ki **local** halat par nirbhar hai: leader ka koi purana reader watermark rokta hai, follower ka nahi, to ek hi write-set par leader abort aur follower commit ho sakta tha. Serial statement apply mein conflict ka sawaal hi nahi, aur sab nodes par nateeja (galti bhi) wahi.

Keemat: har node par statement dobara plan/execute hota hai (write-set apply se zyada kaam), aur Begin..Commit ke beech reads sirf writes se pehle chalte hain, commit par unki jaanch ke saath (decision 0057).

## Hisse
| File | Kaam |
|---|---|
| `types.rs` | `Command`, `CommandResult`, `TypeConfig` (`D=Command`, `R=CommandResult`, `NodeId=u64`, `Node=BasicNode`) |
| `store.rs` | `LogStore`: log, vote, committed, purged, last-log-id; alag `Db` directory, `SyncMode::EveryWrite` |
| `sm.rs` | `StateMachine`: apply, snapshot build/install, applied marker |
| `network.rs` | `Transport` trait, `Client` (RaftNetworkV2), `handle_rpc` (server side); payload JSON |
| `node.rs` | `RaftNode`: start, initialize, propose, leader, handle_rpc |

## Applied marker (crash safety)
"Ye entry apply ho gayi" ka marker (`raft.applied` = last log id + membership) **usi transaction** mein likha jaata hai jisme entry ka asar hai (`execute_atomic(ops, meta)`). Crash ke baad na entry do baar chalti hai na adhi. Jo entry fail hoti hai (deterministic galti) uska marker alag likhte hain, kuch data nahi badalta.

## Log store alag Db mein
Plan mein data engine ke andar `[0xF0]`/`[0xF1]` prefix the. Humne alag directory (`<data>/raft`) mein alag `Db` rakha: data engine MVCC keys (`escaped key ++ ts`) ke liye hai, raw log keys wahan compaction/GC ko bigaadti. Engine wahi LSM hai. Log `EveryWrite` sync: vote aur log durable hone se pehle ack nahi.

## Snapshot
`ModelDb::dump_data` (model key range `0x00..0x20` ke latest versions + marker, ek hi storage-snapshot se) JSON mein. Install: purana data mita kar likhna, marker ke saath, ek transaction mein; ANN graphs hata dete hain. Snapshot maang par banta hai (disk par nahi rakhte). `snapshot_every` entries ke baad Raft snapshot banata hai aur purana log purge hota hai (`keep_after_snapshot` chhod kar).

## Server (cluster mode)
`wisedb-server --data d1 --id 1 --peers 1=127.0.0.1:7901,2=...,3=...`; sabse chhote id wala node `initialize` karta hai. Data `<dir>/db`, log `<dir>/raft`. Raft messages `Raft` gRPC RPC par.
- **Write** (CreateTable, DropTable, CreateIndex, Insert, Remove, Modify, PutKv): ek Command. Follower par mana + `leader_addr`; CLI khud leader par dobara bhejta hai (jab tak kuch chala na ho).
- **Begin..Commit**: beech ke writes session mein jama, Commit par **ek** Command (atomic). Begin leader par hi.
- **Read**: local. Follower par sirf `EVENTUAL` level mein, warna leader ka pata de kar mana. (Asli tunable consistency Day 26.)

## Jo nahi hai
Dynamic membership (node jodna/hatana; abhi cluster bootstrap par fixed), forwarding, linearizable follower reads, Raft RPC par TLS/auth, batching (sequential single client ~43 writes/s: har write 3 nodes par fsync).
