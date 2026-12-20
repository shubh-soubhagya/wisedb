# Pluggable command layer (language = data, code nahi)

Command words **aap** tay karte ho. Isliye code mein koi keyword nahi: language ek TOML file hai.

## Teen hisse
1. **`Op` enum** (`op.rs`): database *kya* kar sakta hai (fixed). `Fetch`, `Remove`, `Nearest` sirf Rust ke andar ke naam hain, user ko kabhi nahi dikhte.
2. **Language file** (`lang/wisedb.lang.toml`): user *kaise* likhega. Abhi **template** hai, har `{{...}}` aap bharoge.
3. **Generic parser** (`parser.rs`): file ke patterns se text -> `Op`.

## Language file ke sections
- `[meta]`: `name`, `case_sensitive`, `statement_end` (`";"` ya `"\n"` newline), optional `comment`, optional `star`.
- `[operators]`: `eq lt gt and or not` (word ya symbol, multi-word bhi).
- `[literals]`: `true false null` ke words.
- `[types]`: `int float text bool bytes json vector nullable` ke words. Vector aise: `naam <vector-word> ( 128 )`.
- `[commands.<naam>]`: `op = "..."`, `pattern = "..."`, aur zarurat par `model` (CreateTable: `relational`/`wide_column`/`document`), `index` (CreateIndex: `secondary`/`hnsw`), `levels` (SetConsistency).

## Pattern ka grammar
| Piece | Matlab |
|---|---|
| `<naam:kind>` | slot, parser yahan value pakadta hai |
| `[ ... ]` | optional hissa |
| baaki | literal word/symbol; multi-word keyword = alag pieces |

Slot kinds: `ident`, `ident_list`, `literal`, `row_list`, `coldefs`, `expr`, `vector`, `int`, `projection`, `assignments`, `level`.
(Plan ki `literal_list` kind nahi banai: koi Op use hi nahi karta. `projection`, `assignments`, `level` plan mein alag naamon se the; yahan explicit hain.)

Har Op ke zaroori slots fixed hain (`OpKind::spec`): load time par check hota hai ("command `fetch`: zaroori slot `table` pattern mein nahi"). Optional `[ ]` ke andar ka slot "zaroori" nahi ginta.

## Parser kaise kaam karta hai
- **Lexer** (`lexer.rs`): Word (kisi bhi script ke akshar/digit/`_`), Str, Int, Float, Sym, Newline. Language ke jo strings alphanumeric nahi (`==`, `>>>`, `**`) wo symbols: **longest match**. Fixed punctuation sirf `( ) , . [ ]`. `-` ke baad digit = negative number (jab tak lamba symbol na ban jaye, jaise `->`).
- **Match**: har command pattern statement par try; poora match = jeet. Ek se zyada = `Ambiguous` error (patterns takrate hain). Koi nahi = us jagah ka error jahan tak sabse door pahunche, "X chahiye tha, Y mila", line/column ke saath.
- **Optional + commit**: `[ keyword <slot> ]` mein keyword mil gaya to baaki hissa hona hi chahiye (warna chup-chaap skip nahi, error). Isse `... limit` bina number ke "poora number chahiye" deta hai, "statement ka ant" nahi.
- **Reserved words**: language ka koi bhi word table/column ka naam nahi ban sakta (`ident` use reject karta hai).
- **Expr**: `not` > `and` > `or`, left-associative, `( )` se badalta hai. `col <op> literal`.
- **Statement ka ant**: `statement_end` token; khaali statements chhod diye jaate hain. `parse` = ek statement, `parse_script` = kai.

## Template ka validate()
Koi `{{...}}` bacha ho to `Language::from_toml` `UnfilledTemplate([...])` deta hai, **saare** baaki placeholders ki list ke saath (ek-ek karke nahi). Server startup par yahi error dikhega.

## Tests
`lang/test.lang.toml` mein dummy words (`kw_*`): tests isi se, taaki aapki asli language badalne par na tootein. Ek bilkul alag style ki language (multi-word, symbols, Devanagari, case-sensitive, newline end) inline test mein: code badle bina chalti hai.

## Seema
- Expression sirf `col <op> literal` (column-vs-column, arithmetic nahi).
- Literals: number, string, true/false/null. Bytes/json literal nahi (PutKv key/value string).
- Values ka type-check (column type vs literal) executor (Day 22) ka kaam.
