# Day 19: HNSW ko storage se jodna + 100k checkpoint

**Goal:** graph storage ke vectors se bane, commit ke baad update ho, search snapshot par sahi ho; plan ka 100k checkpoint.

**Banaya:** `ann.rs` (`ModelDb`, `ModelTxn`, `AnnIndex`), `wisedb-storage` ko `wisedb-model` ki normal dependency banaya (`Ts`), `distance()` ko f32 8-lane kiya, `tests/ann.rs` (5 tests + 2 ignored checkpoint), `tuning_recall_vs_ef_m_and_data` (ignored) in `tests/hnsw.rs`, unit test `older_op_cannot_overwrite_newer`.

**Tests:** ANN = exact (recall >= 0.9) aur restart ke baad rebuild; rollback / snapshot / apni insert-delete; update aur Null; galat arguments; 4 threads writers + searchers ke baad har row khud ko dhoondhe aur graph = storage.

**Checkpoint (release, 100k x 128d):** clustered ef=64 recall@10 **0.970**, ANN 1.6 ms vs exact 272 ms. Uniform-random worst case ef=512: recall 0.82, 12 ms.

**Pehla run fail hua (0.32):** uniform-random data + f64 distance (build 386 s). Karan: uniform high-d data HNSW ka sabse mushkil case hai; `M=16, ef=64` kam padta hai. Tuning experiment (20k) ne `ef`/`M`/data ka asar dikhaya (docs/concepts/hnsw.md). Dekho decision 0017 #6.

**Agle din (20):** hybrid query: filter + vector (pre-filter exact vs filtered HNSW), ek snapshot par.
