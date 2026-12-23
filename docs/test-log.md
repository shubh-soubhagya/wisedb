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

## Day 33 update

**Workspace `cargo test --workspace` 3 run: 282 pass, 0 fail (teeno run).** Naye tests: wisedb-server `hardening` 10, wisedb-exec `exec` +3, wisedb-storage +1 (`flush_counter_is_visible_as_soon_as_flush_returns`), wisedb-cli +1, `failstop` mein health asserts. clippy `-D warnings` aur `cargo doc` (warnings = error) clean.

**Flaky test `metrics_count_operations` (CI run 50603428476, `left: 0, right: 1`):** wajah = `flushes` counter flusher thread mein state swap ke BAAD badhta tha; `flush()` swap dekhte hi lautta hai, to counter 0 dikh sakta tha. Fix: counter swap se pehle. Nayi test hook ke saath mutation (counter wapas baad mein) ne bilkul wahi `left: 0, right: 1` diya.

Neeche teeno runs ka poora output (`cargo test --workspace`).

<details><summary>Run 1</summary>

```text
   Compiling wisedb-storage v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-storage)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-txn v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-txn)
   Compiling wisedb-model v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-model)
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-bench)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 2m 04s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/95f909638bca1267\out\wisedb_bench-95f909638bca1267.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/3fc4c656296e4a8e\out\bench-3fc4c656296e4a8e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d6ca02d924da2f48\out\demo-d6ca02d924da2f48.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/0f6b31051d737c73\out\smoke-0f6b31051d737c73.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test error_kinds ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test documents ... ok
test script_runs_end_to_end ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test relational_crud_filter_limit_projection ... ok
test kv_drop_and_consistency ... ok
test conflicting_sessions_first_committer_wins ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.25s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 18 tests
test a_very_different_language_works_without_code_changes ... ok
test expression_precedence_parens_and_not ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test ambiguous_patterns_are_reported ... ok
test is_complete_tells_repl_when_to_send ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test semantic_checks_at_parse_time ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 18 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.58s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.24s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.24s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.81s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 14.45s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test documents_roundtrip_order_and_validation ... ok
test relational_crud_and_scan_order ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test distance_basics ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.60s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 9 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 25.81s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test raft_rpc_is_protected_too ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 4 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok
test many_concurrent_clients ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.68s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.05s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test cache::tests::evicts_least_recently_used ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::bad_input_is_rejected ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test memtable::tests::matches_btreemap_model ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 22.85s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::read_only_and_rollback_write_nothing ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.83s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test txn_signatures_are_frozen ... ok
test stats_and_error_shapes_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

</details>

<details><summary>Run 2</summary>

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.25s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/95f909638bca1267\out\wisedb_bench-95f909638bca1267.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/3fc4c656296e4a8e\out\bench-3fc4c656296e4a8e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d6ca02d924da2f48\out\demo-d6ca02d924da2f48.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/0f6b31051d737c73\out\smoke-0f6b31051d737c73.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test error_kinds ... ok
test script_runs_end_to_end ... ok
test conflicting_sessions_first_committer_wins ... ok
test errors_are_reported ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test documents ... ok
test secondary_index_is_used_and_maintained ... ok
test relational_crud_filter_limit_projection ... ok
test kv_drop_and_consistency ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 18 tests
test ambiguous_patterns_are_reported ... ok
test is_complete_tells_repl_when_to_send ... ok
test a_very_different_language_works_without_code_changes ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test expression_precedence_parens_and_not ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test semantic_checks_at_parse_time ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 18 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.71s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.28s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test bogus_vector_length_does_not_allocate ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test truncated_is_error_or_prefix_safe ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test desc_reverses_order ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.23s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.81s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 15.14s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test models_do_not_bleed_into_each_other ... ok
test documents_roundtrip_order_and_validation ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.08s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.62s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 9 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.27s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test raft_rpc_is_protected_too ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 4 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok
test many_concurrent_clients ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.70s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test batch::tests::clone_is_equal ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::concurrent_reads ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 27.26s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::reserved_keys_are_rejected ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.73s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

</details>

<details><summary>Run 3</summary>

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.97s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/95f909638bca1267\out\wisedb_bench-95f909638bca1267.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/3fc4c656296e4a8e\out\bench-3fc4c656296e4a8e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d6ca02d924da2f48\out\demo-d6ca02d924da2f48.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/0f6b31051d737c73\out\smoke-0f6b31051d737c73.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test conflicting_sessions_first_committer_wins ... ok
test error_kinds ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test relational_crud_filter_limit_projection ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test documents ... ok
test kv_drop_and_consistency ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 18 tests
test a_very_different_language_works_without_code_changes ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test ambiguous_patterns_are_reported ... ok
test expression_precedence_parens_and_not ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 18 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.63s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.31s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test concurrent_creates_never_share_an_id ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test key_roundtrip ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.28s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 10.07s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 14.69s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.05s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.59s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 9 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.94s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test raft_rpc_is_protected_too ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 4 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test cluster_over_tls_with_token_replicates ... ok
test transaction_is_one_atomic_replicated_command ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok
test many_concurrent_clients ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.67s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.03s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::ops_keep_insertion_order ... ok
test batch::tests::clone_is_equal ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_works_as_dyn_engine ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test memtable::tests::matches_btreemap_model ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 22.21s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::read_only_and_rollback_write_nothing ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.98s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

</details>


## Day 34 + 35 update

**Workspace `cargo test --workspace` 3 run: 296 pass, 0 fail, 7 ignored (teeno run).** Naye tests: server `cluster` 8 (4 naye), `auth` +1, txn `group_commit` 5, raft `batch_apply` 2 + `cluster` +1, lang +1, raft `addr` unit. clippy `-D warnings` aur `cargo doc` (warnings = error) clean. Mutation checks: `docs/daily-log/day-34-*.md`, `day-35-*.md`. Teeno runs ka poora output neeche.

<details><summary>Run 1</summary>

```text
   Compiling wisedb-storage v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-storage)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-txn v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-txn)
   Compiling wisedb-model v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-model)
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-bench)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 2m 39s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/042b0905024c7427\out\smoke-042b0905024c7427.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test error_kinds ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test conflicting_sessions_first_committer_wins ... ok
test documents ... ok
test kv_drop_and_consistency ... ok
test relational_crud_filter_limit_projection ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test is_complete_tells_repl_when_to_send ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test expression_precedence_parens_and_not ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test every_op_type_parses ... ok
test semantic_checks_at_parse_time ... ok
test scripts_comments_and_multiple_statements ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.74s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.24s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.21s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.32s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 14.30s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.99s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.62s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.44s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 26.28s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 8 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test peer_port_demands_a_client_certificate ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.37s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.03s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::evicts_least_recently_used ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.19s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test compaction_traits_are_object_safe ... ok
test db_signatures_are_frozen ... ok
test batch_and_entry_shapes_are_frozen ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::reserved_keys_are_rejected ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.36s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s


```

</details>

<details><summary>Run 2</summary>

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 2.36s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/042b0905024c7427\out\smoke-042b0905024c7427.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test conflicting_sessions_first_committer_wins ... ok
test script_runs_end_to_end ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test error_kinds ... ok
test kv_drop_and_consistency ... ok
test documents ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test relational_crud_filter_limit_projection ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test every_op_type_parses ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test scripts_comments_and_multiple_statements ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.80s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.29s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test truncated_is_error_or_prefix_safe ... ok
test order_is_preserved ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.25s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.56s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.20s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test models_do_not_bleed_into_each_other ... ok
test documents_roundtrip_order_and_validation ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.23s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.65s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.70s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test execute_needs_the_right_token ... ok
test no_token_configured_means_open ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 8 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.51s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.29s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::key_hash_is_stable ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test memtable::tests::matches_btreemap_model ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 27.92s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test db_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::conflict_history_is_pruned ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.06s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s


```

</details>

<details><summary>Run 3</summary>

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.10s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/042b0905024c7427\out\smoke-042b0905024c7427.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test error_kinds ... ok
test conflicting_sessions_first_committer_wins ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test secondary_index_is_used_and_maintained ... ok
test documents ... ok
test relational_crud_filter_limit_projection ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.27s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test is_complete_tells_repl_when_to_send ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test expression_precedence_parens_and_not ... ok
test scripts_comments_and_multiple_statements ... ok
test every_op_type_parses ... ok
test semantic_checks_at_parse_time ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.50s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.01s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test invalid_schemas_are_rejected ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test json_and_vector_are_not_keyable ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test desc_reverses_order ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.39s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 11.35s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 18.12s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test relational_crud_and_scan_order ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.64s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.43s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 26.63s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 8 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.19s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test batch::tests::new_batch_is_empty ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::complete_batch_survives_reopen ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test mvcc::tests::matches_versioned_model ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.18s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test error_variants_are_matchable ... ok
test batch_and_entry_shapes_are_frozen ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::conflict_history_is_pruned ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.96s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s


```

</details>


## Day 43 (streaming/cursors) update

**Workspace `cargo test --workspace` 3 run: 320 pass, 0 fail, 8 ignored (teeno run).** clippy `-D warnings` aur `cargo doc` clean. 1M-row ignored test alag se release mein chalaya (pass). Mutations: `docs/daily-log/day-43-streaming-cursors.md`.

<details><summary>Run 1</summary>

```text
   Compiling wisedb-model v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-model)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-bench)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 2m 50s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/78ad3b78e02e4fa0\out\smoke-78ad3b78e02e4fa0.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test conflicting_sessions_first_committer_wins ... ok
test relational_crud_filter_limit_projection ... ok
test error_kinds ... ok
test documents ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test secondary_index_is_used_and_maintained ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_errors_surface_before_any_row ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.46s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test ambiguous_patterns_are_reported ... ok
test is_complete_tells_repl_when_to_send ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test expression_precedence_parens_and_not ... ok
test scripts_comments_and_multiple_statements ... ok
test every_op_type_parses ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.23s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test json_and_vector_are_not_keyable ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.41s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 11.58s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.76s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.40s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.70s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.46s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.21s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 9 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.20s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.27s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.05s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test batch::tests::ops_keep_insertion_order ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::key_roundtrip ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.29s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test db_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::reserved_keys_are_rejected ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.07s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s


```

</details>

<details><summary>Run 2</summary>

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 7.12s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/78ad3b78e02e4fa0\out\smoke-78ad3b78e02e4fa0.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test secondary_index_is_used_and_maintained ... ok
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test conflicting_sessions_first_committer_wins ... ok
test errors_are_reported ... ok
test documents ... ok
test kv_drop_and_consistency ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.25s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test stream_errors_surface_before_any_row ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 5.58s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test is_complete_tells_repl_when_to_send ... ok
test expression_precedence_parens_and_not ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test semantic_checks_at_parse_time ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.92s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.80s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test invalid_schemas_are_rejected ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test key_roundtrip ... ok
test truncated_is_error_or_prefix_safe ... ok
test desc_reverses_order ... ok
test order_is_preserved ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.38s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 11.79s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.74s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.13s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.68s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test failed_command_changes_nothing_anywhere ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 26.48s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 9 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.16s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.24s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.04s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test memtable::tests::matches_btreemap_model ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test mvcc::tests::matches_versioned_model ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 26.03s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::reserved_keys_are_rejected ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.88s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s


```

</details>

<details><summary>Run 3</summary>

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.36s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/78ad3b78e02e4fa0\out\smoke-78ad3b78e02e4fa0.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test error_kinds ... ok
test script_runs_end_to_end ... ok
test conflicting_sessions_first_committer_wins ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test documents ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test errors_are_reported ... ok
test relational_crud_filter_limit_projection ... ok
test secondary_index_is_used_and_maintained ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_errors_surface_before_any_row ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 5.75s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test expression_precedence_parens_and_not ... ok
test every_op_type_parses ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test semantic_checks_at_parse_time ... ok
test scripts_comments_and_multiple_statements ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.87s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.23s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test json_and_vector_are_not_keyable ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 13.12s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 21.54s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.19s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.74s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.53s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 29.38s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 9 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test peer_port_demands_a_client_certificate ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.20s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.31s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.89s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::clone_is_equal ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test batch::tests::ops_keep_insertion_order ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test config::tests::empty_toml_gives_defaults ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.87s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test db_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test engine_trait_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 19 tests
test tests::reserved_keys_are_rejected ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.00s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s


```

</details>

## Day 36: async HNSW indexing (cargo test --workspace, 3 runs)

### run 1
```
   Compiling wisedb-txn v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-txn)
   Compiling wisedb-model v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-model)
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-bench)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1m 16s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/9d10a6005b0ec72d\out\smoke-9d10a6005b0ec72d.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test error_kinds ... ok
test documents ... ok
test secondary_index_is_used_and_maintained ... ok
test relational_crud_filter_limit_projection ... ok
test conflicting_sessions_first_committer_wins ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test wide_column_partition_reads ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test stream_errors_surface_before_any_row ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_equals_execute_for_every_data_model ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.53s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test ambiguous_patterns_are_reported ... ok
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test expression_precedence_parens_and_not ... ok
test every_op_type_parses ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test scripts_comments_and_multiple_statements ... ok
test oversized_script_is_rejected_up_front ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test semantic_checks_at_parse_time ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.93s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.19s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.01s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test invalid_schemas_are_rejected ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.48s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 12.37s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.32s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.15s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.72s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 30.41s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 9 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test peer_port_demands_a_client_certificate ... ok
test cluster_over_tls_with_token_replicates ... ok
test transaction_is_one_atomic_replicated_command ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.28s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test errors_are_reported_with_partial_results ... ok
test consistency_field_is_accepted_and_hidden ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.22s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.81s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 23.36s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test engine_trait_signatures_are_frozen ... ok
test batch_and_entry_shapes_are_frozen ... ok
test db_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::read_only_and_rollback_write_nothing ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::conflict_history_is_pruned ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.46s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### run 2
```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 20.75s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/9d10a6005b0ec72d\out\smoke-9d10a6005b0ec72d.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test error_kinds ... ok
test script_runs_end_to_end ... ok
test documents ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test conflicting_sessions_first_committer_wins ... ok
test relational_crud_filter_limit_projection ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test stream_errors_surface_before_any_row ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.27s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test ambiguous_patterns_are_reported ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test expression_precedence_parens_and_not ... ok
test every_op_type_parses ... ok
test is_complete_tells_repl_when_to_send ... ok
test semantic_checks_at_parse_time ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test scripts_comments_and_multiple_statements ... ok
test oversized_script_is_rejected_up_front ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.95s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.12s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.12s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test invalid_schemas_are_rejected ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test key_roundtrip ... ok
test truncated_is_error_or_prefix_safe ... ok
test desc_reverses_order ... ok
test order_is_preserved ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.54s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 11.94s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.16s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.26s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.73s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test failed_command_changes_nothing_anywhere ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.38s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 9 tests
test cluster_over_tls_with_token_replicates ... ok
test transaction_is_one_atomic_replicated_command ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test peer_port_demands_a_client_certificate ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.30s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.31s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.21s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::key_hash_is_stable ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test mvcc::tests::matches_versioned_model ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 23.56s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::conflict_history_is_pruned ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.84s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### run 3
```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.37s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/9d10a6005b0ec72d\out\smoke-9d10a6005b0ec72d.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f36eab60e3517f53\out\wisedb_cli-f36eab60e3517f53.exe)

running 1 test
test tests::hints_follow_error_code ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test conflicting_sessions_first_committer_wins ... ok
test errors_are_reported ... ok
test secondary_index_is_used_and_maintained ... ok
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test documents ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test kv_drop_and_consistency ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test stream_errors_surface_before_any_row ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.17s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test a_very_different_language_works_without_code_changes ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test expression_precedence_parens_and_not ... ok
test every_op_type_parses ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test semantic_checks_at_parse_time ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test scripts_comments_and_multiple_statements ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.84s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.15s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.94s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test json_and_vector_are_not_keyable ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.42s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 12.11s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test ef_doubles_until_k_results_are_found ... ok
test auto_picks_strategy_by_matching_count ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.26s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.21s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.70s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.36s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 9 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test transaction_is_one_atomic_replicated_command ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.14s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.37s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.44s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::evicts_least_recently_used ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 21.55s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test db_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.92s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

## Day 37: prepared statements (cargo test --workspace, 3 runs)

### run 1
```
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-bench)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1m 34s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/e50ace22c5693566\out\bench_prepared-e50ace22c5693566.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/749d0ba946d61b27\out\smoke-749d0ba946d61b27.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/3816f3362e3fefb7\out\wisedb_cli-3816f3362e3fefb7.exe)

running 2 tests
test tests::hints_follow_error_code ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test conflicting_sessions_first_committer_wins ... ok
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test documents ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.27s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test non_fetch_statement_comes_as_one_other_chunk ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test stream_errors_surface_before_any_row ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.85s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test expression_precedence_parens_and_not ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test oversized_script_is_rejected_up_front ... ok
test semantic_checks_at_parse_time ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.30s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/369f05c20f0a7c59\out\prepared-369f05c20f0a7c59.exe)

running 6 tests
test vectors_bind_without_text ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_hostile_value_stays_a_value ... ok
test prepared_cache_evicts_the_least_recently_used ... ok
test bound_statements_equal_the_literal_ones ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.96s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.30s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.51s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 12.25s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test ef_doubles_until_k_results_are_found ... ok
test auto_picks_strategy_by_matching_count ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.23s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test documents_roundtrip_order_and_validation ... ok
test relational_crud_and_scan_order ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.18s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.70s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 23.40s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 10 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test prepared_statements_replicate_through_raft ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.67s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test script_over_the_wire ... ok
test quick_transaction_within_limits_still_commits ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.29s

     Running tests\prepared.rs (target\debug\build\wisedb-server/edf2e8dae10a3aee\out\prepared-edf2e8dae10a3aee.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test a_prepared_statement_follows_schema_changes ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.17s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.38s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::evicts_least_recently_used ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test bloom::tests::no_false_negatives ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::key_roundtrip ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 22.48s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test compaction_traits_are_object_safe ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test batch_and_entry_shapes_are_frozen ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::conflict_history_is_pruned ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.58s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test txn_signatures_are_frozen ... ok
test stats_and_error_shapes_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### run 2
```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.84s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/e50ace22c5693566\out\bench_prepared-e50ace22c5693566.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/749d0ba946d61b27\out\smoke-749d0ba946d61b27.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/3816f3362e3fefb7\out\wisedb_cli-3816f3362e3fefb7.exe)

