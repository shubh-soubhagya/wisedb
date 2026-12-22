# Day 39: Commit pipeline

**Kya bana:**
- Conflict table 64 shards mein; `commit_ts` shard locks ke andar atomic se.
- Ring-buffer durable prefix + atomic `last_committed`.
- `Txn::commit_async() -> CommitHandle`, `TxnManager::begin_after`, `commit_metrics()`.
- Storage: `write_batch_deferred` / `wait_durable` (fsync ka intezaar alag).
- `Executor::execute_script`: ek `Execute` ke kai statements/txns kam fsync mein.
- Benchmark: `cargo run --release -p wisedb-server --example bench_pipeline` (Day 39 se pehle wale code par bhi chalta hai). Numbers docs/benchmark.md mein baad mein.

**Raaste mein pakde bug:**
- `commit_async` ke baad watermark purana reh jaata tha (GC test fail): durable hone ke baad watermark dobara publish.
- `wait` poison pehle dekhta tha, to fail hue ts se chhota, sahi likha commit bhi error paata tha: ab pehle drive, phir poison.

**Seekha:** "durable" aur "applied" do alag prefix hain. Pipeline ka apna snapshot `applied` par tikta hai, doosron ko `durable` hi dikhta hai.

Faisle aur proof: `docs/decisions/0033-commit-pipeline.md`.
