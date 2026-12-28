# Day 65: Vamana graph aur DiskANN index

- `vamana/build.rs`: robust prune, do chakkar, medoid entry, kai threads; NSG jaisa roop usi code se (`alpha` 1, ek chakkar).
- `vamana/{make,disk}.rs`: `.dann` file (4 KB blocks, har block ka crc), PQ codes RAM mein, garam nodes ka cache, beam search. Data
  `memory` se bada ho to k-means shards aur unka jod.
- `vamana/live.rs`: `Engine::Disk`. Naye vectors RAM wale HNSW mein, deletes tombstone, bahut ho jaayein to poori file dobara (Day 62 / 64 wala
  "banao, barabari karo, badlo" raasta).
- Checkpoint file version 5, schema format 8, `IndexKind::DiskAnn` (aakhri variant). Kharab file = exact search + dobara build.
- DDL: naya placeholder `{{KW_DISKANN}}`. Asli word user chunega.
- Harness: variants `vamana` / `nsg`, `--disk <folder>` (reads, rounds, RAM; OS cache ke saath aur bina), `scripts/vecbench/diskann.ps1`.
- Tests: `vamana/tests.rs` (9), `wisedb-model/tests/ann_disk.rs` (11), exec `stats.rs`, lang DDL, harness.
- Mutation checks: 19 badlav. Pehli baar 5 bach gaye (filter, tombstone, naya graph, shard entry, snapshot install): tests kamzor
  the, sudhaare; ab saare 19 pakde jaate hain.
- Day 68 (chunked snapshot) se merge: snapshot `.dann` nahi le jaata, receiver index dobara banata hai (test hai).
- Seekha: (1) guchhon wale test data mein "sirf even ids" filter kuch saabit nahi karta, kyunki paas wale sab even the. (2) Ek run ke
  numbers ne beam 4 ko 35% tez dikhaya; 3 run mein farq gayab.
- Nahi bana: parallel reads, StreamingMerge, asli NSG (kNN graph se). Naapa nahi: 10M+, SATA, DB ke andar DiskANN ki raftaar.
- Faisla: `docs/decisions/0065-diskann-vamana.md`. Naap: `docs/vector-research.md` "Day 65".
