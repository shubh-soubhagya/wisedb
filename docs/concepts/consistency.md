# Tunable consistency (Day 26)

**Sawaal:** cluster mein read kis node se, aur kitna taaza data milna chahiye?

| Level | Kahan chalta hai | Guarantee | Keemat |
|---|---|---|---|
| `STRONG` (default) | sirf leader | **Linearizable**: har wo write dikhta hai jo read shuru hone se pehle acknowledge ho chuka tha | majority se ek round trip (ReadIndex) |
| `EVENTUAL` | koi bhi node | purana data ho sakta hai (follower peeche, ya kata hua purana leader) | koi network nahi, sabse sasta |

## STRONG kaise kaam karta hai (`RaftNode::read_barrier`)
1. Node leader hai? Nahi to error + `leader_addr` (client wahan dobara bhejta hai).
2. `ensure_linearizable(ReadPolicy::ReadIndex)`: leader majority se confirm karta hai ki wo ABHI bhi leader hai, aur `read_log_id` (committed point) tak apna state machine apply hone tak rukta hai.
3. Uske baad local read. Ye har pehle acknowledge hue write ko dekhti hai.

**Sirf `is_leader()` kyun kaafi nahi:** partition mein phasa purana leader khud ko leader maanta rahta hai, jabki baaki do naya leader chun chuke hote hain. Barrier ke bina wo stale data "strong" bana kar de deta. Barrier mein majority nahi mili to read **mana** (error), stale nahi diya jaata. Test: `partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong`.

## Level kaise set hota hai
- Script mein `SetConsistency` command (aapke language TOML ke words), session ke liye.
- gRPC `ExecuteRequest.consistency` field (is request ke liye).
- Kuch na diya to STRONG (surakshit default).
- Single-node (non-cluster) mode mein sab local aur strong hai, level sirf yaad rakha jaata hai.

## Limits
- Barrier ka latency leader-to-majority round trip hai; `LeaseRead` (clock par bharosa) abhi nahi liya.
- Follower-read-with-barrier (follower leader se `read_log_id` le kar local padhe) abhi nahi; STRONG follower par redirect hota hai.
- Writes hamesha leader + majority (level unko nahi badalta).
