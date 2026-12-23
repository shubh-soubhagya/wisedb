# Day 46: time-based checkpoint, alag compaction thread, L0 stall control

Faisle: [0035](../decisions/0035-compaction-thread.md).

## Kya bana
- `wisedb-flush` sirf flush; `wisedb-compact-N` threads compaction. Lambi compaction ab flush ko nahi rokti.
- Checkpoint: `max_wal_age_secs` (300) aur `max_wal_bytes` (64 MiB).
- L0 slowdown (12) aur stop (20) triggers; `Db::metrics()` mein `write_slowdowns`, `write_stops`, `stall_micros`.
- Compaction rate limiter (token bucket) aur `CompactionPicker` hook (Day 47-50 ke liye).
- Manifest rewrite (`CURRENT` + `MANIFEST-N`, format v2; v1 padha jaata hai).
- Server flags: `--max-wal-age-secs`, `--max-wal-bytes`, `--compaction-threads`, `--l0-compaction-trigger`, `--l0-slowdown-trigger`, `--l0-stop-trigger`, `--compaction-rate-mb`, `--max-manifest-mb`.

## Mutation checks (har ek lagaya, file badalne ki tasdeeq, test fail, wapas)
1. time checkpoint band -> `idle_db_flushes_after_max_wal_age`
2. WAL size limit band -> `wal_size_limit_forces_a_flush_in_both_sync_paths`
3. group commit bytes na ginna -> wahi test
4. compaction wapas flusher par -> `flush_is_not_blocked_by_a_running_compaction`
5. slowdown band -> `slowdown_trigger_delays_each_write`
6. stop band -> `stop_trigger_blocks_writes_until_compaction_catches_up`
7. stop ko compaction trigger se upar na rakhna -> `stop_trigger_below_compaction_trigger_does_not_deadlock`
8. limiter na lagana -> `compaction_respects_the_rate_limit`
9. bucket ka burst cap hata -> `bucket_math_follows_the_rate`
10. drop par limiter cancel na ho -> `drop_abandons_a_throttled_compaction`
11. manifest kabhi rewrite na ho -> 3 manifest tests
12. legacy stub na likhna -> `old_v1_manifest_is_read_and_upgraded_on_rewrite`
13. naya manifest poora hone se pehle `CURRENT` badalna -> `crash_during_rewrite_leaves_a_readable_manifest`
14. version header zaroori na ho -> `broken_current_is_an_error_not_an_empty_database`
15. snapshot mein `min_log` na likhna -> `old_v1_manifest_...`
16. L0 "sabse purane" check hata -> `unsafe_compaction_jobs_are_refused`
17. L1 overlap check hata -> wahi test
18. server flag ignore -> `every_flag_maps_to_its_option`

Pehli baar mein 10, 12, 16 **bach gaye** the: test kamzor the (chhote chunks mein merge loop ka shutdown check hi kaafi tha; stub wali assertion appended edit ki wajah se pass hoti thi; galat job ko L1 check pehle pakad leta tha). Teeno tests sudhaare, phir teeno mutant pakde gaye.

## Badle hue purane tests
- `compaction_is_not_starved_by_continuous_writes` -> `l0_stays_bounded_under_continuous_writes`: compaction async hai, seema ab `stop_trigger + max_immutables`.
- `many_flushes_match_a_model...`: compaction ka poll; `readers_never_see_data_vanish...`: flush count se jaanch.
- `api_surface.rs`: naye fields.

## Benchmark
`cargo run --release -p wisedb-bench --bin bench_compaction -- 1000000`
Numbers yahan record nahi kiye (machine loaded thi); baad mein chalane hain.

## Baaki
- `compaction_threads > 1` se abhi parallel compaction nahi hoti.
- Metrics ka server endpoint nahi.