running 2 tests
test tests::hints_follow_error_code ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test conflicting_sessions_first_committer_wins ... ok
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test documents ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test script_runs_end_to_end ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test stream_errors_surface_before_any_row ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.20s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test is_complete_tells_repl_when_to_send ... ok
test admin_ops_parse ... ok
test every_op_type_parses ... ok
test expression_precedence_parens_and_not ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test semantic_checks_at_parse_time ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test scripts_comments_and_multiple_statements ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.84s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/369f05c20f0a7c59\out\prepared-369f05c20f0a7c59.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test a_hostile_value_stays_a_value ... ok
test bound_statements_equal_the_literal_ones ... ok
test vectors_bind_without_text ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.02s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.83s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 12.39s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.36s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.14s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.70s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.92s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 10 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.21s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.30s

     Running tests\prepared.rs (target\debug\build\wisedb-server/edf2e8dae10a3aee\out\prepared-edf2e8dae10a3aee.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test misuse_is_reported_with_the_right_code ... ok
test a_prepared_statement_follows_schema_changes ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.86s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 21.28s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::conflict_history_is_pruned ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.06s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### run 3
```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.40s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/e50ace22c5693566\out\bench_prepared-e50ace22c5693566.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/749d0ba946d61b27\out\smoke-749d0ba946d61b27.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/3816f3362e3fefb7\out\wisedb_cli-3816f3362e3fefb7.exe)

running 2 tests
test tests::hints_follow_error_code ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test documents ... ok
test error_kinds ... ok
test conflicting_sessions_first_committer_wins ... ok
test relational_crud_filter_limit_projection ... ok
test errors_are_reported ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test kv_drop_and_consistency ... ok
test secondary_index_is_used_and_maintained ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test stream_errors_surface_before_any_row ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.38s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test is_complete_tells_repl_when_to_send ... ok
test ambiguous_patterns_are_reported ... ok
test expression_precedence_parens_and_not ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test semantic_checks_at_parse_time ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.83s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/369f05c20f0a7c59\out\prepared-369f05c20f0a7c59.exe)

running 6 tests
test a_hostile_value_stays_a_value ... ok
test prepared_cache_evicts_the_least_recently_used ... ok
test bound_statements_equal_the_literal_ones ... ok
test vectors_bind_without_text ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.31s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.96s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test order_is_preserved ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.44s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 12.02s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.12s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test documents_roundtrip_order_and_validation ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.27s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.72s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.85s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 10 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test cluster_over_tls_with_token_replicates ... ok
test prepared_statements_replicate_through_raft ... ok
test peer_port_demands_a_client_certificate ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.22s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.28s

     Running tests\prepared.rs (target\debug\build\wisedb-server/edf2e8dae10a3aee\out\prepared-edf2e8dae10a3aee.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test misuse_is_reported_with_the_right_code ... ok
test a_prepared_statement_follows_schema_changes ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test errors_come_as_the_last_chunk_with_a_code ... ok
test multi_statement_script_streams_each_statement_in_order ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 20.80s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::new_batch_is_empty ... ok
test batch::tests::ops_keep_insertion_order ... ok
test batch::tests::clone_is_equal ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::empty_table ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.65s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::read_only_and_rollback_write_nothing ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::conflict_history_is_pruned ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.42s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

## Day 38: admission control v2 (cargo test --workspace, 3 runs)

### run 1
```
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 49.61s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/e50ace22c5693566\out\bench_prepared-e50ace22c5693566.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/749d0ba946d61b27\out\smoke-749d0ba946d61b27.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/3816f3362e3fefb7\out\wisedb_cli-3816f3362e3fefb7.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test conflicting_sessions_first_committer_wins ... ok
test script_runs_end_to_end ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test relational_crud_filter_limit_projection ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test documents ... ok
test error_kinds ... ok
test errors_are_reported ... ok
test secondary_index_is_used_and_maintained ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.25s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test stream_errors_surface_before_any_row ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 5.64s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test expression_precedence_parens_and_not ... ok
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test admin_ops_parse ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test semantic_checks_at_parse_time ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.96s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/369f05c20f0a7c59\out\prepared-369f05c20f0a7c59.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test vectors_bind_without_text ... ok
test a_hostile_value_stays_a_value ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test bound_statements_equal_the_literal_ones ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.17s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.03s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test json_and_vector_are_not_keyable ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test order_is_preserved ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.50s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 12.08s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.20s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.33s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.73s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test failed_command_changes_nothing_anywhere ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 30.52s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/8750f0065f003657\out\admission-8750f0065f003657.exe)

running 6 tests
test a_cancelled_waiter_gives_its_place_back ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test reads_and_writes_have_separate_lanes ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 10 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test peer_port_demands_a_client_certificate ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.38s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.26s

     Running tests\prepared.rs (target\debug\build\wisedb-server/edf2e8dae10a3aee\out\prepared-edf2e8dae10a3aee.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test a_prepared_statement_follows_schema_changes ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.51s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test batch::tests::new_batch_is_empty ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test bloom::tests::no_false_negatives ... ok
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 31.64s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::conflict_history_is_pruned ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.77s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### run 2
```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 3.09s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/e50ace22c5693566\out\bench_prepared-e50ace22c5693566.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/749d0ba946d61b27\out\smoke-749d0ba946d61b27.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/3816f3362e3fefb7\out\wisedb_cli-3816f3362e3fefb7.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test script_runs_end_to_end ... ok
test error_kinds ... ok
test conflicting_sessions_first_committer_wins ... ok
test documents ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test relational_crud_filter_limit_projection ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test secondary_index_is_used_and_maintained ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test stream_errors_surface_before_any_row ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.17s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test admin_ops_parse ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test ambiguous_patterns_are_reported ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test every_op_type_parses ... ok
test a_very_different_language_works_without_code_changes ... ok
test scripts_comments_and_multiple_statements ... ok
test semantic_checks_at_parse_time ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.03s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/369f05c20f0a7c59\out\prepared-369f05c20f0a7c59.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test vectors_bind_without_text ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test bound_statements_equal_the_literal_ones ... ok
test a_hostile_value_stays_a_value ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.29s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.01s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.44s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 11.85s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.33s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.05s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.70s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 29.80s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/8750f0065f003657\out\admission-8750f0065f003657.exe)

running 6 tests
test reads_and_writes_have_separate_lanes ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 10 tests
test prepared_statements_replicate_through_raft ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.32s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.32s

     Running tests\prepared.rs (target\debug\build\wisedb-server/edf2e8dae10a3aee\out\prepared-edf2e8dae10a3aee.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok
test a_prepared_statement_follows_schema_changes ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 20.05s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::clone_is_equal ... ok
test batch::tests::new_batch_is_empty ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.29s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::conflict_history_is_pruned ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.31s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### run 3
```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.26s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/a525689950938bd8\out\wisedb_bench-a525689950938bd8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/1c2a0ae51811292f\out\bench-1c2a0ae51811292f.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/9f5797a2bee47139\out\bench_ann-9f5797a2bee47139.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/4695272a9ffac635\out\bench_commit-4695272a9ffac635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/e50ace22c5693566\out\bench_prepared-e50ace22c5693566.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/cfed7ee46c624ef8\out\bench_scan-cfed7ee46c624ef8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/36bea5f00f5a25dc\out\demo-36bea5f00f5a25dc.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/749d0ba946d61b27\out\smoke-749d0ba946d61b27.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/3816f3362e3fefb7\out\wisedb_cli-3816f3362e3fefb7.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/a682f5e1281bbae8\out\wisedb_exec-a682f5e1281bbae8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/9340427e5ebdd2eb\out\exec-9340427e5ebdd2eb.exe)

