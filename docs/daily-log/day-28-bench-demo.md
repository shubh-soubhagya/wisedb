# Day 28: Benchmark + demo

**Banaya:** naya crate `wisedb-bench`: `bench` binary (8 scenarios), `demo` binary (articles: relational + secondary index + document + vector HNSW + hybrid + kv + transaction commit/rollback), saanjha `Db` helper, 1 smoke test. Numbers: `docs/benchmark.md`.

**Galti pakdi:** pehle bench ne "HNSW build 0.1 s" aur HNSW p99 = 4 s dikhaya. Asal mein graph pehli query par banta hai (4.4 s) aur `make ann` statement sirf index register karta hai. Ab pehli query alag naapi jaati hai.

**Dikhi kamzori (theek nahi ki):** hybrid query (30 ms) exact (15 ms) se dheemi 10% filter par. Aage ka kaam: prefilter ki decode cost kam karna ya filter selectivity se planner.

**Demo/bench test language ke dummy words use karte hain** (aapki language khaali template hai).

**Agle din (29-30):** buffer, docs, cleanup.
