# 0048: Aggregation pipeline (Day 57)

## Context
"Har topic mein kitne posts", "top 10 creators" jaise sawaal ke liye app ko saara data kheenchna padta tha.

## Statement
Ek hi statement, stages optional aur isi order mein:

```
{{KW_FETCH}} <terms> {{KW_FROM}} t [ {{KW_FILTER}} expr ] [ {{KW_GROUP_BY}} paths ] [ {{KW_HAVING}} expr ]
             [ {{KW_ORDER_BY}} term [{{KW_ASC}}|{{KW_DESC}}], ... ] [ {{KW_LIMIT}} n ] [ {{KW_OFFSET}} n ]
```

`term` = path, ya `{{FN_COUNT}}({{STAR}} | path)`, `{{FN_SUM}}/{{FN_AVG}}/{{FN_MIN}}/{{FN_MAX}}(path)`; projection mein
`{{KW_AS}} naam` se alias. Function words `[functions]` section se aate hain aur **reserved nahi** (sirf `(` se pehle
function), to usi naam ka column chalta hai.

Instagram (collection `posts`):

```
{{KW_FETCH}} topic, {{FN_COUNT}}({{STAR}}) {{KW_FROM}} posts {{KW_GROUP_BY}} topic
{{KW_FETCH}} user, {{FN_SUM}}(stats.likes) {{KW_AS}} likes {{KW_FROM}} posts {{KW_GROUP_BY}} user
    {{KW_ORDER_BY}} likes {{KW_DESC}} {{KW_LIMIT}} 10
```

## Faisle
1. **Naya `Op::Aggregate(AggQuery)` (enum ke aakhir mein), `Op::Fetch` mein naye fields nahi.** Saada fetch wahi `Op` banata
   hai jo pehle: planner, cursor, streaming aur Raft log encoding bina badle. Aggregate, alias, group, having ya offset
   hone par hi naya op. Read hai, Raft log mein nahi jaata.
2. **Null / missing:** dono Null. `sum/avg/min/max` aur `count(path)` unhe chhodte hain; `count(*)` ginta hai. Group key
   mein Null aur missing ek group. Khaali input (bina group): count 0, baaki Null; group ke saath koi row nahi.
3. **Sort order:** Null sabse chhota (`asc` mein pehle, `desc` mein aakhir), index order jaisa. Int / Float ek number line
   par; phir type ke hisaab se. Barabar keys mein aane ka order (stable), to top-n = poora sort + limit.
4. **Types:** `sum` int = int (sirf aakhri total `i64` se bahar ho to error, beech ka overflow nahi), float mila to float;
   `avg` hamesha float. JSON ke andar non-number `sum/avg` mein ignore; relational / wide column ka type galat ho to error.
   `min/max` JSON object / array / vector chhodte hain.
5. **Group keys:** `1` aur `1.0` ek group (filter `==` jaisa); `1` aur `"1"` alag.
6. **Operators:** group key pehle se order mein aa rahi ho (planner ka chuna rasta) to `StreamAgg`, warna `HashAgg`
   (andar ordered map, to nateeja deterministic). Float group column par stream nahi (`-0.0`/`0.0` index mein alag jagah).
   `order by + limit` = `TopN`. Bina order ke `limit` poori hote hi scan rukta hai.
7. **`count(*)` bina filter / group:** sirf keys gino (`CountKeys`), values decode nahi. Stats ka andaaza kabhi nahi.
8. **Memory:** groups aur output rows `work_mem` mein; paar ho to `WorkMemExceeded` (disk spill baad mein).
9. **Partial / Final:** har call ka `State` (`update`, `merge`, `finish`); avg = sum + count. Ek node par bhi
   `Final(Partial(x))`. Sharding (Day 70-74) mein har range partial banayegi, coordinator group key par `merge` karega;
   `having / order / limit` sirf coordinator par.
10. **Streaming:** nateeja pehle banta hai (`work_mem` se bandha), phir chunks mein; `execute` par `max_rows` lagta hai.
11. **`EXPLAIN`:** andar se bahar, jaise `TopN(Having(HashAgg(SeqScan)))`. Saade fetch mein sort + limit ab `TopN(..)`.

## Seemayein
- `count(distinct)` nahi; disk spill nahi; aggregate par cursor nahi; `{{KW_NEAREST}}` ke results par group nahi.
- Index sirf group order ke liye nahi chuna jaata (har row ka random lookup): stream tab jab pk order ho ya index filter
  ke liye pehle se chuna gaya ho.
- Grouped query ka `estimated_rows` Null (group NDV ka andaaza nahi).
- Aggregate ke andar expression (`sum(a * b)`) nahi; `having` mein `exists / contains` nahi.
