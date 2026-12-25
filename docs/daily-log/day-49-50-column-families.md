# Day 49-50: Column families + har table ki compaction strategy

Faisla: [0043](../decisions/0043-column-families.md).

## Kya bana
- Column family: apna MemTable, immutables, levels aur compaction; WAL sabka ek, batch atomic.
- Key prefix -> family routing (`family.rs`), manifest v4, per-family log number.
- `SizeTieredPicker`, `TimeWindowPicker` (`LeveledPicker` ke saath, usi `CompactionPicker` trait par).
- Scheduler: saari families mein sabse bada score; alag families ki compaction saath chal sakti hai.
- DDL option: create table / wide table / collection par `{{KW_COMPACTION}}` aur `{{KW_WINDOW}}`.
- `Db::declare_family`, `Db::extend_family`, `Db::family_stats` (write amp, space amp, pending bytes).
- `DbOptions::twcs_window_secs`, server flag `--twcs-window`.
- Benchmark `bench_families` (abhi chalaya nahi, numbers record nahi kiye).

## Kya seekha
- Shared WAL mein "kis family ka data kis WAL tak SSTable mein hai" alag yaad rakhna padta hai: sirf global `min_log`
  se replay flush ho chuka data dobara daal deta.
- Size-tiered bina cell timestamp ke sirf pados wale runs merge kar sakta hai.
- "Bottommost" universal compaction mein "neeche ki level" nahi, "purane runs" hai.