running 13 tests
test conflicting_sessions_first_committer_wins ... ok
test error_kinds ... ok
test script_runs_end_to_end ... ok
test relational_crud_filter_limit_projection ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test documents ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running tests\stream.rs (target\debug\build\wisedb-exec/6d52f888a0e8222b\out\stream-6d52f888a0e8222b.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_errors_surface_before_any_row ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/87ff195d312eb08e\out\wisedb_lang-87ff195d312eb08e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/24ed1362ceea26bc\out\lang-24ed1362ceea26bc.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test every_op_type_parses ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test scripts_comments_and_multiple_statements ... ok
test oversized_script_is_rejected_up_front ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.09s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/369f05c20f0a7c59\out\prepared-369f05c20f0a7c59.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test a_hostile_value_stays_a_value ... ok
test vectors_bind_without_text ... ok
test bound_statements_equal_the_literal_ones ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/b3df2409591d4a69\out\wisedb_model-b3df2409591d4a69.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/ec0f62bb1d362f1a\out\ann-ec0f62bb1d362f1a.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.25s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/847f6460dda16785\out\ann_async-847f6460dda16785.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.11s

     Running tests\catalog.rs (target\debug\build\wisedb-model/36e303341dd72bd0\out\catalog-36e303341dd72bd0.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test invalid_schemas_are_rejected ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/84dcc73b45596f09\out\encoding_props-84dcc73b45596f09.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/7334894d55dd61df\out\hnsw-7334894d55dd61df.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 12.15s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/8cdd36fb173f9fc7\out\hybrid-8cdd36fb173f9fc7.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 20.25s

     Running tests\store.rs (target\debug\build\wisedb-model/cc274d12ce06425c\out\store-cc274d12ce06425c.exe)

running 7 tests
test relational_crud_and_scan_order ... ok
test models_do_not_bleed_into_each_other ... ok
test documents_roundtrip_order_and_validation ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.23s

     Running tests\vector.rs (target\debug\build\wisedb-model/68499f8fca07ba11\out\vector-68499f8fca07ba11.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.71s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/c83ab0654b69ee4b\out\wisedb_raft-c83ab0654b69ee4b.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/e63d49aed114b7d1\out\batch_apply-e63d49aed114b7d1.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/e078bdba571fc9d5\out\cluster-e078bdba571fc9d5.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 26.73s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/f833ab0ab50f959b\out\failstop-f833ab0ab50f959b.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/91fafdc978585fb6\out\wisedb_server-91fafdc978585fb6.exe)

running 2 tests
test auth::tests::ct_eq_basics ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/077e4108eb7b1773\out\wisedb_server-077e4108eb7b1773.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/8750f0065f003657\out\admission-8750f0065f003657.exe)

running 6 tests
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test reads_and_writes_have_separate_lanes ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\auth.rs (target\debug\build\wisedb-server/49d0dfc90bcbc722\out\auth-49d0dfc90bcbc722.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\cluster.rs (target\debug\build\wisedb-server/712fe4814070b920\out\cluster-712fe4814070b920.exe)

running 10 tests
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_over_tls_with_token_replicates ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.19s

     Running tests\grpc.rs (target\debug\build\wisedb-server/a5e1f03d93f3299e\out\grpc-a5e1f03d93f3299e.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s

     Running tests\hardening.rs (target\debug\build\wisedb-server/7cca0c3ae529e124\out\hardening-7cca0c3ae529e124.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.20s

     Running tests\prepared.rs (target\debug\build\wisedb-server/edf2e8dae10a3aee\out\prepared-edf2e8dae10a3aee.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test misuse_is_reported_with_the_right_code ... ok
test a_prepared_statement_follows_schema_changes ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s

     Running tests\streaming.rs (target\debug\build\wisedb-server/5e457a43992e4cf8\out\streaming-5e457a43992e4cf8.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.53s

     Running tests\tls.rs (target\debug\build\wisedb-server/764bf281b72c5693\out\tls-764bf281b72c5693.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/3d24126ce8cacc87\out\wisedb_storage-3d24126ce8cacc87.exe)

running 127 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::evicts_least_recently_used ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_does_not_leak_bytes ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::db_opens_from_toml_options ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::compaction_is_not_starved_by_continuous_writes ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok

test result: ok. 125 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.33s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/9c0aaa79f21c9887\out\api_surface-9c0aaa79f21c9887.exe)

running 7 tests
test compaction_traits_are_object_safe ... ok
test batch_and_entry_shapes_are_frozen ... ok
test db_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/8baee3486b8af36d\out\logging-8baee3486b8af36d.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/1ee11ed0f27f4f07\out\wisedb_txn-1ee11ed0f27f4f07.exe)

running 20 tests
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::conflict_history_is_pruned ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.85s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/4387a51fe787e612\out\api_surface-4387a51fe787e612.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/e92d6cde44645dde\out\group_commit-e92d6cde44645dde.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

## Days 39, 44, 45, 46 merged (cargo test --workspace --no-fail-fast, 3 runs)

Har run: passed=411 failed=0 ignored=8. Ek flaky test (streaming `stream_deadline_ends_it_with_a_timeout_error_chunk`, 16 KiB window par 60 mein 14 fail) is commit se pehle 64 KiB window se theek kiya.

### Run 1

```
   Compiling wisedb-storage v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-storage)
   Compiling wisedb-txn v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-txn)
   Compiling wisedb-model v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-model)
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-bench)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized] target(s) in 5m 11s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/b30887d7cb3e71d2\out\wisedb_bench-b30887d7cb3e71d2.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/0f14ce8bdb695744\out\bench-0f14ce8bdb695744.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/aa27f0d201b1fd7c\out\bench_ann-aa27f0d201b1fd7c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/9ecc90054f234bf8\out\bench_cache-9ecc90054f234bf8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/818ccb94f0a297c3\out\bench_commit-818ccb94f0a297c3.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/a1f4919970ccc910\out\bench_compaction-a1f4919970ccc910.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/51e98054682c278c\out\bench_memory-51e98054682c278c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/7e0269311ce349b9\out\bench_prepared-7e0269311ce349b9.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/615e27601980937d\out\bench_scan-615e27601980937d.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d8493d38ca0c39a6\out\demo-d8493d38ca0c39a6.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/55da563d2ac25dc0\out\smoke-55da563d2ac25dc0.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/2824e6ad1e93eb10\out\wisedb_cli-2824e6ad1e93eb10.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/7d281fb25631d121\out\wisedb_exec-7d281fb25631d121.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/6fb3dcfad05ad957\out\exec-6fb3dcfad05ad957.exe)

running 13 tests
test script_runs_end_to_end ... ok
test error_kinds ... ok
test conflicting_sessions_first_committer_wins ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test documents ... ok
test kv_drop_and_consistency ... ok
test errors_are_reported ... ok
test relational_crud_filter_limit_projection ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test secondary_index_is_used_and_maintained ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.45s

     Running tests\memory.rs (target\debug\build\wisedb-exec/a2fadc5578106040\out\memory-a2fadc5578106040.exe)

running 9 tests
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test work_mem_limits_a_cursor_page ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.72s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/528951680702d15a\out\pipeline-528951680702d15a.exe)

running 5 tests
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test failed_commit_is_reported_at_its_statement ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s

     Running tests\stream.rs (target\debug\build\wisedb-exec/500bd4e694fdac81\out\stream-500bd4e694fdac81.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test non_fetch_statement_comes_as_one_other_chunk ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_errors_surface_before_any_row ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.96s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/a19335e9adb626d1\out\wisedb_lang-a19335e9adb626d1.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/40111f8c03459351\out\lang-40111f8c03459351.exe)

running 19 tests
test a_very_different_language_works_without_code_changes ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test every_op_type_parses ... ok
test admin_ops_parse ... ok
test expression_precedence_parens_and_not ... ok
test ambiguous_patterns_are_reported ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test scripts_comments_and_multiple_statements ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test oversized_script_is_rejected_up_front ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.10s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/f8cc09e36803503d\out\prepared-f8cc09e36803503d.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test a_hostile_value_stays_a_value ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test vectors_bind_without_text ... ok
test bound_statements_equal_the_literal_ones ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/889f3d22e893477e\out\wisedb_model-889f3d22e893477e.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/0a7f8290ad9454f6\out\ann-0a7f8290ad9454f6.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 7.56s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ff417999180f1da8\out\ann_async-ff417999180f1da8.exe)

running 11 tests
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.77s

     Running tests\catalog.rs (target\debug\build\wisedb-model/670156e341cccd4c\out\catalog-670156e341cccd4c.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test invalid_schemas_are_rejected ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.59s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/cc8c04824ce023a3\out\encoding_props-cc8c04824ce023a3.exe)

running 12 tests
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test bogus_vector_length_does_not_allocate ... ok
test prefix_end_bounds_all_extensions ... ok
test json_and_vector_are_not_keyable ... ok
test hostile_input_never_panics ... ok
test desc_roundtrip ... ok
test value_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.64s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/9cdf377fa9b66e01\out\hnsw-9cdf377fa9b66e01.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test delete_everything_then_reuse ... ok
test empty_single_and_k_edges ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 21.39s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/860a4ef5b5aa596e\out\hybrid-860a4ef5b5aa596e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test no_filter_and_pk_filter ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 40.30s

     Running tests\store.rs (target\debug\build\wisedb-model/6703aa33adbcd318\out\store-6703aa33adbcd318.exe)

running 7 tests
test wide_column_partitions_clustering_desc_and_delete ... ok
test documents_roundtrip_order_and_validation ... ok
test relational_crud_and_scan_order ... ok
test models_do_not_bleed_into_each_other ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.46s

     Running tests\vector.rs (target\debug\build\wisedb-model/5f4074b9e612eded\out\vector-5f4074b9e612eded.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 3.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/152db63223868cd1\out\wisedb_raft-152db63223868cd1.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/a05d8815e25ef865\out\batch_apply-a05d8815e25ef865.exe)

running 2 tests
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.94s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/0cc865429a9297a9\out\cluster-0cc865429a9297a9.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test failed_command_changes_nothing_anywhere ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 37.87s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3dcd50278b6f7e07\out\failstop-3dcd50278b6f7e07.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/008543e41e2b9e54\out\wisedb_server-008543e41e2b9e54.exe)

running 7 tests
test auth::tests::ct_eq_basics ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test memory::tests::total_ram_is_readable ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running unittests src\main.rs (target\debug\build\wisedb-server/e8a7134b0eb84fda\out\wisedb_server-e8a7134b0eb84fda.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/ca11429d484ae3cd\out\admission-ca11429d484ae3cd.exe)

running 6 tests
test a_cancelled_waiter_gives_its_place_back ... ok
test reads_and_writes_have_separate_lanes ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test a_queued_request_times_out_with_busy ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\auth.rs (target\debug\build\wisedb-server/65488ec2b904bc33\out\auth-65488ec2b904bc33.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\cluster.rs (target\debug\build\wisedb-server/04ead84084cc0e25\out\cluster-04ead84084cc0e25.exe)

running 11 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_over_tls_with_token_replicates ... ok
test transaction_is_one_atomic_replicated_command ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test peer_port_demands_a_client_certificate ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.80s

     Running tests\grpc.rs (target\debug\build\wisedb-server/c097da180aaa2c94\out\grpc-c097da180aaa2c94.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test errors_are_reported_with_partial_results ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok
test many_concurrent_clients ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s

     Running tests\hardening.rs (target\debug\build\wisedb-server/b2728c7c10310903\out\hardening-b2728c7c10310903.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.00s

     Running tests\memory.rs (target\debug\build\wisedb-server/ea28122db58dd45d\out\memory-ea28122db58dd45d.exe)

running 2 tests
test txn_and_work_mem_limits_report_resource_exhausted ... ok
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/53dbc60a7e0a4565\out\pipeline-53dbc60a7e0a4565.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

     Running tests\prepared.rs (target\debug\build\wisedb-server/9520811a441a0f85\out\prepared-9520811a441a0f85.exe)

running 5 tests
test an_injection_attempt_is_stored_as_plain_text ... ok
test streams_and_cursors_accept_prepared_statements ... ok
test a_prepared_statement_follows_schema_changes ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

     Running tests\streaming.rs (target\debug\build\wisedb-server/7cca8c19848f45bf\out\streaming-7cca8c19848f45bf.exe)

running 11 tests
test errors_come_as_the_last_chunk_with_a_code ... ok
test multi_statement_script_streams_each_statement_in_order ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 45.62s

     Running tests\tls.rs (target\debug\build\wisedb-server/2e5617d34a398943\out\tls-2e5617d34a398943.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/29f9748d11eab8c8\out\wisedb_storage-29f9748d11eab8c8.exe)

running 152 tests
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test bloom::tests::no_false_negatives ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::empty_toml_gives_defaults ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_rejects_invalid_options ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::empty_table ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test memtable::tests::matches_btreemap_model ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test sstable_reader::tests::works_without_bloom ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 57.87s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/a7cb8c5a234a5478\out\api_surface-a7cb8c5a234a5478.exe)

running 7 tests
test compaction_traits_are_object_safe ... ok
test db_signatures_are_frozen ... ok
test batch_and_entry_shapes_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s

     Running tests\logging.rs (target\debug\build\wisedb-storage/fdf753274dd72fbb\out\logging-fdf753274dd72fbb.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/f8a51f49108df7a1\out\wisedb_txn-f8a51f49108df7a1.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::conflict_history_is_pruned ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::txn_scan_matches_model ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 17.10s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/f7020a93e33c3dec\out\api_surface-f7020a93e33c3dec.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/3dcefe9f6d033c7d\out\group_commit-3dcefe9f6d033c7d.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.47s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/27a2b440d6cabfd4\out\pipeline-27a2b440d6cabfd4.exe)

running 9 tests
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test dropping_a_handle_still_completes_the_commit ... ok
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.32s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### Run 2

```
    Finished `test` profile [unoptimized] target(s) in 13.83s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/b30887d7cb3e71d2\out\wisedb_bench-b30887d7cb3e71d2.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/0f14ce8bdb695744\out\bench-0f14ce8bdb695744.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/aa27f0d201b1fd7c\out\bench_ann-aa27f0d201b1fd7c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/9ecc90054f234bf8\out\bench_cache-9ecc90054f234bf8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/818ccb94f0a297c3\out\bench_commit-818ccb94f0a297c3.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/a1f4919970ccc910\out\bench_compaction-a1f4919970ccc910.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/51e98054682c278c\out\bench_memory-51e98054682c278c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/7e0269311ce349b9\out\bench_prepared-7e0269311ce349b9.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/615e27601980937d\out\bench_scan-615e27601980937d.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d8493d38ca0c39a6\out\demo-d8493d38ca0c39a6.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/55da563d2ac25dc0\out\smoke-55da563d2ac25dc0.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/2824e6ad1e93eb10\out\wisedb_cli-2824e6ad1e93eb10.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/7d281fb25631d121\out\wisedb_exec-7d281fb25631d121.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/6fb3dcfad05ad957\out\exec-6fb3dcfad05ad957.exe)

running 13 tests
test documents ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test conflicting_sessions_first_committer_wins ... ok
test errors_are_reported ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test relational_crud_filter_limit_projection ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test kv_drop_and_consistency ... ok
test wide_column_partition_reads ... ok
test secondary_index_is_used_and_maintained ... ok
test script_runs_end_to_end ... ok
test error_kinds ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.36s

     Running tests\memory.rs (target\debug\build\wisedb-exec/a2fadc5578106040\out\memory-a2fadc5578106040.exe)

running 9 tests
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test work_mem_limits_a_cursor_page ... ok
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_hybrid_candidates ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.42s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/528951680702d15a\out\pipeline-528951680702d15a.exe)

running 5 tests
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test failed_commit_is_reported_at_its_statement ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running tests\stream.rs (target\debug\build\wisedb-exec/500bd4e694fdac81\out\stream-500bd4e694fdac81.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test stream_equals_execute_for_every_data_model ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_errors_surface_before_any_row ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 11.88s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/a19335e9adb626d1\out\wisedb_lang-a19335e9adb626d1.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/40111f8c03459351\out\lang-40111f8c03459351.exe)

running 19 tests
test ambiguous_patterns_are_reported ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test every_op_type_parses ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test oversized_script_is_rejected_up_front ... ok
test scripts_comments_and_multiple_statements ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 11.14s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/f8cc09e36803503d\out\prepared-f8cc09e36803503d.exe)

running 6 tests
test a_hostile_value_stays_a_value ... ok
test prepared_cache_evicts_the_least_recently_used ... ok
test vectors_bind_without_text ... ok
test bound_statements_equal_the_literal_ones ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/889f3d22e893477e\out\wisedb_model-889f3d22e893477e.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/0a7f8290ad9454f6\out\ann-0a7f8290ad9454f6.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 8.58s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ff417999180f1da8\out\ann_async-ff417999180f1da8.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.30s

     Running tests\catalog.rs (target\debug\build\wisedb-model/670156e341cccd4c\out\catalog-670156e341cccd4c.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test duplicate_name_and_ids_increase ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.25s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/cc8c04824ce023a3\out\encoding_props-cc8c04824ce023a3.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test hostile_input_never_panics ... ok
test prefix_end_bounds_all_extensions ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test key_roundtrip ... ok
test truncated_is_error_or_prefix_safe ... ok
test order_is_preserved ... ok
test desc_reverses_order ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.18s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/9cdf377fa9b66e01\out\hnsw-9cdf377fa9b66e01.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 19.05s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/860a4ef5b5aa596e\out\hybrid-860a4ef5b5aa596e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 44.23s

     Running tests\store.rs (target\debug\build\wisedb-model/6703aa33adbcd318\out\store-6703aa33adbcd318.exe)

running 7 tests
test secondary_index_backfill_maintenance_and_atomicity ... ok
test models_do_not_bleed_into_each_other ... ok
test documents_roundtrip_order_and_validation ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test relational_crud_and_scan_order ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.17s

     Running tests\vector.rs (target\debug\build\wisedb-model/5f4074b9e612eded\out\vector-5f4074b9e612eded.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test search_order_ties_k_edges_and_nulls ... ok
test bad_vectors_are_rejected_on_write ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 4.87s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/152db63223868cd1\out\wisedb_raft-152db63223868cd1.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/a05d8815e25ef865\out\batch_apply-a05d8815e25ef865.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.11s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/0cc865429a9297a9\out\cluster-0cc865429a9297a9.exe)

running 10 tests
test strong_read_barrier_leader_ok_follower_redirected ... ok
test follower_refuses_writes_and_names_the_leader ... ok
test failed_command_changes_nothing_anywhere ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test three_nodes_replicate_the_same_data ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 41.78s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3dcd50278b6f7e07\out\failstop-3dcd50278b6f7e07.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.37s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/008543e41e2b9e54\out\wisedb_server-008543e41e2b9e54.exe)

running 7 tests
test auth::tests::ct_eq_basics ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test auth::tests::short_token_is_refused ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test memory::tests::total_ram_is_readable ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\main.rs (target\debug\build\wisedb-server/e8a7134b0eb84fda\out\wisedb_server-e8a7134b0eb84fda.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/ca11429d484ae3cd\out\admission-ca11429d484ae3cd.exe)

running 6 tests
test a_cancelled_waiter_gives_its_place_back ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test reads_and_writes_have_separate_lanes ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.39s

     Running tests\auth.rs (target\debug\build\wisedb-server/65488ec2b904bc33\out\auth-65488ec2b904bc33.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\cluster.rs (target\debug\build\wisedb-server/04ead84084cc0e25\out\cluster-04ead84084cc0e25.exe)

running 11 tests
test cluster_over_tls_with_token_replicates ... ok
test prepared_statements_replicate_through_raft ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok
test an_oversized_transaction_is_refused_before_raft ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.65s

     Running tests\grpc.rs (target\debug\build\wisedb-server/c097da180aaa2c94\out\grpc-c097da180aaa2c94.exe)

running 8 tests
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test script_over_the_wire ... ok
test consistency_field_is_accepted_and_hidden ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok
test many_concurrent_clients ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.69s

     Running tests\hardening.rs (target\debug\build\wisedb-server/b2728c7c10310903\out\hardening-b2728c7c10310903.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.61s

     Running tests\memory.rs (target\debug\build\wisedb-server/ea28122db58dd45d\out\memory-ea28122db58dd45d.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.76s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/53dbc60a7e0a4565\out\pipeline-53dbc60a7e0a4565.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s

     Running tests\prepared.rs (target\debug\build\wisedb-server/9520811a441a0f85\out\prepared-9520811a441a0f85.exe)

running 5 tests
test an_injection_attempt_is_stored_as_plain_text ... ok
test a_prepared_statement_follows_schema_changes ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok
test streams_and_cursors_accept_prepared_statements ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\streaming.rs (target\debug\build\wisedb-server/7cca8c19848f45bf\out\streaming-7cca8c19848f45bf.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 46.64s

     Running tests\tls.rs (target\debug\build\wisedb-server/2e5617d34a398943\out\tls-2e5617d34a398943.exe)

running 3 tests
test client_trusting_a_different_ca_is_refused ... ok
test plaintext_client_cannot_use_a_tls_server ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/29f9748d11eab8c8\out\wisedb_storage-29f9748d11eab8c8.exe)

running 152 tests
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test bloom::tests::no_false_negatives ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test memtable::tests::missing_key_is_none ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test merge::tests::single_source_passes_through ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::works_without_bloom ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 39.99s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/a7cb8c5a234a5478\out\api_surface-a7cb8c5a234a5478.exe)

running 7 tests
test error_variants_are_matchable ... ok
test compaction_traits_are_object_safe ... ok
test batch_and_entry_shapes_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\logging.rs (target\debug\build\wisedb-storage/fdf753274dd72fbb\out\logging-fdf753274dd72fbb.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/f8a51f49108df7a1\out\wisedb_txn-f8a51f49108df7a1.exe)

running 22 tests
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test tests::conflict_history_is_pruned ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::txn_scan_matches_model ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 14.13s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/f7020a93e33c3dec\out\api_surface-f7020a93e33c3dec.exe)

running 2 tests
test txn_signatures_are_frozen ... ok
test stats_and_error_shapes_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/3dcefe9f6d033c7d\out\group_commit-3dcefe9f6d033c7d.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.38s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/27a2b440d6cabfd4\out\pipeline-27a2b440d6cabfd4.exe)

running 9 tests
test dropping_a_handle_still_completes_the_commit ... ok
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.76s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### Run 3

```
    Blocking waiting for file lock on package cache
    Finished `test` profile [unoptimized] target(s) in 11.00s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/b30887d7cb3e71d2\out\wisedb_bench-b30887d7cb3e71d2.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/0f14ce8bdb695744\out\bench-0f14ce8bdb695744.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/aa27f0d201b1fd7c\out\bench_ann-aa27f0d201b1fd7c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/9ecc90054f234bf8\out\bench_cache-9ecc90054f234bf8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/818ccb94f0a297c3\out\bench_commit-818ccb94f0a297c3.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/a1f4919970ccc910\out\bench_compaction-a1f4919970ccc910.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/51e98054682c278c\out\bench_memory-51e98054682c278c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/7e0269311ce349b9\out\bench_prepared-7e0269311ce349b9.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/615e27601980937d\out\bench_scan-615e27601980937d.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d8493d38ca0c39a6\out\demo-d8493d38ca0c39a6.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/55da563d2ac25dc0\out\smoke-55da563d2ac25dc0.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/2824e6ad1e93eb10\out\wisedb_cli-2824e6ad1e93eb10.exe)

running 3 tests
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::hints_follow_error_code ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/7d281fb25631d121\out\wisedb_exec-7d281fb25631d121.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/6fb3dcfad05ad957\out\exec-6fb3dcfad05ad957.exe)

running 13 tests
test conflicting_sessions_first_committer_wins ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test documents ... ok
test script_runs_end_to_end ... ok
test errors_are_reported ... ok
test secondary_index_is_used_and_maintained ... ok
test kv_drop_and_consistency ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s

     Running tests\memory.rs (target\debug\build\wisedb-exec/a2fadc5578106040\out\memory-a2fadc5578106040.exe)

running 9 tests
test work_mem_limits_a_cursor_page ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.32s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/528951680702d15a\out\pipeline-528951680702d15a.exe)

running 5 tests
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test failed_commit_is_reported_at_its_statement ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

     Running tests\stream.rs (target\debug\build\wisedb-exec/500bd4e694fdac81\out\stream-500bd4e694fdac81.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test stream_errors_surface_before_any_row ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 13.99s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/a19335e9adb626d1\out\wisedb_lang-a19335e9adb626d1.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/40111f8c03459351\out\lang-40111f8c03459351.exe)

running 19 tests
test expression_precedence_parens_and_not ... ok
test a_very_different_language_works_without_code_changes ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test admin_ops_parse ... ok
test ambiguous_patterns_are_reported ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test every_op_type_parses ... ok
test scripts_comments_and_multiple_statements ... ok
test oversized_script_is_rejected_up_front ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test random_token_soup_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.48s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/f8cc09e36803503d\out\prepared-f8cc09e36803503d.exe)

running 6 tests
test wrong_counts_and_misplaced_markers_are_errors ... ok
test prepared_cache_evicts_the_least_recently_used ... ok
test vectors_bind_without_text ... ok
test a_hostile_value_stays_a_value ... ok
test bound_statements_equal_the_literal_ones ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/889f3d22e893477e\out\wisedb_model-889f3d22e893477e.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\ann.rs (target\debug\build\wisedb-model/0a7f8290ad9454f6\out\ann-0a7f8290ad9454f6.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 9.74s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ff417999180f1da8\out\ann_async-ff417999180f1da8.exe)

running 11 tests
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test applied_log_entries_are_trimmed ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok
test concurrent_writers_and_searchers ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.40s

     Running tests\catalog.rs (target\debug\build\wisedb-model/670156e341cccd4c\out\catalog-670156e341cccd4c.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test invalid_schemas_are_rejected ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/cc8c04824ce023a3\out\encoding_props-cc8c04824ce023a3.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test json_and_vector_are_not_keyable ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test key_roundtrip ... ok
test desc_reverses_order ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.52s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/9cdf377fa9b66e01\out\hnsw-9cdf377fa9b66e01.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 23.86s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/860a4ef5b5aa596e\out\hybrid-860a4ef5b5aa596e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 37.83s

     Running tests\store.rs (target\debug\build\wisedb-model/6703aa33adbcd318\out\store-6703aa33adbcd318.exe)

running 7 tests
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.63s

     Running tests\vector.rs (target\debug\build\wisedb-model/5f4074b9e612eded\out\vector-5f4074b9e612eded.exe)

running 7 tests
test brute_force_speed ... ignored
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test distance_basics ... ok
test search_order_ties_k_edges_and_nulls ... ok
test bad_vectors_are_rejected_on_write ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 2.95s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/152db63223868cd1\out\wisedb_raft-152db63223868cd1.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/a05d8815e25ef865\out\batch_apply-a05d8815e25ef865.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.80s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/0cc865429a9297a9\out\cluster-0cc865429a9297a9.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test three_nodes_replicate_the_same_data ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test failed_command_changes_nothing_anywhere ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 30.85s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3dcd50278b6f7e07\out\failstop-3dcd50278b6f7e07.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/008543e41e2b9e54\out\wisedb_server-008543e41e2b9e54.exe)

running 7 tests
test memory::tests::sizes_parse_with_and_without_units ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test auth::tests::ct_eq_basics ... ok
test memory::tests::total_ram_is_readable ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running unittests src\main.rs (target\debug\build\wisedb-server/e8a7134b0eb84fda\out\wisedb_server-e8a7134b0eb84fda.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/ca11429d484ae3cd\out\admission-ca11429d484ae3cd.exe)

running 6 tests
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test reads_and_writes_have_separate_lanes ... ok
test a_queued_request_times_out_with_busy ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\auth.rs (target\debug\build\wisedb-server/65488ec2b904bc33\out\auth-65488ec2b904bc33.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s

     Running tests\cluster.rs (target\debug\build\wisedb-server/04ead84084cc0e25\out\cluster-04ead84084cc0e25.exe)

running 11 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_over_tls_with_token_replicates ... ok
test transaction_is_one_atomic_replicated_command ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test peer_port_demands_a_client_certificate ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.10s

     Running tests\grpc.rs (target\debug\build\wisedb-server/c097da180aaa2c94\out\grpc-c097da180aaa2c94.exe)

running 8 tests
test script_over_the_wire ... ok
test consistency_field_is_accepted_and_hidden ... ok
test quick_transaction_within_limits_still_commits ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok
test errors_are_reported_with_partial_results ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.02s

     Running tests\hardening.rs (target\debug\build\wisedb-server/b2728c7c10310903\out\hardening-b2728c7c10310903.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.82s

     Running tests\memory.rs (target\debug\build\wisedb-server/ea28122db58dd45d\out\memory-ea28122db58dd45d.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.71s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/53dbc60a7e0a4565\out\pipeline-53dbc60a7e0a4565.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s

     Running tests\prepared.rs (target\debug\build\wisedb-server/9520811a441a0f85\out\prepared-9520811a441a0f85.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test a_prepared_statement_follows_schema_changes ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.32s

     Running tests\streaming.rs (target\debug\build\wisedb-server/7cca8c19848f45bf\out\streaming-7cca8c19848f45bf.exe)

running 11 tests
test errors_come_as_the_last_chunk_with_a_code ... ok
test multi_statement_script_streams_each_statement_in_order ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 41.18s

     Running tests\tls.rs (target\debug\build\wisedb-server/2e5617d34a398943\out\tls-2e5617d34a398943.exe)

running 3 tests
test client_trusting_a_different_ca_is_refused ... ok
test plaintext_client_cannot_use_a_tls_server ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/29f9748d11eab8c8\out\wisedb_storage-29f9748d11eab8c8.exe)

running 152 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::tiny_filters_work ... ok
test batch::tests::clone_is_equal ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test bloom::tests::no_false_negatives ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test db_tests::basic_operations ... ok
test config::tests::loads_from_file ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::db_opens_from_toml_options ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_include_block_cache ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test manifest::tests::state_survives_reopen ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::empty_table ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 43.51s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/a7cb8c5a234a5478\out\api_surface-a7cb8c5a234a5478.exe)

running 7 tests
test db_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test batch_and_entry_shapes_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\logging.rs (target\debug\build\wisedb-storage/fdf753274dd72fbb\out\logging-fdf753274dd72fbb.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/f8a51f49108df7a1\out\wisedb_txn-f8a51f49108df7a1.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::conflict_history_is_pruned ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::txn_scan_matches_model ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.88s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/f7020a93e33c3dec\out\api_surface-f7020a93e33c3dec.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/3dcefe9f6d033c7d\out\group_commit-3dcefe9f6d033c7d.exe)

running 5 tests
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/27a2b440d6cabfd4\out\pipeline-27a2b440d6cabfd4.exe)

running 9 tests
test dropping_a_handle_still_completes_the_commit ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.74s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

## Day 52: range and composite index (cargo test --workspace --no-fail-fast, 3 runs)

Har run: passed=430 failed=0 ignored=8. clippy aur doc -D warnings saaf.

### Run 1

```
   Compiling wisedb-model v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-model)
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-bench)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-server)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\crates\wisedb-cli)
    Finished `test` profile [unoptimized] target(s) in 3m 56s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/b30887d7cb3e71d2\out\wisedb_bench-b30887d7cb3e71d2.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/0f14ce8bdb695744\out\bench-0f14ce8bdb695744.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/aa27f0d201b1fd7c\out\bench_ann-aa27f0d201b1fd7c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/9ecc90054f234bf8\out\bench_cache-9ecc90054f234bf8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/818ccb94f0a297c3\out\bench_commit-818ccb94f0a297c3.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/a1f4919970ccc910\out\bench_compaction-a1f4919970ccc910.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/51e98054682c278c\out\bench_memory-51e98054682c278c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/7e0269311ce349b9\out\bench_prepared-7e0269311ce349b9.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_range.rs (target\debug\build\wisedb-bench/fce8258d3d88b573\out\bench_range-fce8258d3d88b573.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/615e27601980937d\out\bench_scan-615e27601980937d.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d8493d38ca0c39a6\out\demo-d8493d38ca0c39a6.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/bb84fa3d85f0b23d\out\smoke-bb84fa3d85f0b23d.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/2824e6ad1e93eb10\out\wisedb_cli-2824e6ad1e93eb10.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/7d281fb25631d121\out\wisedb_exec-7d281fb25631d121.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/6fb3dcfad05ad957\out\exec-6fb3dcfad05ad957.exe)

