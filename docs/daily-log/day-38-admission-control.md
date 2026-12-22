# Day 38: admission control v2

- `gate.rs`: do lanes, bounded queue, BUSY, `GateStats`. Flags: `--max-inflight-reads/-writes`, `--max-queued`, `--queue-timeout-ms`. Blocking pool bandha.
- Proto: `BUSY = 10`. CLI: backoff.
- Tests: `wisedb-server/tests/admission.rs` (6), CLI `busy_backoff_uses_the_server_hint`.
- Mutations (har ek APPLIED aur test fail): queue unbounded; queue jagah leak; ek hi lane; class hamesha write; BUSY code metadata hata; CLI har error par retry.
- Behaviour badla: default concurrency 256 -> cores x 4; bade burst par BUSY mil sakta hai.
- Benchmark: `docs/benchmark.md`. Decision: [0032](../decisions/0032-admission-control-v2.md).
