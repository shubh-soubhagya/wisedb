# Executor (`wisedb-exec`)

`Executor::execute(&self, &mut Session, Op) -> Result<QueryResult>`: parser ka `Op` leta hai, `ModelTxn` par chalata hai. Text, keywords, language TOML se is crate ko koi matlab nahi.

## Session aur transaction
- `Session` = ek client ka halat: khuli transaction (`Option<ModelTxn>`) aur consistency level. Executor stateless hai, kai sessions ke liye ek hi chalta hai.
- `Begin` transaction kholta hai, `Commit` / `Rollback` band karte hain. Khuli transaction mein statement fail ho to transaction khuli rehti hai (uska adha likha hissa bhi); `Rollback` user ka kaam.
- Transaction khuli nahi to **auto-commit**: nayi transaction, statement, commit. Fail par drop = rollback, kuch nahi likha.

## Applier
Commit ek `Applier` trait se hota hai. Abhi `LocalApplier` (seedha `ModelTxn::commit`). Plan ka serialized `Command` (WriteBatch) **Raft wale din (24)** aayega: tab sirf applier badlega, executor nahi.

## Planner (niyam-adharit)
| Table | Fetch/Remove/Modify ka raasta |
|---|---|
| Relational | pk par `==` -> `get_row`; indexed column par `==` -> index lookup; warna scan |
| Wide-column | **saare partition columns par `==` zaroori** (full scan nahi, error `Unsupported`) -> `scan_partition` |
| Document | `id ==` -> `get_doc`; warna `scan_docs`; filter `id`, `doc` ya top-level JSON field par |

Planner sirf "kitni rows padhni" tay karta hai: poora `Expr` hamesha candidates par dobara lagta hai.

## Expr evaluation
Int/Float aapas mein promote (f64). Null: sirf `== null` sach. Alag kism ki tulna: relational/wide mein `BadValue` error, document (schemaless) mein bas "match nahi". Anjaan column: relational/wide mein error, document mein match nahi.

## Nearest
- vector column par `hnsw` settings nahi (`CreateIndex Hnsw` nahi hua) -> exact (`vector_search`; filter ho to hybrid `PreFilter`).
- `hnsw` hai -> `vector_search_ann` (filter ho to hybrid `Auto`); `ef` = index ka `ef` ya 64.
- Filter: ek indexed `==` -> `Filter::IndexEq`; baaki koi bhi expression -> scan se matching pks (`Filter::PkIn`).

## Values ki sakhti
Insert mein: Int->Float promote, Text->Json (parse) / Bytes; anjaana ya dohra column error; diye nahi to Null (nullable ho to). Wide-column mein key columns dena zaroori, na diye hue cells hote hi nahi (wide-column mein Null cell nahi). Modify key columns nahi badal sakta.

## Jo nahi hai
Document Modify (poora doc dobara insert karo), wide-column Null cell set karna, Nearest document/wide par, CreateTable mein metric chunna (`with_default_metric`), consistency ka asar (Day 26).
