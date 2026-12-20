# 0020: Executor

1. **Executor stateless, `Session` mein halat**: ek executor kai clients ke liye.
2. **Auto-commit jab txn nahi**; khuli txn mein fail par txn khuli (user `Rollback` kare). Chup-chaap rollback karne se user ko apni likhi cheez ghayab dikhti.
3. **`Applier` trait** commit ke liye; `LocalApplier` abhi. Plan ka serialized `Command` Raft (Day 24) tak taala: ab banate to bina consumer ka code hota.
4. **Planner sirf padhne ka raasta chunta hai**, poora `Expr` hamesha dobara lagta hai: planner galat bhi ho to nateeje galat nahi.
5. **Wide-column full scan nahi**: partition key par `==` zaroori (Cassandra jaisa), warna `Unsupported`.
6. **Strict types relational/wide mein, lenient document mein**: schema hai to type mismatch bug hai; schemaless mein field kisi doc mein alag type ka ho sakta hai.
7. **`Nearest`: ANN sirf tab jab `CreateIndex Hnsw` hua**; warna exact. Filter par hybrid; index na ho to `PreFilter`.
8. **Vector metric executor ka option** (default Cosine), kyunki `CreateTable` op mein metric nahi hai; command language ka hissa tab banega jab user chahe.
9. **Document insert = `(id, doc)` do columns**, doc JSON text.
10. **Raw KV alag key space (`0x10`)** table data se takrata nahi.