running 13 tests
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test script_runs_end_to_end ... ok
test documents ... ok
test conflicting_sessions_first_committer_wins ... ok
test secondary_index_is_used_and_maintained ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test errors_are_reported ... ok
test kv_drop_and_consistency ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.27s

     Running tests\memory.rs (target\debug\build\wisedb-exec/a2fadc5578106040\out\memory-a2fadc5578106040.exe)

running 9 tests
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test work_mem_limits_a_cursor_page ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.76s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/528951680702d15a\out\pipeline-528951680702d15a.exe)

running 5 tests
test failed_commit_is_reported_at_its_statement ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s

     Running tests\range.rs (target\debug\build\wisedb-exec/a058280fbc76e02c\out\range-a058280fbc76e02c.exe)

running 10 tests
test upper_bound_only_range_skips_nulls ... ok
test unique_violation_is_invalid_and_leaves_no_half_row ... ok
test order_by_on_wide_and_document ... ok
test primary_key_prefix_and_range_scan ... ok
test negative_zero_is_equal_to_zero_through_an_index ... ok
test range_filters_read_only_the_range ... ok
test sort_without_index_keeps_only_limit_rows_in_memory ... ok
test order_by_with_limit_reads_only_that_many_rows_from_the_index ... ok
test cursor_pages_follow_the_order ... ok
test planned_queries_match_a_plain_oracle ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.31s

     Running tests\stream.rs (target\debug\build\wisedb-exec/500bd4e694fdac81\out\stream-500bd4e694fdac81.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_errors_surface_before_any_row ... ok
test stream_equals_execute_for_every_data_model ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 7.37s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/a19335e9adb626d1\out\wisedb_lang-a19335e9adb626d1.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/40111f8c03459351\out\lang-40111f8c03459351.exe)

running 21 tests
test a_very_different_language_works_without_code_changes ... ok
test expression_precedence_parens_and_not ... ok
test admin_ops_parse ... ok
test ambiguous_patterns_are_reported ... ok
test every_op_type_parses ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test is_complete_tells_repl_when_to_send ... ok
test language_without_the_new_words_still_loads ... ok
test scripts_comments_and_multiple_statements ... ok
test range_operators_order_by_and_composite_index_parse ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test semantic_checks_at_parse_time ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.15s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/f8cc09e36803503d\out\prepared-f8cc09e36803503d.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test bound_statements_equal_the_literal_ones ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test vectors_bind_without_text ... ok
test a_hostile_value_stays_a_value ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/889f3d22e893477e\out\wisedb_model-889f3d22e893477e.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/0a7f8290ad9454f6\out\ann-0a7f8290ad9454f6.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 4.96s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ff417999180f1da8\out\ann_async-ff417999180f1da8.exe)

running 11 tests
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.44s

     Running tests\catalog.rs (target\debug\build\wisedb-model/670156e341cccd4c\out\catalog-670156e341cccd4c.exe)

running 6 tests
test check_row_types ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test invalid_schemas_are_rejected ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/cc8c04824ce023a3\out\encoding_props-cc8c04824ce023a3.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test truncated_is_error_or_prefix_safe ... ok
test order_is_preserved ... ok
test key_roundtrip ... ok
test desc_reverses_order ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.87s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/9cdf377fa9b66e01\out\hnsw-9cdf377fa9b66e01.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 14.33s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/860a4ef5b5aa596e\out\hybrid-860a4ef5b5aa596e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 26.31s

     Running tests\range.rs (target\debug\build\wisedb-model/88d0318cec11c4c7\out\range-88d0318cec11c4c7.exe)

running 7 tests
test catalog_reads_v1_and_writes_v2_only_for_new_index_features ... ok
test unique_index_rules ... ok
test leading_column_lookup_on_composite_index_is_in_pk_order ... ok
test concurrent_transactions_cannot_both_take_a_unique_value ... ok
test unique_index_on_duplicate_data_fails_without_writing ... ok
test pk_range_matches_model ... ok
test composite_index_range_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.85s

     Running tests\store.rs (target\debug\build\wisedb-model/6703aa33adbcd318\out\store-6703aa33adbcd318.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test documents_roundtrip_order_and_validation ... ok
test relational_crud_and_scan_order ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.92s

     Running tests\vector.rs (target\debug\build\wisedb-model/5f4074b9e612eded\out\vector-5f4074b9e612eded.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 1.19s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/152db63223868cd1\out\wisedb_raft-152db63223868cd1.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/a05d8815e25ef865\out\batch_apply-a05d8815e25ef865.exe)

running 2 tests
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.87s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/0cc865429a9297a9\out\cluster-0cc865429a9297a9.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 28.61s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3dcd50278b6f7e07\out\failstop-3dcd50278b6f7e07.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/008543e41e2b9e54\out\wisedb_server-008543e41e2b9e54.exe)

running 7 tests
test auth::tests::ct_eq_basics ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test memory::tests::total_ram_is_readable ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/e8a7134b0eb84fda\out\wisedb_server-e8a7134b0eb84fda.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/ca11429d484ae3cd\out\admission-ca11429d484ae3cd.exe)

running 6 tests
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test reads_and_writes_have_separate_lanes ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\auth.rs (target\debug\build\wisedb-server/65488ec2b904bc33\out\auth-65488ec2b904bc33.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/04ead84084cc0e25\out\cluster-04ead84084cc0e25.exe)

