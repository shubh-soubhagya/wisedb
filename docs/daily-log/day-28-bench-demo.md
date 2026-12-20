# Day 28: Benchmark + demo

**Banaya:** naya crate `wisedb-bench`: `bench` binary (8 scenarios), `demo` binary (articles: relational + secondary index + document + vector HNSW + hybrid + kv + transaction commit/rollback), saanjha `Db` helper, 1 smoke test. Numbers: `docs/benchmark.md`.

**Galti pakdi:** pehle bench ne "HNSW build 0.1 s" aur HNSW p99 = 4 s dikhaya. Asal mein graph pehli query par banta hai (4.4 s) aur `make ann` statement sirf index register karta hai. Ab pehli query alag naapi jaati hai.

**Dusri galti pakdi (Day 29):** hybrid query ko maine "prefilter decode ka kharch" kaha tha, par asal wajah bench mein `cat` par index na hona tha (filter poori table scan karta hai). Bench ab dono naapta hai: bina index 31 ms, index ke saath 9.5 ms. Aage ka kaam: bina index wale filter ka scan sasta karna (sirf filter column decode).

**Demo/bench test language ke dummy words use karte hain** (aapki language khaali template hai).

**Agle din (29-30):** buffer, docs, cleanup.
