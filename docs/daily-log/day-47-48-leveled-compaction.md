# Day 47-48: Leveled compaction (L1..L6)

Faisla: [0041](../decisions/0041-leveled-compaction.md).

## Kya bana
- `LeveledPicker`: score-based level choice, round-robin file, L(n+1) overlap, logical-key closure.
- Executor: kisi bhi level se job, job ki jaanch, bottommost check, grandparent split, trivial move.
- `MvccGc` aur default `process_leveled`: tombstone / merge operand sirf bottommost par hatte hain.
- Read path: har level mein ek file (`get`), lazy level iterator (`scan`).
- Manifest v3 (compact pointers, move), sirf data L2+ pahunchne par.
- Server flags `--max-levels`, `--l1-bytes`, `--level-multiplier`.
- Benchmark `bench_compaction`: write/space/read amplification, leveled vs purana do-level.

## Kya seekha
- MVCC mein "ek key" storage ki ek key nahi hoti: compaction ka unit user key hona chahiye, warna naya version purane
  se neeche pahunch jaata hai.
- "Bottom par hi drop" sirf tombstone ka niyam nahi: merge operand aur filter se hataayi entry par bhi wahi lagta hai.
- Pehle ek hi L1 tha, isliye `GcSession` bina soche tombstone aur bina base ke operand gira sakta tha; levels aate hi ye
  data wapas "zinda" karne wala bug ban jaata.

## Chalane ke liye
```
cargo test -p wisedb-storage leveled
cargo run --release -p wisedb-bench --bin bench_compaction -- 20000000   # ~2 GB
```