running 11 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.61s

     Running tests\grpc.rs (target\debug\build\wisedb-server/c097da180aaa2c94\out\grpc-c097da180aaa2c94.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.55s

     Running tests\hardening.rs (target\debug\build\wisedb-server/b2728c7c10310903\out\hardening-b2728c7c10310903.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s

     Running tests\memory.rs (target\debug\build\wisedb-server/ea28122db58dd45d\out\memory-ea28122db58dd45d.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/53dbc60a7e0a4565\out\pipeline-53dbc60a7e0a4565.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s

     Running tests\prepared.rs (target\debug\build\wisedb-server/9520811a441a0f85\out\prepared-9520811a441a0f85.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test a_prepared_statement_follows_schema_changes ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running tests\streaming.rs (target\debug\build\wisedb-server/7cca8c19848f45bf\out\streaming-7cca8c19848f45bf.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.65s

     Running tests\tls.rs (target\debug\build\wisedb-server/2e5617d34a398943\out\tls-2e5617d34a398943.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/29f9748d11eab8c8\out\wisedb_storage-29f9748d11eab8c8.exe)

running 152 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::loads_from_file ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::basic_operations ... ok
test bloom::tests::no_false_negatives ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::missing_sstable_fails_open ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test manifest::tests::state_survives_reopen ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test memtable::tests::matches_btreemap_model ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test mvcc::tests::matches_versioned_model ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 26.72s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/a7cb8c5a234a5478\out\api_surface-a7cb8c5a234a5478.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/fdf753274dd72fbb\out\logging-fdf753274dd72fbb.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/f8a51f49108df7a1\out\wisedb_txn-f8a51f49108df7a1.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::conflict_history_is_pruned ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::txn_scan_matches_model ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.79s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/f7020a93e33c3dec\out\api_surface-f7020a93e33c3dec.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/3dcefe9f6d033c7d\out\group_commit-3dcefe9f6d033c7d.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/27a2b440d6cabfd4\out\pipeline-27a2b440d6cabfd4.exe)

running 9 tests
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test dropping_a_handle_still_completes_the_commit ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.13s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### Run 2

```
    Finished `test` profile [unoptimized] target(s) in 1.45s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/b30887d7cb3e71d2\out\wisedb_bench-b30887d7cb3e71d2.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/0f14ce8bdb695744\out\bench-0f14ce8bdb695744.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/aa27f0d201b1fd7c\out\bench_ann-aa27f0d201b1fd7c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/9ecc90054f234bf8\out\bench_cache-9ecc90054f234bf8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/818ccb94f0a297c3\out\bench_commit-818ccb94f0a297c3.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/a1f4919970ccc910\out\bench_compaction-a1f4919970ccc910.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/51e98054682c278c\out\bench_memory-51e98054682c278c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/7e0269311ce349b9\out\bench_prepared-7e0269311ce349b9.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_range.rs (target\debug\build\wisedb-bench/fce8258d3d88b573\out\bench_range-fce8258d3d88b573.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/615e27601980937d\out\bench_scan-615e27601980937d.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d8493d38ca0c39a6\out\demo-d8493d38ca0c39a6.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/bb84fa3d85f0b23d\out\smoke-bb84fa3d85f0b23d.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/2824e6ad1e93eb10\out\wisedb_cli-2824e6ad1e93eb10.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/7d281fb25631d121\out\wisedb_exec-7d281fb25631d121.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/6fb3dcfad05ad957\out\exec-6fb3dcfad05ad957.exe)

running 13 tests
test conflicting_sessions_first_committer_wins ... ok
test script_runs_end_to_end ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test errors_are_reported ... ok
test documents ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test kv_drop_and_consistency ... ok
test secondary_index_is_used_and_maintained ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.32s

     Running tests\memory.rs (target\debug\build\wisedb-exec/a2fadc5578106040\out\memory-a2fadc5578106040.exe)

running 9 tests
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test work_mem_limits_a_cursor_page ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.71s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/528951680702d15a\out\pipeline-528951680702d15a.exe)

running 5 tests
test failed_commit_is_reported_at_its_statement ... ok
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\range.rs (target\debug\build\wisedb-exec/a058280fbc76e02c\out\range-a058280fbc76e02c.exe)

running 10 tests
test negative_zero_is_equal_to_zero_through_an_index ... ok
test unique_violation_is_invalid_and_leaves_no_half_row ... ok
test upper_bound_only_range_skips_nulls ... ok
test order_by_on_wide_and_document ... ok
test primary_key_prefix_and_range_scan ... ok
test sort_without_index_keeps_only_limit_rows_in_memory ... ok
test range_filters_read_only_the_range ... ok
test order_by_with_limit_reads_only_that_many_rows_from_the_index ... ok
test cursor_pages_follow_the_order ... ok
test planned_queries_match_a_plain_oracle ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.97s

     Running tests\stream.rs (target\debug\build\wisedb-exec/500bd4e694fdac81\out\stream-500bd4e694fdac81.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test empty_result_still_sends_columns_and_the_last_marker ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_errors_surface_before_any_row ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.58s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/a19335e9adb626d1\out\wisedb_lang-a19335e9adb626d1.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/40111f8c03459351\out\lang-40111f8c03459351.exe)

running 21 tests
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test ambiguous_patterns_are_reported ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test every_op_type_parses ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test language_without_the_new_words_still_loads ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test scripts_comments_and_multiple_statements ... ok
test range_operators_order_by_and_composite_index_parse ... ok
test semantic_checks_at_parse_time ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.39s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/f8cc09e36803503d\out\prepared-f8cc09e36803503d.exe)

running 6 tests
test a_hostile_value_stays_a_value ... ok
test bound_statements_equal_the_literal_ones ... ok
test prepared_cache_evicts_the_least_recently_used ... ok
test vectors_bind_without_text ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/889f3d22e893477e\out\wisedb_model-889f3d22e893477e.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/0a7f8290ad9454f6\out\ann-0a7f8290ad9454f6.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.39s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ff417999180f1da8\out\ann_async-ff417999180f1da8.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.57s

     Running tests\catalog.rs (target\debug\build\wisedb-model/670156e341cccd4c\out\catalog-670156e341cccd4c.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/cc8c04824ce023a3\out\encoding_props-cc8c04824ce023a3.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test key_roundtrip ... ok
test desc_reverses_order ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.31s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/9cdf377fa9b66e01\out\hnsw-9cdf377fa9b66e01.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.66s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/860a4ef5b5aa596e\out\hybrid-860a4ef5b5aa596e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 16.64s

     Running tests\range.rs (target\debug\build\wisedb-model/88d0318cec11c4c7\out\range-88d0318cec11c4c7.exe)

running 7 tests
test catalog_reads_v1_and_writes_v2_only_for_new_index_features ... ok
test leading_column_lookup_on_composite_index_is_in_pk_order ... ok
test unique_index_rules ... ok
test unique_index_on_duplicate_data_fails_without_writing ... ok
test concurrent_transactions_cannot_both_take_a_unique_value ... ok
test pk_range_matches_model ... ok
test composite_index_range_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.52s

     Running tests\store.rs (target\debug\build\wisedb-model/6703aa33adbcd318\out\store-6703aa33adbcd318.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.39s

     Running tests\vector.rs (target\debug\build\wisedb-model/5f4074b9e612eded\out\vector-5f4074b9e612eded.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.86s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/152db63223868cd1\out\wisedb_raft-152db63223868cd1.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/a05d8815e25ef865\out\batch_apply-a05d8815e25ef865.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.58s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/0cc865429a9297a9\out\cluster-0cc865429a9297a9.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.88s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3dcd50278b6f7e07\out\failstop-3dcd50278b6f7e07.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/008543e41e2b9e54\out\wisedb_server-008543e41e2b9e54.exe)

running 7 tests
test auth::tests::ct_eq_basics ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test memory::tests::total_ram_is_readable ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/e8a7134b0eb84fda\out\wisedb_server-e8a7134b0eb84fda.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/ca11429d484ae3cd\out\admission-ca11429d484ae3cd.exe)

running 6 tests
test reads_and_writes_have_separate_lanes ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\auth.rs (target\debug\build\wisedb-server/65488ec2b904bc33\out\auth-65488ec2b904bc33.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\cluster.rs (target\debug\build\wisedb-server/04ead84084cc0e25\out\cluster-04ead84084cc0e25.exe)

running 11 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test transaction_is_one_atomic_replicated_command ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.35s

     Running tests\grpc.rs (target\debug\build\wisedb-server/c097da180aaa2c94\out\grpc-c097da180aaa2c94.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test script_over_the_wire ... ok
test quick_transaction_within_limits_still_commits ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/b2728c7c10310903\out\hardening-b2728c7c10310903.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.08s

     Running tests\memory.rs (target\debug\build\wisedb-server/ea28122db58dd45d\out\memory-ea28122db58dd45d.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.33s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/53dbc60a7e0a4565\out\pipeline-53dbc60a7e0a4565.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\prepared.rs (target\debug\build\wisedb-server/9520811a441a0f85\out\prepared-9520811a441a0f85.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test a_prepared_statement_follows_schema_changes ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\streaming.rs (target\debug\build\wisedb-server/7cca8c19848f45bf\out\streaming-7cca8c19848f45bf.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.38s

     Running tests\tls.rs (target\debug\build\wisedb-server/2e5617d34a398943\out\tls-2e5617d34a398943.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/29f9748d11eab8c8\out\wisedb_storage-29f9748d11eab8c8.exe)

running 152 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::decode_rejects_garbage ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test bloom::tests::no_false_negatives ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::loads_from_file ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::basic_operations ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::complete_batch_survives_reopen ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test manifest::tests::state_survives_reopen ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test memtable::tests::matches_btreemap_model ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test sstable_reader::tests::works_without_bloom ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 24.02s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/a7cb8c5a234a5478\out\api_surface-a7cb8c5a234a5478.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test db_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/fdf753274dd72fbb\out\logging-fdf753274dd72fbb.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/f8a51f49108df7a1\out\wisedb_txn-f8a51f49108df7a1.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::txn_scan_matches_model ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.59s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/f7020a93e33c3dec\out\api_surface-f7020a93e33c3dec.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/3dcefe9f6d033c7d\out\group_commit-3dcefe9f6d033c7d.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.33s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/27a2b440d6cabfd4\out\pipeline-27a2b440d6cabfd4.exe)

running 9 tests
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test dropping_a_handle_still_completes_the_commit ... ok
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.19s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### Run 3

```
    Finished `test` profile [unoptimized] target(s) in 1.41s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/b30887d7cb3e71d2\out\wisedb_bench-b30887d7cb3e71d2.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/0f14ce8bdb695744\out\bench-0f14ce8bdb695744.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/aa27f0d201b1fd7c\out\bench_ann-aa27f0d201b1fd7c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/9ecc90054f234bf8\out\bench_cache-9ecc90054f234bf8.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/818ccb94f0a297c3\out\bench_commit-818ccb94f0a297c3.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/a1f4919970ccc910\out\bench_compaction-a1f4919970ccc910.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/51e98054682c278c\out\bench_memory-51e98054682c278c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/7e0269311ce349b9\out\bench_prepared-7e0269311ce349b9.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_range.rs (target\debug\build\wisedb-bench/fce8258d3d88b573\out\bench_range-fce8258d3d88b573.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/615e27601980937d\out\bench_scan-615e27601980937d.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/d8493d38ca0c39a6\out\demo-d8493d38ca0c39a6.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/bb84fa3d85f0b23d\out\smoke-bb84fa3d85f0b23d.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/2824e6ad1e93eb10\out\wisedb_cli-2824e6ad1e93eb10.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/7d281fb25631d121\out\wisedb_exec-7d281fb25631d121.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\exec.rs (target\debug\build\wisedb-exec/6fb3dcfad05ad957\out\exec-6fb3dcfad05ad957.exe)

running 13 tests
test error_kinds ... ok
test conflicting_sessions_first_committer_wins ... ok
test errors_are_reported ... ok
test relational_crud_filter_limit_projection ... ok
test documents ... ok
test script_runs_end_to_end ... ok
test secondary_index_is_used_and_maintained ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test kv_drop_and_consistency ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s

     Running tests\memory.rs (target\debug\build\wisedb-exec/a2fadc5578106040\out\memory-a2fadc5578106040.exe)

running 9 tests
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test work_mem_limits_a_cursor_page ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.74s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/528951680702d15a\out\pipeline-528951680702d15a.exe)

running 5 tests
test failed_commit_is_reported_at_its_statement ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\range.rs (target\debug\build\wisedb-exec/a058280fbc76e02c\out\range-a058280fbc76e02c.exe)

running 10 tests
test upper_bound_only_range_skips_nulls ... ok
test negative_zero_is_equal_to_zero_through_an_index ... ok
test unique_violation_is_invalid_and_leaves_no_half_row ... ok
test order_by_on_wide_and_document ... ok
test primary_key_prefix_and_range_scan ... ok
test sort_without_index_keeps_only_limit_rows_in_memory ... ok
test order_by_with_limit_reads_only_that_many_rows_from_the_index ... ok
test range_filters_read_only_the_range ... ok
test cursor_pages_follow_the_order ... ok
test planned_queries_match_a_plain_oracle ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.96s

     Running tests\stream.rs (target\debug\build\wisedb-exec/500bd4e694fdac81\out\stream-500bd4e694fdac81.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test stream_errors_surface_before_any_row ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.58s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/a19335e9adb626d1\out\wisedb_lang-a19335e9adb626d1.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/40111f8c03459351\out\lang-40111f8c03459351.exe)

running 21 tests
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test ambiguous_patterns_are_reported ... ok
test every_op_type_parses ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test language_without_the_new_words_still_loads ... ok
test scripts_comments_and_multiple_statements ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test semantic_checks_at_parse_time ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test range_operators_order_by_and_composite_index_parse ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 21 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.13s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/f8cc09e36803503d\out\prepared-f8cc09e36803503d.exe)

running 6 tests
test vectors_bind_without_text ... ok
test prepared_cache_evicts_the_least_recently_used ... ok
test bound_statements_equal_the_literal_ones ... ok
test a_hostile_value_stays_a_value ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/889f3d22e893477e\out\wisedb_model-889f3d22e893477e.exe)

running 1 test
test ann::tests::older_op_cannot_overwrite_newer ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/0a7f8290ad9454f6\out\ann-0a7f8290ad9454f6.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.51s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ff417999180f1da8\out\ann_async-ff417999180f1da8.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.18s

     Running tests\catalog.rs (target\debug\build\wisedb-model/670156e341cccd4c\out\catalog-670156e341cccd4c.exe)

running 6 tests
test check_row_types ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/cc8c04824ce023a3\out\encoding_props-cc8c04824ce023a3.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.30s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/9cdf377fa9b66e01\out\hnsw-9cdf377fa9b66e01.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.38s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/860a4ef5b5aa596e\out\hybrid-860a4ef5b5aa596e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 16.84s

     Running tests\range.rs (target\debug\build\wisedb-model/88d0318cec11c4c7\out\range-88d0318cec11c4c7.exe)

running 7 tests
test catalog_reads_v1_and_writes_v2_only_for_new_index_features ... ok
test leading_column_lookup_on_composite_index_is_in_pk_order ... ok
test unique_index_on_duplicate_data_fails_without_writing ... ok
test unique_index_rules ... ok
test concurrent_transactions_cannot_both_take_a_unique_value ... ok
test pk_range_matches_model ... ok
test composite_index_range_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.66s

     Running tests\store.rs (target\debug\build\wisedb-model/6703aa33adbcd318\out\store-6703aa33adbcd318.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test documents_roundtrip_order_and_validation ... ok
test relational_crud_and_scan_order ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.33s

     Running tests\vector.rs (target\debug\build\wisedb-model/5f4074b9e612eded\out\vector-5f4074b9e612eded.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.85s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/152db63223868cd1\out\wisedb_raft-152db63223868cd1.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/a05d8815e25ef865\out\batch_apply-a05d8815e25ef865.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.57s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/0cc865429a9297a9\out\cluster-0cc865429a9297a9.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 25.05s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3dcd50278b6f7e07\out\failstop-3dcd50278b6f7e07.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/008543e41e2b9e54\out\wisedb_server-008543e41e2b9e54.exe)

running 7 tests
test auth::tests::ct_eq_basics ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test memory::tests::total_ram_is_readable ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/e8a7134b0eb84fda\out\wisedb_server-e8a7134b0eb84fda.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/ca11429d484ae3cd\out\admission-ca11429d484ae3cd.exe)

running 6 tests
test a_cancelled_waiter_gives_its_place_back ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test reads_and_writes_have_separate_lanes ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\auth.rs (target\debug\build\wisedb-server/65488ec2b904bc33\out\auth-65488ec2b904bc33.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/04ead84084cc0e25\out\cluster-04ead84084cc0e25.exe)

running 11 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test cluster_over_tls_with_token_replicates ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.37s

     Running tests\grpc.rs (target\debug\build\wisedb-server/c097da180aaa2c94\out\grpc-c097da180aaa2c94.exe)

running 8 tests
test errors_are_reported_with_partial_results ... ok
test consistency_field_is_accepted_and_hidden ... ok
test script_over_the_wire ... ok
test quick_transaction_within_limits_still_commits ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/b2728c7c10310903\out\hardening-b2728c7c10310903.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.11s

     Running tests\memory.rs (target\debug\build\wisedb-server/ea28122db58dd45d\out\memory-ea28122db58dd45d.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/53dbc60a7e0a4565\out\pipeline-53dbc60a7e0a4565.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\prepared.rs (target\debug\build\wisedb-server/9520811a441a0f85\out\prepared-9520811a441a0f85.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test a_prepared_statement_follows_schema_changes ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\streaming.rs (target\debug\build\wisedb-server/7cca8c19848f45bf\out\streaming-7cca8c19848f45bf.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.32s

     Running tests\tls.rs (target\debug\build\wisedb-server/2e5617d34a398943\out\tls-2e5617d34a398943.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/29f9748d11eab8c8\out\wisedb_storage-29f9748d11eab8c8.exe)

running 152 tests
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test batch::tests::new_batch_is_empty ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test bloom::tests::no_false_negatives ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::missing_sstable_fails_open ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test manifest::tests::state_survives_reopen ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::empty_table ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 22.27s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/a7cb8c5a234a5478\out\api_surface-a7cb8c5a234a5478.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test error_variants_are_matchable ... ok
test db_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\logging.rs (target\debug\build\wisedb-storage/fdf753274dd72fbb\out\logging-fdf753274dd72fbb.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/f8a51f49108df7a1\out\wisedb_txn-f8a51f49108df7a1.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::conflict_history_is_pruned ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::txn_scan_matches_model ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.32s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/f7020a93e33c3dec\out\api_surface-f7020a93e33c3dec.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/3dcefe9f6d033c7d\out\group_commit-3dcefe9f6d033c7d.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/27a2b440d6cabfd4\out\pipeline-27a2b440d6cabfd4.exe)

running 9 tests
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test dropping_a_handle_still_completes_the_commit ... ok
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.07s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

## Days 40, 41: durability + merge operators (cargo test --workspace --no-fail-fast, 3 runs)

Har run: passed=476 failed=0 ignored=8. clippy aur doc -D warnings saaf.

### Run 1

```
   Compiling wisedb-storage v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-storage)
   Compiling wisedb-txn v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-txn)
   Compiling wisedb-model v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-model)
   Compiling wisedb-lang v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-lang)
   Compiling wisedb-exec v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-exec)
   Compiling wisedb-raft v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-raft)
   Compiling wisedb-bench v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-bench)
   Compiling wisedb-server v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-server)
   Compiling wisedb-cli v0.1.0 (C:\Users\hp\Desktop\wisedb\.claude\worktrees\agent-a32585c9380fbd58f\crates\wisedb-cli)
    Finished `test` profile [unoptimized] target(s) in 2m 15s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/7a2d09cd5e0512a5\out\wisedb_bench-7a2d09cd5e0512a5.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/f81efd47e312a274\out\bench-f81efd47e312a274.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/6352590b4946c7ff\out\bench_ann-6352590b4946c7ff.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/a1b6301d7cdf879c\out\bench_cache-a1b6301d7cdf879c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/f447eb54926c893e\out\bench_commit-f447eb54926c893e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/d4d9e9f9ad2ede8b\out\bench_compaction-d4d9e9f9ad2ede8b.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_durability.rs (target\debug\build\wisedb-bench/3cba813525b9feb4\out\bench_durability-3cba813525b9feb4.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/0aee73b8b8ff6629\out\bench_memory-0aee73b8b8ff6629.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_merge.rs (target\debug\build\wisedb-bench/7a95bc301533d88a\out\bench_merge-7a95bc301533d88a.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/0f911dcff76dfb43\out\bench_prepared-0f911dcff76dfb43.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_range.rs (target\debug\build\wisedb-bench/c87013cceff2d397\out\bench_range-c87013cceff2d397.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/3afc7d2c39dfc4a4\out\bench_scan-3afc7d2c39dfc4a4.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/39a7a67efc49619a\out\demo-39a7a67efc49619a.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/c940216da60a7967\out\smoke-c940216da60a7967.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f60aeef4fbc7736a\out\wisedb_cli-f60aeef4fbc7736a.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/b85af97578a5f9fa\out\wisedb_exec-b85af97578a5f9fa.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\durability.rs (target\debug\build\wisedb-exec/a54c5c508502c2ee\out\durability-a54c5c508502c2ee.exe)

running 6 tests
test set_durability_is_refused_inside_an_atomic_batch ... ok
test request_level_overrides_the_session_level ... ok
test a_transaction_takes_the_strictest_table_it_wrote ... ok
test table_option_is_stored_and_applied ... ok
test session_level_applies_but_never_weakens_a_strict_table ... ok
test a_merge_on_a_strict_table_stays_strict_in_an_async_session ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running tests\exec.rs (target\debug\build\wisedb-exec/4f051b6290a2593e\out\exec-4f051b6290a2593e.exe)

running 13 tests
test conflicting_sessions_first_committer_wins ... ok
test errors_are_reported ... ok
test relational_crud_filter_limit_projection ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test error_kinds ... ok
test documents ... ok
test secondary_index_is_used_and_maintained ... ok
test kv_drop_and_consistency ... ok
test script_runs_end_to_end ... ok
test wide_column_partition_reads ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s

     Running tests\memory.rs (target\debug\build\wisedb-exec/2b710724d3f3b875\out\memory-2b710724d3f3b875.exe)

running 9 tests
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test work_mem_limits_a_cursor_page ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.78s

     Running tests\merge.rs (target\debug\build\wisedb-exec/d1ccae9093b73d2a\out\merge-d1ccae9093b73d2a.exe)

running 12 tests
test merge_syntax_maps_to_the_right_op ... ok
test mixed_set_and_merge_is_applied_and_checked ... ok
test bad_merges_are_rejected_at_write_time ... ok
test normal_writes_still_conflict_with_merges ... ok
test wide_column_merge_falls_back_to_read_modify_write ... ok
test read_before_merge_is_conflict_checked_blind_merge_is_not ... ok
test every_operator_and_read_your_own_merges ... ok
test merge_on_a_later_column_of_a_composite_index_is_refused ... ok
test conflict_report_names_the_table_and_hot_row ... ok
test last_writer_wins_tables_skip_the_conflict_check ... ok
test snapshot_compaction_and_restart_keep_the_sum ... ok
test concurrent_increments_never_conflict_and_sum_exactly ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.29s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/f51b5939031a0a5a\out\pipeline-f51b5939031a0a5a.exe)

running 5 tests
test failed_commit_is_reported_at_its_statement ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\range.rs (target\debug\build\wisedb-exec/98dced00f0a63dfc\out\range-98dced00f0a63dfc.exe)

running 10 tests
test unique_violation_is_invalid_and_leaves_no_half_row ... ok
test negative_zero_is_equal_to_zero_through_an_index ... ok
test order_by_on_wide_and_document ... ok
test upper_bound_only_range_skips_nulls ... ok
test primary_key_prefix_and_range_scan ... ok
test sort_without_index_keeps_only_limit_rows_in_memory ... ok
test range_filters_read_only_the_range ... ok
test order_by_with_limit_reads_only_that_many_rows_from_the_index ... ok
test cursor_pages_follow_the_order ... ok
test planned_queries_match_a_plain_oracle ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.08s

     Running tests\stream.rs (target\debug\build\wisedb-exec/fac19f9bf7c0fe83\out\stream-fac19f9bf7c0fe83.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test stream_errors_surface_before_any_row ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 7.07s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/0e255736ac24fcdb\out\wisedb_lang-0e255736ac24fcdb.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/790aa7c930c3c14a\out\lang-790aa7c930c3c14a.exe)

running 22 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test admin_ops_parse ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test durability_command_and_table_option ... ok
test every_op_type_parses ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test scripts_comments_and_multiple_statements ... ok
test range_operators_order_by_and_composite_index_parse ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test language_without_the_new_words_still_loads ... ok
test semantic_checks_at_parse_time ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test oversized_script_is_rejected_up_front ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.71s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/b3a36c6f184b3e1a\out\prepared-b3a36c6f184b3e1a.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test a_hostile_value_stays_a_value ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test vectors_bind_without_text ... ok
test bound_statements_equal_the_literal_ones ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/1e82bb193bc5c918\out\wisedb_model-1e82bb193bc5c918.exe)

running 3 tests
test merge::tests::row_merge_applies_operand_and_rejects_garbage ... ok
test ann::tests::older_op_cannot_overwrite_newer ... ok
test merge::tests::merge_datum_rules ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/90aa7f0186ff1fe2\out\ann-90aa7f0186ff1fe2.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.93s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ea8cbf74a49f96ea\out\ann_async-ea8cbf74a49f96ea.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.83s

     Running tests\catalog.rs (target\debug\build\wisedb-model/e21139f2ee50b1ba\out\catalog-e21139f2ee50b1ba.exe)

running 8 tests
test check_row_types ... ok
test schema_format_keeps_old_bytes_readable_and_versions_durability ... ok
test old_schema_bytes_decode_as_strict_and_lww_bumps_the_version ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/31824a3ea3716434\out\encoding_props-31824a3ea3716434.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.63s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/04454591d462081c\out\hnsw-04454591d462081c.exe)

running 11 tests
test empty_single_and_k_edges ... ok
test tuning_recall_vs_ef_m_and_data ... ignored
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 11.03s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/bf4d68b33ea1630e\out\hybrid-bf4d68b33ea1630e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 19.11s

     Running tests\range.rs (target\debug\build\wisedb-model/7e9cae799912a9c1\out\range-7e9cae799912a9c1.exe)

running 7 tests
test catalog_reads_v1_and_writes_v2_only_for_new_index_features ... ok
test unique_index_on_duplicate_data_fails_without_writing ... ok
test leading_column_lookup_on_composite_index_is_in_pk_order ... ok
test unique_index_rules ... ok
test concurrent_transactions_cannot_both_take_a_unique_value ... ok
test pk_range_matches_model ... ok
test composite_index_range_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.53s

     Running tests\store.rs (target\debug\build\wisedb-model/84cbb7a25ba31f9a\out\store-84cbb7a25ba31f9a.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test documents_roundtrip_order_and_validation ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.50s

     Running tests\vector.rs (target\debug\build\wisedb-model/a75623787a779cbc\out\vector-a75623787a779cbc.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 1.59s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/717545252b164a59\out\wisedb_raft-717545252b164a59.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/67d0c329c3a44366\out\batch_apply-67d0c329c3a44366.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.47s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/1a17bc500f443eca\out\cluster-1a17bc500f443eca.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 30.67s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3b0f0c1a0ad2bbe9\out\failstop-3b0f0c1a0ad2bbe9.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/659848e35a3caf96\out\wisedb_server-659848e35a3caf96.exe)

running 7 tests
test memory::tests::storage_settings_follow_the_budget ... ok
test auth::tests::ct_eq_basics ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test memory::tests::total_ram_is_readable ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/96f3f28f8b476234\out\wisedb_server-96f3f28f8b476234.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/800254fdd5ae1abc\out\admission-800254fdd5ae1abc.exe)

running 6 tests
test reads_and_writes_have_separate_lanes ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\auth.rs (target\debug\build\wisedb-server/3a5ff16fce9ba2ce\out\auth-3a5ff16fce9ba2ce.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/4d7c646ca2de26e4\out\cluster-4d7c646ca2de26e4.exe)

running 12 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test prepared_statements_replicate_through_raft ... ok
test transaction_is_one_atomic_replicated_command ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test merges_converge_to_the_same_sum_on_every_node ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.85s

     Running tests\durability.rs (target\debug\build\wisedb-server/2792b32c0be5195e\out\durability-2792b32c0be5195e.exe)

running 1 test
test request_durability_applies_to_execute_and_stream_for_that_request_only ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s

     Running tests\grpc.rs (target\debug\build\wisedb-server/df2df4dfb827af9d\out\grpc-df2df4dfb827af9d.exe)

running 8 tests
test errors_are_reported_with_partial_results ... ok
test consistency_field_is_accepted_and_hidden ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.52s

     Running tests\hardening.rs (target\debug\build\wisedb-server/632658ba639a4bf1\out\hardening-632658ba639a4bf1.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.07s

     Running tests\memory.rs (target\debug\build\wisedb-server/8532a96c53336af1\out\memory-8532a96c53336af1.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/d6bfa17beb2f11aa\out\pipeline-d6bfa17beb2f11aa.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\prepared.rs (target\debug\build\wisedb-server/c291a5a8bc016d11\out\prepared-c291a5a8bc016d11.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test a_prepared_statement_follows_schema_changes ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running tests\streaming.rs (target\debug\build\wisedb-server/90bc5f6398248cc5\out\streaming-90bc5f6398248cc5.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 18.68s

     Running tests\tls.rs (target\debug\build\wisedb-server/a17adcd414a7338f\out\tls-a17adcd414a7338f.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/420f625f67eb4923\out\wisedb_storage-420f625f67eb4923.exe)

running 152 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::key_hash_is_stable ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test bloom::tests::tiny_filters_work ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test bloom::tests::no_false_negatives ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::db_works_as_dyn_engine ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_count_operations ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test manifest::tests::state_survives_reopen ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test mvcc::tests::delete_is_a_version ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test memtable::tests::matches_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::empty_table ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test sstable_reader::tests::works_without_bloom ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 31.95s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/2d2eda65d1a5e5e6\out\api_surface-2d2eda65d1a5e5e6.exe)

running 7 tests
test compaction_traits_are_object_safe ... ok
test batch_and_entry_shapes_are_frozen ... ok
test error_variants_are_matchable ... ok
test db_signatures_are_frozen ... ok
test mvcc_signatures_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\durability.rs (target\debug\build\wisedb-storage/c4acc7cb21314db6\out\durability-c4acc7cb21314db6.exe)

running 5 tests
test a_zero_window_is_rejected ... ok
test async_write_returns_without_fsync_and_strict_covers_it ... ok
test background_syncer_makes_async_writes_durable ... ok
test clean_shutdown_drains_the_async_buffer ... ok
test a_full_async_buffer_forces_a_sync ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\logging.rs (target\debug\build\wisedb-storage/b6c2b149fde3bb8a\out\logging-b6c2b149fde3bb8a.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\merge.rs (target\debug\build\wisedb-storage/f7115d408ae78c8c\out\merge-f7115d408ae78c8c.exe)

running 6 tests
test unknown_merge_format_is_an_error ... ok
test reads_and_scans_fold_operands_in_commit_order ... ok
test long_chains_are_materialized_at_write_time ... ok
test old_format_data_reads_unchanged_and_accepts_merges ... ok
test without_an_operator_merges_are_kept_and_reads_fail ... ok
test compaction_folds_below_the_watermark_only ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/0535140f618bb1a7\out\wisedb_txn-0535140f618bb1a7.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::conflict_history_is_pruned ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::txn_scan_matches_model ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.86s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/225d8a14d001e187\out\api_surface-225d8a14d001e187.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\durability.rs (target\debug\build\wisedb-txn/d466abdfb817bbac\out\durability-d466abdfb817bbac.exe)

running 6 tests
test crash_child ... ok
test the_strictest_of_client_and_table_levels_wins ... ok
test periodic_default_skips_fsync_but_explicit_strict_does_not ... ok
test async_commit_needs_no_fsync_and_is_visible_at_once ... ok
test async_commit_waits_for_an_earlier_strict_one ... ok

running 1 test
test crash_child ... test after_a_crash_strict_survives_and_only_the_last_async_window_is_lost ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/b9d354d2f064f8cd\out\group_commit-b9d354d2f064f8cd.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\merge.rs (target\debug\build\wisedb-txn/d616ccfdf80e1e09\out\merge-d616ccfdf80e1e09.exe)

running 4 tests
test skipping_commits_append_in_ts_order ... ok
test blind_merges_commute_and_compose_with_local_writes ... ok
test a_recorded_read_brings_the_conflict_check_back ... ok
test replay_gives_the_same_value_and_hot_keys_are_counted ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/4a75d1383f8f5600\out\pipeline-4a75d1383f8f5600.exe)

running 9 tests
test dropping_a_handle_still_completes_the_commit ... ok
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.13s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### Run 2

```
    Finished `test` profile [unoptimized] target(s) in 4.92s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/7a2d09cd5e0512a5\out\wisedb_bench-7a2d09cd5e0512a5.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/f81efd47e312a274\out\bench-f81efd47e312a274.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/6352590b4946c7ff\out\bench_ann-6352590b4946c7ff.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/a1b6301d7cdf879c\out\bench_cache-a1b6301d7cdf879c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/f447eb54926c893e\out\bench_commit-f447eb54926c893e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/d4d9e9f9ad2ede8b\out\bench_compaction-d4d9e9f9ad2ede8b.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_durability.rs (target\debug\build\wisedb-bench/3cba813525b9feb4\out\bench_durability-3cba813525b9feb4.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/0aee73b8b8ff6629\out\bench_memory-0aee73b8b8ff6629.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_merge.rs (target\debug\build\wisedb-bench/7a95bc301533d88a\out\bench_merge-7a95bc301533d88a.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/0f911dcff76dfb43\out\bench_prepared-0f911dcff76dfb43.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_range.rs (target\debug\build\wisedb-bench/c87013cceff2d397\out\bench_range-c87013cceff2d397.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/3afc7d2c39dfc4a4\out\bench_scan-3afc7d2c39dfc4a4.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/39a7a67efc49619a\out\demo-39a7a67efc49619a.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/c940216da60a7967\out\smoke-c940216da60a7967.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f60aeef4fbc7736a\out\wisedb_cli-f60aeef4fbc7736a.exe)

running 3 tests
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::hints_follow_error_code ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/b85af97578a5f9fa\out\wisedb_exec-b85af97578a5f9fa.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\durability.rs (target\debug\build\wisedb-exec/a54c5c508502c2ee\out\durability-a54c5c508502c2ee.exe)

running 6 tests
test set_durability_is_refused_inside_an_atomic_batch ... ok
test a_transaction_takes_the_strictest_table_it_wrote ... ok
test request_level_overrides_the_session_level ... ok
test table_option_is_stored_and_applied ... ok
test session_level_applies_but_never_weakens_a_strict_table ... ok
test a_merge_on_a_strict_table_stays_strict_in_an_async_session ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\exec.rs (target\debug\build\wisedb-exec/4f051b6290a2593e\out\exec-4f051b6290a2593e.exe)

running 13 tests
test script_runs_end_to_end ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test conflicting_sessions_first_committer_wins ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test error_kinds ... ok
test relational_crud_filter_limit_projection ... ok
test kv_drop_and_consistency ... ok
test documents ... ok
test secondary_index_is_used_and_maintained ... ok
test errors_are_reported ... ok
test wide_column_partition_reads ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.26s

     Running tests\memory.rs (target\debug\build\wisedb-exec/2b710724d3f3b875\out\memory-2b710724d3f3b875.exe)

running 9 tests
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test work_mem_limits_a_cursor_page ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.85s

     Running tests\merge.rs (target\debug\build\wisedb-exec/d1ccae9093b73d2a\out\merge-d1ccae9093b73d2a.exe)

running 12 tests
test merge_syntax_maps_to_the_right_op ... ok
test wide_column_merge_falls_back_to_read_modify_write ... ok
test mixed_set_and_merge_is_applied_and_checked ... ok
test bad_merges_are_rejected_at_write_time ... ok
test last_writer_wins_tables_skip_the_conflict_check ... ok
test read_before_merge_is_conflict_checked_blind_merge_is_not ... ok
test merge_on_a_later_column_of_a_composite_index_is_refused ... ok
test every_operator_and_read_your_own_merges ... ok
test normal_writes_still_conflict_with_merges ... ok
test conflict_report_names_the_table_and_hot_row ... ok
test snapshot_compaction_and_restart_keep_the_sum ... ok
test concurrent_increments_never_conflict_and_sum_exactly ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.94s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/f51b5939031a0a5a\out\pipeline-f51b5939031a0a5a.exe)

running 5 tests
test failed_commit_is_reported_at_its_statement ... ok
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running tests\range.rs (target\debug\build\wisedb-exec/98dced00f0a63dfc\out\range-98dced00f0a63dfc.exe)

running 10 tests
test negative_zero_is_equal_to_zero_through_an_index ... ok
test unique_violation_is_invalid_and_leaves_no_half_row ... ok
test primary_key_prefix_and_range_scan ... ok
test upper_bound_only_range_skips_nulls ... ok
test order_by_on_wide_and_document ... ok
test sort_without_index_keeps_only_limit_rows_in_memory ... ok
test range_filters_read_only_the_range ... ok
test order_by_with_limit_reads_only_that_many_rows_from_the_index ... ok
test cursor_pages_follow_the_order ... ok
test planned_queries_match_a_plain_oracle ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.08s

     Running tests\stream.rs (target\debug\build\wisedb-exec/fac19f9bf7c0fe83\out\stream-fac19f9bf7c0fe83.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_errors_surface_before_any_row ... ok
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 6.96s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/0e255736ac24fcdb\out\wisedb_lang-0e255736ac24fcdb.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/790aa7c930c3c14a\out\lang-790aa7c930c3c14a.exe)

running 22 tests
test a_very_different_language_works_without_code_changes ... ok
test ambiguous_patterns_are_reported ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test admin_ops_parse ... ok
test expression_precedence_parens_and_not ... ok
test durability_command_and_table_option ... ok
test every_op_type_parses ... ok
test is_complete_tells_repl_when_to_send ... ok
test language_without_the_new_words_still_loads ... ok
test range_operators_order_by_and_composite_index_parse ... ok
test scripts_comments_and_multiple_statements ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test oversized_script_is_rejected_up_front ... ok
test semantic_checks_at_parse_time ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.14s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/b3a36c6f184b3e1a\out\prepared-b3a36c6f184b3e1a.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test a_hostile_value_stays_a_value ... ok
test vectors_bind_without_text ... ok
test bound_statements_equal_the_literal_ones ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/1e82bb193bc5c918\out\wisedb_model-1e82bb193bc5c918.exe)

running 3 tests
test ann::tests::older_op_cannot_overwrite_newer ... ok
test merge::tests::row_merge_applies_operand_and_rejects_garbage ... ok
test merge::tests::merge_datum_rules ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/90aa7f0186ff1fe2\out\ann-90aa7f0186ff1fe2.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.50s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ea8cbf74a49f96ea\out\ann_async-ea8cbf74a49f96ea.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.14s

     Running tests\catalog.rs (target\debug\build\wisedb-model/e21139f2ee50b1ba\out\catalog-e21139f2ee50b1ba.exe)

running 8 tests
test check_row_types ... ok
test old_schema_bytes_decode_as_strict_and_lww_bumps_the_version ... ok
test schema_format_keeps_old_bytes_readable_and_versions_durability ... ok
test invalid_schemas_are_rejected ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test concurrent_creates_never_share_an_id ... ok
test duplicate_name_and_ids_increase ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/31824a3ea3716434\out\encoding_props-31824a3ea3716434.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test desc_reverses_order ... ok
test key_roundtrip ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.28s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/04454591d462081c\out\hnsw-04454591d462081c.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.63s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/bf4d68b33ea1630e\out\hybrid-bf4d68b33ea1630e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test auto_picks_strategy_by_matching_count ... ok
test ef_doubles_until_k_results_are_found ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 17.09s

     Running tests\range.rs (target\debug\build\wisedb-model/7e9cae799912a9c1\out\range-7e9cae799912a9c1.exe)

running 7 tests
test catalog_reads_v1_and_writes_v2_only_for_new_index_features ... ok
test unique_index_on_duplicate_data_fails_without_writing ... ok
test unique_index_rules ... ok
test leading_column_lookup_on_composite_index_is_in_pk_order ... ok
test concurrent_transactions_cannot_both_take_a_unique_value ... ok
test pk_range_matches_model ... ok
test composite_index_range_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.53s

     Running tests\store.rs (target\debug\build\wisedb-model/84cbb7a25ba31f9a\out\store-84cbb7a25ba31f9a.exe)

running 7 tests
test models_do_not_bleed_into_each_other ... ok
test documents_roundtrip_order_and_validation ... ok
test relational_crud_and_scan_order ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.36s

     Running tests\vector.rs (target\debug\build\wisedb-model/a75623787a779cbc\out\vector-a75623787a779cbc.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.89s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/717545252b164a59\out\wisedb_raft-717545252b164a59.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/67d0c329c3a44366\out\batch_apply-67d0c329c3a44366.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.46s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/1a17bc500f443eca\out\cluster-1a17bc500f443eca.exe)

running 10 tests
test strong_read_barrier_leader_ok_follower_redirected ... ok
test follower_refuses_writes_and_names_the_leader ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 26.98s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3b0f0c1a0ad2bbe9\out\failstop-3b0f0c1a0ad2bbe9.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/659848e35a3caf96\out\wisedb_server-659848e35a3caf96.exe)

running 7 tests
test auth::tests::ct_eq_basics ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test memory::tests::total_ram_is_readable ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running unittests src\main.rs (target\debug\build\wisedb-server/96f3f28f8b476234\out\wisedb_server-96f3f28f8b476234.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/800254fdd5ae1abc\out\admission-800254fdd5ae1abc.exe)

running 6 tests
test reads_and_writes_have_separate_lanes ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\auth.rs (target\debug\build\wisedb-server/3a5ff16fce9ba2ce\out\auth-3a5ff16fce9ba2ce.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\cluster.rs (target\debug\build\wisedb-server/4d7c646ca2de26e4\out\cluster-4d7c646ca2de26e4.exe)

running 12 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_over_tls_with_token_replicates ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test merges_converge_to_the_same_sum_on_every_node ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.70s

     Running tests\durability.rs (target\debug\build\wisedb-server/2792b32c0be5195e\out\durability-2792b32c0be5195e.exe)

running 1 test
test request_durability_applies_to_execute_and_stream_for_that_request_only ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\grpc.rs (target\debug\build\wisedb-server/df2df4dfb827af9d\out\grpc-df2df4dfb827af9d.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\hardening.rs (target\debug\build\wisedb-server/632658ba639a4bf1\out\hardening-632658ba639a4bf1.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.03s

     Running tests\memory.rs (target\debug\build\wisedb-server/8532a96c53336af1\out\memory-8532a96c53336af1.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.27s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/d6bfa17beb2f11aa\out\pipeline-d6bfa17beb2f11aa.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\prepared.rs (target\debug\build\wisedb-server/c291a5a8bc016d11\out\prepared-c291a5a8bc016d11.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test a_prepared_statement_follows_schema_changes ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\streaming.rs (target\debug\build\wisedb-server/90bc5f6398248cc5\out\streaming-90bc5f6398248cc5.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.63s

     Running tests\tls.rs (target\debug\build\wisedb-server/a17adcd414a7338f\out\tls-a17adcd414a7338f.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/420f625f67eb4923\out\wisedb_storage-420f625f67eb4923.exe)

running 152 tests
test batch::tests::new_batch_is_empty ... ok
test batch::tests::clone_is_equal ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test bloom::tests::decode_rejects_garbage ... ok
test batch::tests::ops_keep_insertion_order ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test bloom::tests::tiny_filters_work ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test config::tests::loads_from_file ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test bloom::tests::no_false_negatives ... ok
test db_tests::basic_operations ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_opens_from_toml_options ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::metrics_count_operations ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test manifest::tests::state_survives_reopen ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test memtable::tests::matches_btreemap_model ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test sstable_reader::tests::empty_table ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test mvcc::tests::matches_versioned_model ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 23.29s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/2d2eda65d1a5e5e6\out\api_surface-2d2eda65d1a5e5e6.exe)

running 7 tests
test engine_trait_signatures_are_frozen ... ok
test batch_and_entry_shapes_are_frozen ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\durability.rs (target\debug\build\wisedb-storage/c4acc7cb21314db6\out\durability-c4acc7cb21314db6.exe)

running 5 tests
test a_zero_window_is_rejected ... ok
test async_write_returns_without_fsync_and_strict_covers_it ... ok
test clean_shutdown_drains_the_async_buffer ... ok
test background_syncer_makes_async_writes_durable ... ok
test a_full_async_buffer_forces_a_sync ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\logging.rs (target\debug\build\wisedb-storage/b6c2b149fde3bb8a\out\logging-b6c2b149fde3bb8a.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\merge.rs (target\debug\build\wisedb-storage/f7115d408ae78c8c\out\merge-f7115d408ae78c8c.exe)

running 6 tests
test reads_and_scans_fold_operands_in_commit_order ... ok
test unknown_merge_format_is_an_error ... ok
test long_chains_are_materialized_at_write_time ... ok
test without_an_operator_merges_are_kept_and_reads_fail ... ok
test old_format_data_reads_unchanged_and_accepts_merges ... ok
test compaction_folds_below_the_watermark_only ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/0535140f618bb1a7\out\wisedb_txn-0535140f618bb1a7.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::conflict_history_is_pruned ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::txn_scan_matches_model ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.02s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/225d8a14d001e187\out\api_surface-225d8a14d001e187.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\durability.rs (target\debug\build\wisedb-txn/d466abdfb817bbac\out\durability-d466abdfb817bbac.exe)

running 6 tests
test crash_child ... ok
test the_strictest_of_client_and_table_levels_wins ... ok
test async_commit_waits_for_an_earlier_strict_one ... ok
test async_commit_needs_no_fsync_and_is_visible_at_once ... ok

running 1 test
test crash_child ... test periodic_default_skips_fsync_but_explicit_strict_does_not ... ok
test after_a_crash_strict_survives_and_only_the_last_async_window_is_lost ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/b9d354d2f064f8cd\out\group_commit-b9d354d2f064f8cd.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\merge.rs (target\debug\build\wisedb-txn/d616ccfdf80e1e09\out\merge-d616ccfdf80e1e09.exe)

running 4 tests
test blind_merges_commute_and_compose_with_local_writes ... ok
test skipping_commits_append_in_ts_order ... ok
test a_recorded_read_brings_the_conflict_check_back ... ok
test replay_gives_the_same_value_and_hot_keys_are_counted ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/4a75d1383f8f5600\out\pipeline-4a75d1383f8f5600.exe)

running 9 tests
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test dropping_a_handle_still_completes_the_commit ... ok
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.09s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```

### Run 3

```
    Finished `test` profile [unoptimized] target(s) in 1.42s
     Running unittests src\lib.rs (target\debug\build\wisedb-bench/7a2d09cd5e0512a5\out\wisedb_bench-7a2d09cd5e0512a5.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench.rs (target\debug\build\wisedb-bench/f81efd47e312a274\out\bench-f81efd47e312a274.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_ann.rs (target\debug\build\wisedb-bench/6352590b4946c7ff\out\bench_ann-6352590b4946c7ff.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_cache.rs (target\debug\build\wisedb-bench/a1b6301d7cdf879c\out\bench_cache-a1b6301d7cdf879c.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_commit.rs (target\debug\build\wisedb-bench/f447eb54926c893e\out\bench_commit-f447eb54926c893e.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_compaction.rs (target\debug\build\wisedb-bench/d4d9e9f9ad2ede8b\out\bench_compaction-d4d9e9f9ad2ede8b.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_durability.rs (target\debug\build\wisedb-bench/3cba813525b9feb4\out\bench_durability-3cba813525b9feb4.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_memory.rs (target\debug\build\wisedb-bench/0aee73b8b8ff6629\out\bench_memory-0aee73b8b8ff6629.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_merge.rs (target\debug\build\wisedb-bench/7a95bc301533d88a\out\bench_merge-7a95bc301533d88a.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_prepared.rs (target\debug\build\wisedb-bench/0f911dcff76dfb43\out\bench_prepared-0f911dcff76dfb43.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_range.rs (target\debug\build\wisedb-bench/c87013cceff2d397\out\bench_range-c87013cceff2d397.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\bench_scan.rs (target\debug\build\wisedb-bench/3afc7d2c39dfc4a4\out\bench_scan-3afc7d2c39dfc4a4.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\bin\demo.rs (target\debug\build\wisedb-bench/39a7a67efc49619a\out\demo-39a7a67efc49619a.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\smoke.rs (target\debug\build\wisedb-bench/c940216da60a7967\out\smoke-c940216da60a7967.exe)

running 1 test
test text_to_result_roundtrip_and_vector ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running unittests src\main.rs (target\debug\build\wisedb-cli/f60aeef4fbc7736a\out\wisedb_cli-f60aeef4fbc7736a.exe)

running 3 tests
test tests::hints_follow_error_code ... ok
test tests::busy_backoff_uses_the_server_hint ... ok
test tests::params_are_typed_and_keep_their_order ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\lib.rs (target\debug\build\wisedb-exec/b85af97578a5f9fa\out\wisedb_exec-b85af97578a5f9fa.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\durability.rs (target\debug\build\wisedb-exec/a54c5c508502c2ee\out\durability-a54c5c508502c2ee.exe)

running 6 tests
test set_durability_is_refused_inside_an_atomic_batch ... ok
test request_level_overrides_the_session_level ... ok
test a_transaction_takes_the_strictest_table_it_wrote ... ok
test session_level_applies_but_never_weakens_a_strict_table ... ok
test table_option_is_stored_and_applied ... ok
test a_merge_on_a_strict_table_stays_strict_in_an_async_session ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\exec.rs (target\debug\build\wisedb-exec/4f051b6290a2593e\out\exec-4f051b6290a2593e.exe)

running 13 tests
test conflicting_sessions_first_committer_wins ... ok
test error_kinds ... ok
test too_many_rows_is_an_error_not_a_silent_cut ... ok
test documents ... ok
test script_runs_end_to_end ... ok
test relational_crud_filter_limit_projection ... ok
test transactions_commit_rollback_and_auto_commit ... ok
test secondary_index_is_used_and_maintained ... ok
test kv_drop_and_consistency ... ok
test errors_are_reported ... ok
test nearest_exact_ann_and_hybrid_agree ... ok
test wide_column_partition_reads ... ok
test passed_deadline_stops_a_scan_midway ... ok

test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.26s

     Running tests\memory.rs (target\debug\build\wisedb-exec/2b710724d3f3b875\out\memory-2b710724d3f3b875.exe)

running 9 tests
test limit_hit_while_appending_the_index_log_at_commit_is_also_too_large ... ok
test work_mem_limits_a_cursor_page ... ok
test rewriting_the_same_key_does_not_add_up ... ok
test a_big_transaction_is_too_large_and_is_rolled_back ... ok
test many_small_statements_and_autocommit_hit_the_same_limit ... ok
test work_mem_limits_result_buffers_and_leaves_data_alone ... ok
test accountant_total_is_the_sum_of_every_component ... ok
test work_mem_limits_hybrid_candidates ... ok
test pressure_shrinks_the_block_cache_first_and_restores_it ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.84s

     Running tests\merge.rs (target\debug\build\wisedb-exec/d1ccae9093b73d2a\out\merge-d1ccae9093b73d2a.exe)

running 12 tests
test merge_syntax_maps_to_the_right_op ... ok
test wide_column_merge_falls_back_to_read_modify_write ... ok
test merge_on_a_later_column_of_a_composite_index_is_refused ... ok
test mixed_set_and_merge_is_applied_and_checked ... ok
test bad_merges_are_rejected_at_write_time ... ok
test conflict_report_names_the_table_and_hot_row ... ok
test last_writer_wins_tables_skip_the_conflict_check ... ok
test normal_writes_still_conflict_with_merges ... ok
test every_operator_and_read_your_own_merges ... ok
test read_before_merge_is_conflict_checked_blind_merge_is_not ... ok
test snapshot_compaction_and_restart_keep_the_sum ... ok
test concurrent_increments_never_conflict_and_sum_exactly ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 22.08s

     Running tests\pipeline.rs (target\debug\build\wisedb-exec/f51b5939031a0a5a\out\pipeline-f51b5939031a0a5a.exe)

running 5 tests
test failed_commit_is_reported_at_its_statement ... ok
test error_in_the_middle_keeps_earlier_commits ... ok
test later_transactions_in_a_script_read_earlier_pipelined_writes ... ok
test a_commit_that_fails_while_waiting_truncates_the_results ... ok
test many_statements_in_one_script_share_fsyncs ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s

     Running tests\range.rs (target\debug\build\wisedb-exec/98dced00f0a63dfc\out\range-98dced00f0a63dfc.exe)

running 10 tests
test upper_bound_only_range_skips_nulls ... ok
test negative_zero_is_equal_to_zero_through_an_index ... ok
test unique_violation_is_invalid_and_leaves_no_half_row ... ok
test primary_key_prefix_and_range_scan ... ok
test order_by_on_wide_and_document ... ok
test sort_without_index_keeps_only_limit_rows_in_memory ... ok
test range_filters_read_only_the_range ... ok
test order_by_with_limit_reads_only_that_many_rows_from_the_index ... ok
test cursor_pages_follow_the_order ... ok
test planned_queries_match_a_plain_oracle ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.01s

     Running tests\stream.rs (target\debug\build\wisedb-exec/fac19f9bf7c0fe83\out\stream-fac19f9bf7c0fe83.exe)

running 13 tests
test one_million_rows_limit_10_reads_only_a_few_blocks ... ignored, 1M rows: release mein chalao
test cursor_limits_per_session_and_not_inside_a_transaction ... ok
test empty_result_still_sends_columns_and_the_last_marker ... ok
test stream_errors_surface_before_any_row ... ok
test non_fetch_statement_comes_as_one_other_chunk ... ok
test stream_equals_execute_for_every_data_model ... ok
test cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources ... ok
test cursor_holds_the_gc_watermark_until_closed_or_reaped ... ok
test cursor_pages_equal_the_full_result_and_see_only_its_snapshot ... ok
test stream_chunks_by_rows_and_by_bytes_and_marks_the_last ... ok
test limit_applies_after_the_filter_and_still_stops_early ... ok
test stream_stops_reading_when_the_receiver_goes_away ... ok
test limit_stops_the_scan_early_instead_of_reading_the_whole_table ... ok

test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 7.05s

     Running unittests src\lib.rs (target\debug\build\wisedb-lang/0e255736ac24fcdb\out\wisedb_lang-0e255736ac24fcdb.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\lang.rs (target\debug\build\wisedb-lang/790aa7c930c3c14a\out\lang-790aa7c930c3c14a.exe)

running 22 tests
test a_very_different_language_works_without_code_changes ... ok
test admin_ops_parse ... ok
test ambiguous_patterns_are_reported ... ok
test errors_carry_line_and_column_and_say_what_was_expected ... ok
test durability_command_and_table_option ... ok
test every_op_type_parses ... ok
test expression_precedence_parens_and_not ... ok
test is_complete_tells_repl_when_to_send ... ok
test range_operators_order_by_and_composite_index_parse ... ok
test language_without_the_new_words_still_loads ... ok
test reasonable_nesting_still_parses_and_survives_json_roundtrip ... ok
test unfilled_template_fails_and_lists_every_placeholder ... ok
test oversized_script_is_rejected_up_front ... ok
test invalid_language_files_are_rejected_with_reasons ... ok
test semantic_checks_at_parse_time ... ok
test scripts_comments_and_multiple_statements ... ok
test deeply_nested_not_is_rejected_not_crashed ... ok
test deeply_nested_parentheses_are_rejected_not_crashed ... ok
test arbitrary_text_never_panics ... ok
test expr_roundtrips_through_the_parser ... ok
test random_token_soup_never_panics ... ok
test very_long_and_chain_is_rejected_not_crashed ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.10s

     Running tests\prepared.rs (target\debug\build\wisedb-lang/b3a36c6f184b3e1a\out\prepared-b3a36c6f184b3e1a.exe)

running 6 tests
test prepared_cache_evicts_the_least_recently_used ... ok
test a_hostile_value_stays_a_value ... ok
test wrong_counts_and_misplaced_markers_are_errors ... ok
test bound_statements_equal_the_literal_ones ... ok
test vectors_bind_without_text ... ok
test a_clashing_marker_is_rejected ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running unittests src\lib.rs (target\debug\build\wisedb-model/1e82bb193bc5c918\out\wisedb_model-1e82bb193bc5c918.exe)

running 3 tests
test merge::tests::row_merge_applies_operand_and_rejects_garbage ... ok
test ann::tests::older_op_cannot_overwrite_newer ... ok
test merge::tests::merge_datum_rules ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\ann.rs (target\debug\build\wisedb-model/90aa7f0186ff1fe2\out\ann-90aa7f0186ff1fe2.exe)

running 7 tests
test checkpoint_100k_clustered ... ignored
test checkpoint_100k_uniform_worst_case ... ignored
test bad_arguments ... ok
test update_moves_vector_and_null_removes_it ... ok
test rollback_snapshot_and_own_writes ... ok
test concurrent_writers_and_searchers_keep_graph_consistent ... ok
test ann_matches_exact_and_rebuilds_after_restart ... ok

test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.70s

     Running tests\ann_async.rs (target\debug\build\wisedb-model/ea8cbf74a49f96ea\out\ann_async-ea8cbf74a49f96ea.exe)

running 11 tests
test own_delete_of_a_delta_row_does_not_shrink_the_result ... ok
test an_older_snapshot_does_not_see_later_commits_from_the_delta ... ok
test hybrid_search_reads_the_delta_and_applies_the_filter ... ok
test log_of_an_index_without_a_graph_is_trimmed ... ok
test restart_with_an_unapplied_log_gives_correct_results ... ok
test committed_vectors_are_searchable_before_the_graph_has_them ... ok
test recall_holds_when_everything_is_still_in_the_delta ... ok
test commits_slow_down_when_the_indexer_falls_behind ... ok
test applied_log_entries_are_trimmed ... ok
test concurrent_writers_and_searchers ... ok
test a_commit_larger_than_one_indexer_batch_is_applied_completely ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.31s

     Running tests\catalog.rs (target\debug\build\wisedb-model/e21139f2ee50b1ba\out\catalog-e21139f2ee50b1ba.exe)

running 8 tests
test check_row_types ... ok
test old_schema_bytes_decode_as_strict_and_lww_bumps_the_version ... ok
test schema_format_keeps_old_bytes_readable_and_versions_durability ... ok
test uncommitted_and_rolled_back_tables_are_invisible ... ok
test invalid_schemas_are_rejected ... ok
test duplicate_name_and_ids_increase ... ok
test concurrent_creates_never_share_an_id ... ok
test create_get_and_persist_across_restart ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s

     Running tests\encoding_props.rs (target\debug\build\wisedb-model/31824a3ea3716434\out\encoding_props-31824a3ea3716434.exe)

running 12 tests
test bogus_vector_length_does_not_allocate ... ok
test json_and_vector_are_not_keyable ... ok
test nan_is_canonical_and_zero_signs_differ_consistently ... ok
test prefix_end_bounds_all_extensions ... ok
test hostile_input_never_panics ... ok
test value_roundtrip ... ok
test desc_roundtrip ... ok
test key_roundtrip ... ok
test desc_reverses_order ... ok
test order_is_preserved ... ok
test truncated_is_error_or_prefix_safe ... ok
test composite_matches_vec_order ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.35s

     Running tests\hnsw.rs (target\debug\build\wisedb-model/04454591d462081c\out\hnsw-04454591d462081c.exe)

running 11 tests
test tuning_recall_vs_ef_m_and_data ... ignored
test empty_single_and_k_edges ... ok
test delete_everything_then_reuse ... ok
test tiny_graphs_are_exact ... ok
test duplicate_vectors_are_fine ... ok
test delete_update_and_reinsert ... ok
test same_seed_same_graph_different_seed_may_differ ... ok
test filter_restricts_results ... ok
test larger_ef_does_not_reduce_recall ... ok
test results_are_well_formed ... ok
test recall_at_10_is_high_for_all_metrics ... ok

test result: ok. 10 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 9.85s

     Running tests\hybrid.rs (target\debug\build\wisedb-model/bf4d68b33ea1630e\out\hybrid-bf4d68b33ea1630e.exe)

running 8 tests
test latency_by_selectivity ... ignored
test edge_cases_and_errors ... ok
test prefilter_is_exact_and_needs_no_graph ... ok
test no_filter_and_pk_filter ... ok
test same_snapshot_own_writes_updates_rollback ... ok
test ef_doubles_until_k_results_are_found ... ok
test auto_picks_strategy_by_matching_count ... ok
test filtered_ann_respects_filter_and_has_high_recall_across_selectivity ... ok

test result: ok. 7 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 16.75s

     Running tests\range.rs (target\debug\build\wisedb-model/7e9cae799912a9c1\out\range-7e9cae799912a9c1.exe)

running 7 tests
test catalog_reads_v1_and_writes_v2_only_for_new_index_features ... ok
test unique_index_rules ... ok
test unique_index_on_duplicate_data_fails_without_writing ... ok
test leading_column_lookup_on_composite_index_is_in_pk_order ... ok
test concurrent_transactions_cannot_both_take_a_unique_value ... ok
test pk_range_matches_model ... ok
test composite_index_range_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.62s

     Running tests\store.rs (target\debug\build\wisedb-model/84cbb7a25ba31f9a\out\store-84cbb7a25ba31f9a.exe)

running 7 tests
test documents_roundtrip_order_and_validation ... ok
test models_do_not_bleed_into_each_other ... ok
test relational_crud_and_scan_order ... ok
test wide_column_partitions_clustering_desc_and_delete ... ok
test secondary_index_backfill_maintenance_and_atomicity ... ok
test rows_survive_restart_and_rollback_hides_writes ... ok
test relational_with_index_matches_model ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.40s

     Running tests\vector.rs (target\debug\build\wisedb-model/a75623787a779cbc\out\vector-a75623787a779cbc.exe)

running 7 tests
test brute_force_speed ... ignored
test distance_basics ... ok
test vector_bytes_roundtrip_and_reject_bad_length ... ok
test bad_vectors_are_rejected_on_write ... ok
test search_order_ties_k_edges_and_nulls ... ok
test update_delete_rollback_and_restart ... ok
test search_matches_naive_sort ... ok

test result: ok. 6 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.91s

     Running unittests src\lib.rs (target\debug\build\wisedb-raft/717545252b164a59\out\wisedb_raft-717545252b164a59.exe)

running 1 test
test addr::tests::split_and_fallback ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\batch_apply.rs (target\debug\build\wisedb-raft/67d0c329c3a44366\out\batch_apply-67d0c329c3a44366.exe)

running 2 tests
test concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss ... ok
test failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.51s

     Running tests\cluster.rs (target\debug\build\wisedb-raft/1a17bc500f443eca\out\cluster-1a17bc500f443eca.exe)

running 10 tests
test follower_refuses_writes_and_names_the_leader ... ok
test strong_read_barrier_leader_ok_follower_redirected ... ok
test failed_command_changes_nothing_anywhere ... ok
test three_nodes_replicate_the_same_data ... ok
test partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong ... ok
test concurrent_writes_with_batch_apply_leave_three_nodes_identical ... ok
test whole_cluster_restart_keeps_data_and_does_not_double_apply ... ok
test leader_failure_new_leader_and_old_node_catches_up ... ok
test lagging_follower_gets_a_snapshot ... ok
test chaos_kill_and_partition_never_lose_acked_writes ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 35.71s

     Running tests\failstop.rs (target\debug\build\wisedb-raft/3b0f0c1a0ad2bbe9\out\failstop-3b0f0c1a0ad2bbe9.exe)

running 2 tests
test only_storage_and_conflict_errors_are_node_local ... ok
test disk_error_in_apply_stops_the_node_instead_of_skipping_the_write ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s

     Running unittests src\lib.rs (target\debug\build\wisedb-server/659848e35a3caf96\out\wisedb_server-659848e35a3caf96.exe)

running 7 tests
test auth::tests::ct_eq_basics ... ok
test memory::tests::storage_settings_follow_the_budget ... ok
test memory::tests::total_ram_is_readable ... ok
test storage_flags::tests::bad_values_are_errors ... ok
test storage_flags::tests::every_flag_maps_to_its_option ... ok
test memory::tests::sizes_parse_with_and_without_units ... ok
test auth::tests::short_token_is_refused ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running unittests src\main.rs (target\debug\build\wisedb-server/96f3f28f8b476234\out\wisedb_server-96f3f28f8b476234.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\admission.rs (target\debug\build\wisedb-server/800254fdd5ae1abc\out\admission-800254fdd5ae1abc.exe)

running 6 tests
test drain_waits_for_queued_requests_and_refuses_new_ones ... ok
test a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees ... ok
test a_cancelled_waiter_gives_its_place_back ... ok
test reads_and_writes_have_separate_lanes ... ok
test the_server_picks_the_lane_from_the_request_consistency ... ok
test a_queued_request_times_out_with_busy ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s

     Running tests\auth.rs (target\debug\build\wisedb-server/3a5ff16fce9ba2ce\out\auth-3a5ff16fce9ba2ce.exe)

running 3 tests
test client_port_has_no_raft_or_admin_rpc ... ok
test no_token_configured_means_open ... ok
test execute_needs_the_right_token ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\cluster.rs (target\debug\build\wisedb-server/4d7c646ca2de26e4\out\cluster-4d7c646ca2de26e4.exe)

running 12 tests
test an_oversized_transaction_is_refused_before_raft ... ok
test prepared_statements_replicate_through_raft ... ok
test cluster_with_auth_forms_and_serves_only_authenticated_clients ... ok
test writes_go_through_raft_and_reads_follow_the_rules ... ok
test transaction_is_one_atomic_replicated_command ... ok
test cluster_over_tls_with_token_replicates ... ok
test peer_port_demands_a_client_certificate ... ok
test two_simultaneous_membership_changes_are_serialized_and_both_succeed ... ok
test admin_commands_over_execute_add_remove_and_need_the_admin_token ... ok
test fourth_node_joins_as_learner_then_voter_and_data_is_identical ... ok
test merges_converge_to_the_same_sum_on_every_node ... ok
test streaming_and_cursors_follow_the_cluster_read_rules ... ok

test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.82s

     Running tests\durability.rs (target\debug\build\wisedb-server/2792b32c0be5195e\out\durability-2792b32c0be5195e.exe)

running 1 test
test request_durability_applies_to_execute_and_stream_for_that_request_only ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running tests\grpc.rs (target\debug\build\wisedb-server/df2df4dfb827af9d\out\grpc-df2df4dfb827af9d.exe)

running 8 tests
test consistency_field_is_accepted_and_hidden ... ok
test errors_are_reported_with_partial_results ... ok
test quick_transaction_within_limits_still_commits ... ok
test script_over_the_wire ... ok
test sessions_keep_transactions_across_calls_and_are_isolated ... ok
test idle_session_with_open_txn_is_expired_and_rolled_back ... ok
test many_concurrent_clients ... ok
test active_client_cannot_hold_a_transaction_open_forever ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s

     Running tests\hardening.rs (target\debug\build\wisedb-server/632658ba639a4bf1\out\hardening-632658ba639a4bf1.exe)

running 10 tests
test every_error_kind_maps_to_its_wire_code ... ok
test session_ids_are_server_made_random_and_unknown_ids_are_refused ... ok
test request_past_its_deadline_gets_timeout_code ... ok
test write_write_conflict_reports_conflict_code_end_to_end ... ok
test too_many_concurrent_requests_are_turned_away_immediately ... ok
test shutdown_lets_inflight_finish_and_turns_new_requests_away ... ok
test result_over_max_rows_is_resource_exhausted_not_truncated ... ok
test fail_stopped_node_refuses_even_eventual_reads_at_the_service ... ok
test serve_exits_with_failstop_when_the_raft_node_stops ... ok
test big_request_under_the_cap_works_and_over_it_is_refused ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s

     Running tests\memory.rs (target\debug\build\wisedb-server/8532a96c53336af1\out\memory-8532a96c53336af1.exe)

running 2 tests
test near_the_budget_new_requests_are_shed_but_open_transactions_can_finish ... ok
test txn_and_work_mem_limits_report_resource_exhausted ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.27s

     Running tests\pipeline.rs (target\debug\build\wisedb-server/d6bfa17beb2f11aa\out\pipeline-d6bfa17beb2f11aa.exe)

running 1 test
test one_execute_with_many_statements_pipelines_commits ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s

     Running tests\prepared.rs (target\debug\build\wisedb-server/c291a5a8bc016d11\out\prepared-c291a5a8bc016d11.exe)

running 5 tests
test streams_and_cursors_accept_prepared_statements ... ok
test a_prepared_statement_follows_schema_changes ... ok
test an_injection_attempt_is_stored_as_plain_text ... ok
test vector_and_bytes_params_and_the_one_shot_form ... ok
test misuse_is_reported_with_the_right_code ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

     Running tests\streaming.rs (target\debug\build\wisedb-server/90bc5f6398248cc5\out\streaming-90bc5f6398248cc5.exe)

running 11 tests
test multi_statement_script_streams_each_statement_in_order ... ok
test errors_come_as_the_last_chunk_with_a_code ... ok
test cursor_rules_named_session_one_statement_limit_and_close ... ok
test idle_cursor_expires_and_releases_the_gc_watermark ... ok
test cursor_pages_through_a_snapshot_and_closes_itself_when_done ... ok
test unary_execute_keeps_max_rows_but_streaming_has_no_row_cap ... ok
test stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once ... ok
test client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot ... ok
test stream_deadline_ends_it_with_a_timeout_error_chunk ... ok
test client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream ... ok
test slow_client_holds_the_server_scan_back_instead_of_buffering_everything ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.58s

     Running tests\tls.rs (target\debug\build\wisedb-server/a17adcd414a7338f\out\tls-a17adcd414a7338f.exe)

running 3 tests
test plaintext_client_cannot_use_a_tls_server ... ok
test client_trusting_a_different_ca_is_refused ... ok
test client_with_the_right_ca_talks_over_tls ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s

     Running unittests src\lib.rs (target\debug\build\wisedb-storage/420f625f67eb4923\out\wisedb_storage-420f625f67eb4923.exe)

running 152 tests
test batch::tests::clone_is_equal ... ok
test bloom::tests::key_hash_is_stable ... ok
test bloom::tests::disabled_filter_always_says_maybe ... ok
test bloom::tests::decode_rejects_garbage ... ok
test bloom::tests::huge_bits_per_key_is_capped ... ok
test batch::tests::ops_keep_insertion_order ... ok
test cache::tests::hit_and_miss_are_counted ... ok
test bloom::tests::encode_decode_roundtrip ... ok
test bloom::tests::tiny_filters_work ... ok
test batch::tests::new_batch_is_empty ... ok
test cache::tests::oversized_blocks_and_zero_capacity_are_not_cached ... ok
test cache::tests::reinserting_replaces_without_leaking_bytes ... ok
test cache::tests::shrinking_capacity_evicts_and_growing_restores ... ok
test bloom::tests::more_bits_means_fewer_false_positives ... ok
test clock_cache::tests::a_frequently_hit_block_survives_eviction ... ok
test clock_cache::tests::a_full_window_evicts_instead_of_dropping_the_insert ... ok
test clock_cache::tests::a_pinned_entry_is_not_evicted ... ok
test compaction::tests::picks_all_l0_and_only_overlapping_l1 ... ok
test config::tests::bad_input_is_rejected ... ok
test config::tests::empty_toml_gives_defaults ... ok
test config::tests::partial_config_keeps_other_defaults ... ok
test config::tests::out_of_range_values_are_rejected ... ok
test config::tests::every_key_can_be_set ... ok
test config::tests::loads_from_file ... ok
test db_tests::basic_operations ... ok
test bloom::tests::no_false_negatives ... ok
test bloom::tests::false_positive_rate_under_two_percent ... ok
test cache::tests::hot_key_stress_returns_right_data_within_capacity ... ok
test db_tests::db_works_as_dyn_engine ... ok
test db_tests::complete_batch_survives_reopen ... ok
test db_tests::corrupt_sstable_surfaces_an_error_not_a_missing_key ... ok
test db_tests::db_opens_from_toml_options ... ok
test db_tests::five_million_overwrites_keep_disk_bounded ... ignored, dheema: 5 million overwrites
test db_tests::compact_moves_l0_into_sorted_l1 ... ok
test db_tests::flush_counter_is_visible_as_soon_as_flush_returns ... ok
test db_tests::compaction_drops_tombstones_and_survives_reopen ... ok
test db_tests::db_works_with_block_cache_disabled ... ok
test db_tests::default_open_with_fsync_per_write_survives_reopen ... ok
test db_tests::flush_moves_data_to_an_sstable ... ok
test db_tests::half_written_batch_is_dropped_entirely ... ok
test db_tests::drop_abandons_a_throttled_compaction ... ok
test cache::tests::shrinking_under_load_ends_within_the_new_capacity ... ok
test db_tests::flush_is_not_blocked_by_a_running_compaction ... ok
test db_tests::crash_recovery_restores_all_keys ... ok
test db_tests::group_commit_shares_fsyncs_between_concurrent_writers ... ok
test db_tests::idle_db_flushes_after_max_wal_age ... ok
test db_tests::metrics_include_block_cache ... ok
test db_tests::one_million_puts_survive_restart ... ignored, dheema: 1 million puts
test db_tests::missing_sstable_fails_open ... ok
test db_tests::open_rejects_invalid_options ... ok
test db_tests::metrics_count_operations ... ok
test db_tests::open_fails_on_mid_file_corruption ... ok
test db_tests::orphan_compaction_output_is_cleaned ... ok
test db_tests::open_scan_survives_compaction ... ok
test db_tests::orphan_sstable_and_tmp_files_are_cleaned_up ... ok
test db_tests::manifest_is_rewritten_through_the_engine ... ok
test db_tests::second_open_of_same_directory_is_rejected ... ok
test db_tests::compaction_respects_the_rate_limit ... ok
test db_tests::slowdown_trigger_delays_each_write ... ok
test db_tests::stale_wal_below_min_log_is_ignored ... ok
test db_tests::many_flushes_match_a_model_before_and_after_reopen ... ok
test db_tests::torn_write_loses_only_the_last_record ... ok
test db_tests::group_commit_survives_rotation_and_reopen ... ok
test db_tests::tombstone_shadows_older_layers ... ok
test manifest::tests::broken_current_is_an_error_not_an_empty_database ... ok
test db_tests::unsafe_compaction_jobs_are_refused ... ok
test manifest::tests::decode_rejects_hostile_payloads ... ok
test manifest::tests::edit_roundtrip ... ok
test manifest::tests::mid_file_corruption_is_an_error ... ok
test manifest::tests::old_v1_manifest_is_read_and_upgraded_on_rewrite ... ok
test db_tests::repeated_reopens_accumulate_data ... ok
test manifest::tests::state_survives_reopen ... ok
test db_tests::wal_size_limit_forces_a_flush_in_both_sync_paths ... ok
test memory::tests::reservations_return_their_bytes_and_total_is_the_sum ... ok
test manifest::tests::crash_during_rewrite_leaves_a_readable_manifest ... ok
test memory::tests::work_mem_stops_past_the_limit ... ok
test memtable::tests::approx_size_grows_and_new_is_empty ... ok
test memtable::tests::cursor_walks_sorted_and_stays_finished ... ok
test memtable::tests::delete_leaves_tombstone ... ok
test memtable::tests::iter_returns_everything_sorted ... ok
test memtable::tests::concurrent_puts_from_many_threads ... ok
test memtable::tests::missing_key_is_none ... ok
test memtable::tests::overwrite_returns_last_value ... ok
test memtable::tests::put_then_get ... ok
test memtable::tests::range_is_sorted_and_end_exclusive ... ok
test merge::tests::disjoint_sources_interleave_in_order ... ok
test merge::tests::empty_inputs ... ok
test merge::tests::error_is_surfaced_and_stops_iteration ... ok
test merge::tests::error_on_first_entry ... ok
test db_tests::stop_trigger_below_compaction_trigger_does_not_deadlock ... ok
test db_tests::stop_trigger_blocks_writes_until_compaction_catches_up ... ok
test merge::tests::newest_source_wins_on_duplicate_keys ... ok
test merge::tests::single_source_passes_through ... ok
test merge::tests::tombstone_shadows_older_value_and_is_emitted ... ok
test mvcc::tests::batch_is_visible_all_at_once ... ok
test mvcc::tests::decode_rejects_malformed_input ... ok
test merge::tests::merge_equals_btreemap_model ... ok
test mvcc::tests::delete_is_a_version ... ok
test mvcc::tests::get_at_sees_the_version_as_of_read_ts ... ok
test mvcc::tests::internal_order_is_user_key_then_newest_first ... ok
test mvcc::tests::key_roundtrip ... ok
test mvcc::tests::neighbouring_keys_do_not_leak_into_each_other ... ok
test clock_cache::tests::matches_a_btreemap_model ... ok
test mvcc::tests::scan_at_shows_one_visible_version_per_key ... ok
test rate_limiter::tests::bucket_math_follows_the_rate ... ok
test rate_limiter::tests::zero_rate_and_cancel_never_block ... ok
test merge::tests::merge_is_lazy_over_sstables ... ok
test memtable::tests::matches_btreemap_model ... ok
test sstable_reader::tests::cached_table_reads_each_block_from_disk_once ... ok
test manifest::tests::torn_tail_is_dropped_at_every_cut ... ok
test sstable_reader::tests::corrupt_data_block_is_detected_only_where_it_is ... ok
test manifest::tests::rewrite_keeps_the_manifest_small ... ok
test sstable_reader::tests::corrupt_index_bloom_or_footer_fails_open ... ok
test db_tests::readers_never_see_data_vanish_during_flushes ... ok
test sstable_reader::tests::empty_table ... ok
test sstable_reader::tests::hostile_index_is_rejected_without_huge_allocation ... ok
test mvcc::tests::versions_survive_flush_compaction_and_reopen ... ok
test sstable_reader::tests::huge_values_roundtrip ... ok
test sstable_reader::tests::iter_and_range_semantics ... ok
test sstable_reader::tests::keys_outside_range_and_at_block_boundaries ... ok
test sstable_reader::tests::concurrent_reads ... ok
test sstable_reader::tests::memtable_flush_roundtrip ... ok
test sstable_reader::tests::file_size_is_sensible ... ok
test sstable_reader::tests::non_sstable_files_are_rejected ... ok
test sstable_reader::tests::single_entry_and_empty_key_and_value ... ok
test sstable_reader::tests::tombstone_is_distinct_from_missing ... ok
test sstable_reader::tests::works_without_bloom ... ok
test sstable_reader::tests::absent_keys_mostly_skip_disk_reads ... ok
test sstable_reader::tests::writer_rejects_unsorted_and_cleans_up ... ok
test wal::tests::append_then_replay_returns_records_in_order ... ok
test wal::tests::decode_reports_incomplete_and_bad_checksum ... ok
test wal::tests::encode_decode_roundtrip_for_every_type ... ok
test wal::tests::corrupt_last_record_is_treated_as_torn_tail ... ok
test db_tests::background_compaction_keeps_tables_bounded ... ok
test wal::tests::every_n_batches_file_writes_until_the_nth_append ... ok
test wal::tests::every_n_syncs_every_n_appends ... ok
test wal::tests::put_record_has_the_documented_layout ... ok
test wal::tests::mid_file_corruption_is_an_error ... ok
test wal::tests::replay_of_missing_file_is_empty ... ok
test wal::tests::every_write_and_os_decides_sync_counts ... ok
test wal::tests::unknown_type_with_valid_crc_is_corruption ... ok
test wal::tests::reopen_appends_after_existing_records ... ok
test wal::tests::torn_tail_at_every_cut_point_keeps_earlier_records ... ok
test sstable_reader::tests::open_never_panics_on_garbage ... ok
test sstable_reader::tests::matches_btreemap_model ... ok
test sstable_reader::tests::hundred_thousand_keys_random_gets ... ok
test db_tests::matches_model_across_flushes_and_reopens ... ok
test db_tests::concurrent_writers_with_tight_backpressure ... ok
test mvcc::tests::matches_versioned_model ... ok
test sstable_reader::tests::every_single_byte_flip_is_detected ... ok
test sstable_reader::tests::every_truncation_fails_cleanly ... ok
test db_tests::l0_stays_bounded_under_continuous_writes ... ok

test result: ok. 150 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 23.50s

     Running tests\api_surface.rs (target\debug\build\wisedb-storage/2d2eda65d1a5e5e6\out\api_surface-2d2eda65d1a5e5e6.exe)

running 7 tests
test batch_and_entry_shapes_are_frozen ... ok
test engine_trait_signatures_are_frozen ... ok
test compaction_traits_are_object_safe ... ok
test error_variants_are_matchable ... ok
test mvcc_signatures_are_frozen ... ok
test db_signatures_are_frozen ... ok
test option_and_stats_shapes_are_frozen ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\durability.rs (target\debug\build\wisedb-storage/c4acc7cb21314db6\out\durability-c4acc7cb21314db6.exe)

running 5 tests
test a_zero_window_is_rejected ... ok
test async_write_returns_without_fsync_and_strict_covers_it ... ok
test background_syncer_makes_async_writes_durable ... ok
test clean_shutdown_drains_the_async_buffer ... ok
test a_full_async_buffer_forces_a_sync ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s

     Running tests\logging.rs (target\debug\build\wisedb-storage/b6c2b149fde3bb8a\out\logging-b6c2b149fde3bb8a.exe)

running 1 test
test flush_compaction_and_open_are_logged ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

     Running tests\merge.rs (target\debug\build\wisedb-storage/f7115d408ae78c8c\out\merge-f7115d408ae78c8c.exe)

running 6 tests
test reads_and_scans_fold_operands_in_commit_order ... ok
test unknown_merge_format_is_an_error ... ok
test long_chains_are_materialized_at_write_time ... ok
test without_an_operator_merges_are_kept_and_reads_fail ... ok
test old_format_data_reads_unchanged_and_accepts_merges ... ok
test compaction_folds_below_the_watermark_only ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s

     Running unittests src\lib.rs (target\debug\build\wisedb-txn/0535140f618bb1a7\out\wisedb_txn-0535140f618bb1a7.exe)

running 22 tests
test pipeline::tests::prefix_waits_for_the_hole_and_survives_wraparound ... ok
test pipeline::tests::plan_is_sorted_by_shard ... ok
test tests::append_log_keys_carry_the_commit_ts ... ok
test tests::read_your_own_writes_and_commit_visibility ... ok
test tests::disjoint_writes_commit_and_delete_conflicts ... ok
test tests::read_only_and_rollback_write_nothing ... ok
test tests::conflict_history_is_pruned ... ok
test tests::second_writer_of_same_key_conflicts ... ok
test tests::multi_key_transaction_is_all_or_nothing_after_restart ... ok
test tests::stats_count_commits_conflicts_and_rollbacks ... ok
test tests::snapshot_ignores_later_commits ... ok
test tests::reserved_keys_are_rejected ... ok
test tests::txn_scan_merges_local_writes_with_snapshot ... ok
test tests::timestamps_and_data_survive_restart ... ok
test tests::torn_commit_record_loses_the_whole_transaction ... ok
test tests::concurrent_counter_has_no_lost_updates ... ok
test tests::gc_expands_range_so_versions_of_a_key_are_never_split ... ok
test tests::gc_drops_tombstones_without_resurrecting_old_versions ... ok
test tests::long_snapshot_keeps_its_versions_across_compaction ... ok
test tests::gc_reclaims_old_versions_once_snapshot_is_dropped ... ok
test tests::txn_scan_matches_model ... ok
test tests::matches_snapshot_isolation_model ... ok

test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.87s

     Running tests\api_surface.rs (target\debug\build\wisedb-txn/225d8a14d001e187\out\api_surface-225d8a14d001e187.exe)

running 2 tests
test stats_and_error_shapes_are_frozen ... ok
test txn_signatures_are_frozen ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\durability.rs (target\debug\build\wisedb-txn/d466abdfb817bbac\out\durability-d466abdfb817bbac.exe)

running 6 tests
test crash_child ... ok
test the_strictest_of_client_and_table_levels_wins ... ok
test periodic_default_skips_fsync_but_explicit_strict_does_not ... ok
test async_commit_needs_no_fsync_and_is_visible_at_once ... ok

running 1 test
test crash_child ... test async_commit_waits_for_an_earlier_strict_one ... ok
test after_a_crash_strict_survives_and_only_the_last_async_window_is_lost ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s

     Running tests\group_commit.rs (target\debug\build\wisedb-txn/b9d354d2f064f8cd\out\group_commit-b9d354d2f064f8cd.exe)

running 5 tests
test a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key ... ok
test failed_write_poisons_the_manager_and_nobody_after_it_is_acked ... ok
test later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands ... ok
test restart_after_concurrent_commits_continues_from_durable_ts ... ok
test concurrent_commits_never_expose_a_hole_and_ts_order_is_kept ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s

     Running tests\merge.rs (target\debug\build\wisedb-txn/d616ccfdf80e1e09\out\merge-d616ccfdf80e1e09.exe)

running 4 tests
test a_recorded_read_brings_the_conflict_check_back ... ok
test blind_merges_commute_and_compose_with_local_writes ... ok
test skipping_commits_append_in_ts_order ... ok
test replay_gives_the_same_value_and_hot_keys_are_counted ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.23s

     Running tests\pipeline.rs (target\debug\build\wisedb-txn/4a75d1383f8f5600\out\pipeline-4a75d1383f8f5600.exe)

running 9 tests
test dropping_a_handle_still_completes_the_commit ... ok
test pending_commit_is_visible_only_to_begin_after_and_still_conflicts ... ok
test write_failure_in_a_pipeline_stops_every_later_commit ... ok
test begin_after_waits_for_earlier_timestamps_to_be_appended ... ok
test model_16_threads_first_committer_wins_and_consistent_snapshots ... ok
test model_64_threads_first_committer_wins_and_consistent_snapshots ... ok
test pipeline_longer_than_the_window_does_not_deadlock ... ok
test thousand_pipelined_commits_from_one_client_share_fsyncs ... ok
test same_key_commit_order_equals_ts_order ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.16s

   Doc-tests wisedb_bench

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_exec

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_lang

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_model

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_raft

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_server

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_storage

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

   Doc-tests wisedb_txn

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

```
