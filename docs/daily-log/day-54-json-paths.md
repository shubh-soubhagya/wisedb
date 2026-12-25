# Day 54: nested JSON paths, contains, nested projection, partial update

## Bana
- `wisedb-model`: `JsonPath` / `PathSeg`, `slot_mut`, `json_depth`.
- `wisedb-lang`: path parser (filter, projection, set), `contains` / `exists`, `Op::Update`.
- `wisedb-exec`: path filter (JSON borrow hota hai, copy nahi), path projection, partial update.
- `wisedb-server`: `Op::Update` cluster mein write (Raft).
- Benchmark: `cargo run --release -p wisedb-bench --bin bench_json` (numbers abhi record nahi).

## Naye placeholders (`lang/wisedb.lang.toml`)
`{{PATH_SEP}}`, `{{OP_CONTAINS}}`, `{{OP_EXISTS}}`. Push = pehle wala `{{KW_SET_APPEND}}`.

## Example (dummy words, `lang/test.lang.toml`)
Instagram settings collection:

```
kw_make kw_doc settings;
kw_put settings ( id, doc ) kw_rows (101, '{"privacy":{"private":true},"notify":{"channels":["push","email"]}}');
kw_get id, notify.channels[0] kw_from settings kw_when privacy.private == kw_yes kw_and notify.channels kw_has 'email';
kw_chg settings kw_set notify.channels kw_push 'sms', privacy.private == kw_no kw_when id == 101;
```

## Day 53
Pk prefix scan aur unique index Day 52 mein ho chuke (`Plan::PkRange`, `{{KW_UNIQUE}}`, concurrent duplicate test).
Sirf EXPLAIN mein "PkPrefix" dikhana bacha hai, wo Day 56 ka hissa hai.

Faisle: `docs/decisions/0044-json-paths.md`.
