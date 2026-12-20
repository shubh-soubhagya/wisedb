# Test log (verification har din ka)

Har din ke baad ye sab chalaya gaya: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo doc` (warnings = error), aur `cargo test --workspace` **3 baar** (flaky concurrency tests pakadne ke liye). Sab green. "Ignored" tests alag se `--release -- --ignored` se chalte hain (neeche).

## Workspace test counts (aaj ki sthiti, Day 20)
| Crate / file | Tests |
|---|---|
| wisedb-storage (unit + db_tests) | 124 (2 ignored) |
| wisedb-storage `api_surface` | 7 |
| wisedb-storage `logging` | 1 |
| wisedb-txn (unit + proptest) | 19 |
| wisedb-txn `api_surface` | 2 |
| wisedb-model lib unit (`ann`) | 1 |
| wisedb-model `ann` | 5 (2 ignored: 100k checkpoints) |
| wisedb-model `catalog` | 6 |
| wisedb-model `encoding_props` | 12 |
| wisedb-model `hnsw` | 10 (1 ignored: tuning) |
| wisedb-model `hybrid` | 7 (1 ignored: latency) |
| wisedb-model `store` | 7 |
| wisedb-model `vector` | 6 (1 ignored: brute-force speed) |

## Din ke hisaab se (naye tests)
| Din | Naya kya | Mutation check |
|---|---|---|
| 8 | compaction + starvation test (L0 <= trigger+1) | n/a |
| 9 | MVCC keys, `MvccDb` | n/a |
| 10 | txn: snapshot isolation proptest | n/a |
| 11 | GC, `expand_range` | `expand_range` ko identity kiya -> boundary test fail |
| 12 | group commit, cache, bench | n/a |
| 13 | config, logging, metrics | n/a |
| 14 | crash proptest (Restart/TornCommit), API freeze | WAL truncation hataya -> torn-commit test fail |
| 15 | model: catalog 6, encoding_props 12 (order checkpoint) | n/a (pehli baar mein pass) |
| 16 | `Txn::scan` (+2 txn tests), store 7 | upsert mein purani index entry na hatana -> 2 fail |
| 17 | vector 6 | upsert mein purana vector na hatana -> 1 fail |
| 18 | hnsw 10 | backlink banana band -> 7/10 fail |
| 19 | ann 5 + 1 unit | n/a (checkpoint neeche) |
| 20 | hybrid 7 | filter closure tod diya -> 3 fail (pehli koshish mein mutation laga hi nahi tha; dobara sahi kiya) |

## Ignored / release naap
| Test | Command | Nateeja |
|---|---|---|
| 1M puts + 5M overwrites (Day 8) | `cargo test --release -- --ignored` | pass (~67 s), disk bounded |
| Brute-force speed (Day 17) | `... -p wisedb-model --release --test vector -- --ignored --nocapture` | 10k x 128d top-10 ~28 ms |
| HNSW tuning (Day 19) | `... --test hnsw -- --ignored --nocapture tuning` | `docs/concepts/hnsw.md` ki table |
| 100k clustered checkpoint (Day 19) | `... --test ann -- --ignored --nocapture checkpoint_100k_clustered` | recall@10 0.970 (ef=64), ANN 1.6 ms, exact 272 ms, build 57 s |
| 100k uniform worst case (Day 19) | `... checkpoint_100k_uniform_worst_case` | recall@10 0.82 (ef=512), 12 ms, build 188 s. **Pehla run fail hua** (0.32, uniform + f64); dekho decision 0017 |
| Hybrid latency (Day 20) | `... --test hybrid -- --ignored --nocapture` | `docs/concepts/hybrid-query.md` ki table |

## CI (GitHub Actions)
Runs 5, 7-11 green (Windows + Ubuntu). Run 6 (Day 8 commit) fail hua: compaction starvation bug, run 7 mein fix. Day 14 ke baad ke runs is log mein tab tak nahi jab tak check na kiye ho.
