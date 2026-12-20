# Day 21: Pluggable command layer

**Goal:** language ko data banao: `Op` (fixed), language TOML (tumhari), generic parser. Koi keyword hard-code nahi.

**Banaya:** naya crate `wisedb-lang`: `op.rs`, `lexer.rs`, `pattern.rs`, `language.rs`, `parser.rs`, `error.rs`. `lang/wisedb.lang.toml` (khaali template, tumhare bharne ke liye), `lang/test.lang.toml` (dummy words).

**Tests (`tests/lang.rs`, 12):** har Op type parse (14 ops + model/index variants); expression precedence/parens/not; scripts, comments, kai statements; errors mein line/column + "kya chahiye tha"; parse-time checks (row ki lambai, negative number, vector dim); unfilled template fail + poori list; galat language files (zaroori slot gayab, galat kism, dohra slot, anjaana op, bracket); ambiguous patterns; **bilkul alag language** (multi-word, symbols, Devanagari, case-sensitive, newline end) bina code badle; proptest: Expr print->parse roundtrip (500 cases), arbitrary text aur token-soup par panic nahi.

**Mutation:** `not` ka handling band kiya -> 3 tests fail.

**Test galtiyan (meri):** do error-position expectations andaze se likhi thi (1,38) aur (3,15); sahi (1,37) aur (3,14) gin kar nikale. Ek `|| true` wala nikamma assertion bhi hataya (ab "dohra slot" sach mein check hota hai).

**Tumhara kaam:** `lang/wisedb.lang.toml` mein har `{{...}}` apne words se bharo. Jab tak koi bacha hai, load error list dikhayega.

**Agle din (22):** `wisedb-exec`: `Executor::execute(session, op)`: Op -> `ModelTxn` / `ModelStore`; auto-commit jab session mein txn nahi; Begin/Commit/Rollback; writes ek `Command` banayein (LocalApplier abhi seedha apply kare, Raft baad mein).
