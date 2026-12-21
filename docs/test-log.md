# Test log (verification har din ka)

Har din ke baad ye sab chalaya gaya: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo doc` (warnings = error), aur `cargo test --workspace` **3 baar** (flaky concurrency tests pakadne ke liye). Sab green. "Ignored" tests alag se `--release -- --ignored` se chalte hain (neeche).

## Workspace test counts (aaj ki sthiti, Day 25)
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
| wisedb-lang `lang` | 18 |
| wisedb-server `grpc` | 8 |
| wisedb-server `auth` / `tls` | 3 / 3 |
| wisedb-server `cluster` | 4 |
| wisedb-raft `cluster` | 9 |
| wisedb-bench `smoke` | 1 |
| wisedb-raft `failstop` | 2 |
| wisedb-exec `exec` | 10 |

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
| 21 | lang 12 | `not` ka handling band -> 3 fail |
| 32 | server auth 3, tls 3, cluster +2, unit +2 | interceptor compare hata diya -> execute+raft auth fail; transport token/TLS na lagaye -> cluster tests fail (30 s timeout) |
| 31 | raft failstop 2, lang +5 (depth/size), server grpc +3 (session expiry) | apply mein `is_node_local` check band -> failstop fail (pehle test hollow tha, theek kiya); reaper sweep band -> 2 expiry tests fail; depth: fix se pehle STATUS_STACK_OVERFLOW |
| 28 | bench smoke 1 | n/a (bench/demo naapte hain, mutation lagu nahi) |
| 27 | raft cluster +1 (chaos: kill + partition, 3 seeds) | `read_barrier` hamesha `Ok` -> chaos fail (stale node ne acked writes miss ki) |
| 26 | raft cluster +2 (strong barrier, partitioned old leader) | `read_barrier` hamesha `Ok` -> dono naye tests fail |
| 24-25 | raft cluster 6, server cluster 2 | `install_snapshot` khaali -> 1 fail (snapshot test); apply mein ops hata diye -> 5 fail |
| 23 | server grpc 5, lang +1 | session lookup hamesha naya session -> 1 fail |
| 22 | exec 10 | `plan_filter` ko `Filter::None` kiya -> 1 fail (nearest test) |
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
| Run | Commit | Nateeja |
|---|---|---|
| 5, 7-12 | Day 7, 9-14 | green (Windows + Ubuntu) |
| 6 | Day 8 | **fail**: compaction starvation bug, run 7 mein fix |
| 13 | Day 15 (`a92351c`) | **Ubuntu fail** (Tests step, exit code 101); Windows pass |
| 14-17 | Day 16-19 | green |

**Run 13 ka karan abhi pata nahi.** GitHub ke logs bina login ke nahi milte (403); sirf itna dikha ki Tests step mein koi test fail hua. Local (Windows) par check kiya: `encoding_props` 300,000 cases (default 2,000) pass; storage + txn + catalog tests 6 baar loop mein pass. Aglay runs same code par green, to sabse sambhav flaky (timing/random) hai, par **sabit nahi**. Dobara ho to Actions page se log dekhna hoga: https://github.com/shubh-soubhagya/wisedb/actions/runs/50603428476
Day 20 commit (`cc460d6`) ka run abhi check nahi hua.

## Ek flaky test jo abhi pakda nahi gaya (Day 21 par dikha)
Day 21 ke workspace test (3 run) mein run #2 mein **wisedb-storage ka ek test FAIL** hua (123 pass, 1 fail). Naam pakda nahi gaya: us run ka output maine sirf pass-count tak filter kiya tha. Dobara: storage lib tests akele 12 baar aur poora workspace 10 baar, **sab pass**. To ye bahut kam hone wali flakiness hai (lagbhag 1 / 25+ runs), jo Ubuntu CI run 13 ke fail se jud sakti hai, par **sabit nahi**.
Sabse sambhav shak: timing-sensitive storage tests (background flusher / group commit / compaction ka intezaar). Ye anuman hai, kisi test ko doshi nahi thehraya.
**Agla kadam:** jab bhi dobara ho, poora output save karo (`cargo test --workspace 2>&1 | tee out.txt`), sirf counts nahi, taaki test ka naam aur panic message mile.

**Day 22 update:** workspace 3 run, har ek ka poora output save kiya (229 pass, 0 fail, 7 ignored, teeno run). Flaky storage test is baar nahi dikha, to naam abhi bhi nahi pata.

**Day 23 update:** workspace 3 run, har ek ka poora output save (235 pass, 0 fail, 7 ignored, teeno run). Flaky storage test phir nahi dikha.

**Day 24-25 update:** workspace 3 run, har ek ka poora output save (243 pass, 0 fail, 7 ignored, teeno run). Flaky storage test phir nahi dikha.
**Raft checkpoint (haath se, release, 3 processes):** 10,000 sequential writes leader ke through = 3m52s (~43 writes/s, har write 3 nodes par fsync); teeno nodes ka poora data md5 se identical. Leader kill -> naya leader, writes chale, purana node wapas aakar catch up, teeno phir identical.
**Pakda gaya khokhla test:** pehla snapshot test pass ho gaya par log purge hua hi nahi tha (snapshot kabhi bheja nahi gaya). Ab test assert karta hai ki leader ka log purge ho chuka hai.
