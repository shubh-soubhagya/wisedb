//! Day 57: group / aggregate / having / sort / limit / offset, teeno models par, Vec reference ke against.

use std::collections::BTreeMap;
use std::sync::Arc;

use proptest::prelude::*;
use tempfile::TempDir;
use wisedb_exec::{
    Chunk, ErrKind, ExecError, ExecLimits, Executor, QueryResult, Session, StreamOpts,
};
use wisedb_lang::{Language, Op};
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    lang: Language,
    ex: Executor,
    s: Session,
}

impl Env {
    fn new(setup: &[&str]) -> Self {
        let dir = TempDir::new().unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
        let mut env = Self {
            _dir: dir,
            lang: Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap(),
            ex: Executor::new(ModelDb::new(mgr)),
            s: Session::new(),
        };
        for text in setup {
            env.run(text);
        }
        env
    }

    fn try_run(&mut self, text: &str) -> Result<QueryResult, ExecError> {
        let op = self.lang.parse(text).unwrap();
        self.ex.execute(&mut self.s, op)
    }

    fn run(&mut self, text: &str) -> QueryResult {
        self.try_run(text)
            .unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }

    fn table(&mut self, text: &str) -> (Vec<String>, Vec<Vec<Datum>>) {
        match self.run(text) {
            QueryResult::Rows { cols, rows } => (cols, rows),
            other => panic!("{other:?}"),
        }
    }

    fn rows(&mut self, text: &str) -> Vec<Vec<Datum>> {
        self.table(text).1
    }

    fn err(&mut self, text: &str) -> ExecError {
        match self.try_run(text) {
            Ok(r) => panic!("`{text}` chal gaya: {r:?}"),
            Err(e) => e,
        }
    }

    // `EXPLAIN` ka plan.
    fn plan(&mut self, text: &str) -> String {
        match &self.rows(&format!("kw_explain {text}"))[0][0] {
            Datum::Text(t) => t.clone(),
            other => panic!("{other:?}"),
        }
    }
}

use Datum::{Float, Int, Null, Text};

fn text(s: &str) -> Datum {
    Text(s.to_string())
}

// Ek random row: group tag (null bhi), int value (null bhi).
type Row = (Option<u8>, Option<i64>);

fn rows_strategy() -> impl Strategy<Value = Vec<Row>> {
    prop::collection::vec(
        (
            prop::option::of(0u8..4),
            prop::option::weighted(0.8, -50i64..50),
        ),
        0..40,
    )
}

// Vec wala reference: tag ke hisaab se (count*, count, sum, avg, min, max). Null group sabse pehle.
fn reference(rows: &[Row], grouped: bool) -> Vec<Vec<Datum>> {
    let mut groups: BTreeMap<Option<u8>, Vec<Option<i64>>> = BTreeMap::new();
    if !grouped {
        groups.insert(None, Vec::new());
    }
    for (tag, v) in rows {
        let key = if grouped { *tag } else { None };
        groups.entry(key).or_default().push(*v);
    }
    groups
        .into_iter()
        .map(|(tag, vs)| {
            let present: Vec<i64> = vs.iter().flatten().copied().collect();
            let n = present.len();
            let sum: i64 = present.iter().sum();
            let mut row = Vec::new();
            if grouped {
                row.push(tag.map_or(Null, |t| text(&format!("t{t}"))));
            }
            row.extend([
                Int(vs.len() as i64),
                Int(n as i64),
                if n == 0 { Null } else { Int(sum) },
                if n == 0 {
                    Null
                } else {
                    Float(sum as f64 / n as f64)
                },
                present.iter().min().map_or(Null, |&m| Int(m)),
                present.iter().max().map_or(Null, |&m| Int(m)),
            ]);
            row
        })
        .collect()
}

const CALLS: &str = "f_count(kw_all), f_count(v), f_sum(v), f_avg(v), f_min(v), f_max(v)";

fn quoted(tag: Option<u8>) -> String {
    tag.map_or("kw_nil".into(), |t| format!("'t{t}'"))
}

fn number(v: Option<i64>) -> String {
    v.map_or("kw_nil".into(), |v| v.to_string())
}

// Model ke hisaab se table banao aur `rows` daalo. Lautata hai: (env, `from` ke baad wala hissa).
fn load(model: &str, rows: &[Row]) -> (Env, &'static str) {
    let (create, insert, from) = match model {
        "relational" => (
            "kw_make kw_tbl t ( id t_int, tag t_text kw_maybe, v t_int kw_maybe ) kw_key ( id )",
            "kw_put t ( id, tag, v ) kw_rows",
            "kw_from t",
        ),
        "wide" => (
            "kw_make kw_wide t ( p t_int, id t_int, tag t_text kw_maybe, v t_int kw_maybe ) kw_part ( p ) kw_clust ( id )",
            "",
            "kw_from t kw_when p == 1",
        ),
        _ => ("kw_make kw_doc t", "kw_put t ( id, doc ) kw_rows", "kw_from t"),
    };
    let mut env = Env::new(&[create]);
    for (i, &(tag, v)) in rows.iter().enumerate() {
        let row = match model {
            "relational" => format!("({i}, {}, {})", quoted(tag), number(v)),
            // wide-column mein null cell likhte hi nahi: gayab cell
            "wide" => {
                let (mut cols, mut vals) = ("p, id".to_string(), format!("1, {i}"));
                if tag.is_some() {
                    cols.push_str(", tag");
                    vals = format!("{vals}, {}", quoted(tag));
                }
                if v.is_some() {
                    cols.push_str(", v");
                    vals = format!("{vals}, {}", number(v));
                }
                env.run(&format!("kw_put t ( {cols} ) kw_rows ({vals})"));
                continue;
            }
            _ => {
                // document: null ko aadha "field hi nahi", aadha JSON null; value nested path par
                let mut fields = Vec::new();
                match tag {
                    Some(t) => fields.push(format!("\"tag\": \"t{t}\"")),
                    None if i % 2 == 0 => fields.push("\"tag\": null".into()),
                    None => {}
                }
                match v {
                    Some(v) => fields.push(format!("\"m\": {{\"v\": {v}}}")),
                    None if i % 2 == 0 => fields.push("\"m\": {\"v\": null}".into()),
                    None => {}
                }
                format!("({}, '{{{}}}')", i + 100, fields.join(","))
            }
        };
        env.run(&format!("{insert} {row}"));
    }
    (env, from)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    // Har function x (relational, wide partition, document), group ke saath aur bina.
    #[test]
    fn aggregates_match_a_vec_reference(rows in rows_strategy()) {
        for model in ["relational", "wide", "document"] {
            let (mut env, from) = load(model, &rows);
            let calls = if model == "document" {
                CALLS.replace("(v)", "(m.v)")
            } else {
                CALLS.to_string()
            };
            // wide-column mein bina kisi cell wali row hoti hi nahi
            let rows: Vec<Row> = rows
                .iter()
                .filter(|r| model != "wide" || r.0.is_some() || r.1.is_some())
                .copied()
                .collect();
            prop_assert_eq!(
                env.rows(&format!("kw_get {calls} {from}")),
                reference(&rows, false),
                "{}", model
            );
            prop_assert_eq!(
                env.rows(&format!("kw_get tag, {calls} {from} kw_group tag")),
                reference(&rows, true),
                "{}", model
            );
        }
    }

    // Top-N = poora sort, phir offset aur limit (barabar keys samet).
    #[test]
    fn top_n_equals_full_sort_then_offset_and_limit(
        rows in rows_strategy(),
        limit in 0usize..8,
        offset in 0usize..8,
        desc in any::<bool>(),
    ) {
        let (mut env, _) = load("relational", &rows);
        let dir = if desc { "kw_desc" } else { "kw_asc" };
        for q in [
            format!("kw_get id, v kw_from t kw_sort v {dir}"),
            format!("kw_get id, f_sum(v) kw_from t kw_group id kw_sort f_sum(v) {dir}"),
        ] {
            let full = env.rows(&q);
            prop_assert_eq!(full.len(), rows.len());
            // reference: (value, id) par sort, Null sabse chhota
            let mut want: Vec<(Option<i64>, i64)> = rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.1, i as i64))
                .collect();
            want.sort_by(|a, b| {
                let o = a.0.cmp(&b.0);
                if desc { o.reverse() } else { o }.then(a.1.cmp(&b.1))
            });
            let ids: Vec<Datum> = full.iter().map(|r| r[0].clone()).collect();
            prop_assert_eq!(ids, want.iter().map(|w| Int(w.1)).collect::<Vec<_>>());
            let got = env.rows(&format!("{q} kw_cap {limit} kw_skip {offset}"));
            let part: Vec<_> = full.into_iter().skip(offset).take(limit).collect();
            prop_assert_eq!(got, part, "{}", q);
        }
    }
}

#[test]
fn empty_table_counts_zero_and_other_aggregates_are_null() {
    for model in ["relational", "wide", "document"] {
        let (mut env, from) = load(model, &[]);
        assert_eq!(
            env.rows(&format!("kw_get {CALLS} {from}")),
            vec![vec![Int(0), Int(0), Null, Null, Null, Null]],
            "{model}"
        );
        assert!(env
            .rows(&format!("kw_get tag, f_count(kw_all) {from} kw_group tag"))
            .is_empty());
    }
}

fn sales() -> Env {
    let mut env = Env::new(&[
        "kw_make kw_tbl s ( id t_int, shop t_text, item t_text, amt t_int, price t_float ) kw_key ( id )",
    ]);
    env.run(
        "kw_put s ( id, shop, item, amt, price ) kw_rows \
         (1,'a','x',5,1.5), (2,'a','y',7,2.0), (3,'b','x',1,0.5), \
         (4,'b','x',2,0.5), (5,'c','y',100,9.0)",
    );
    env
}

#[test]
fn having_alias_order_and_offset() {
    let mut env = sales();
    let (cols, rows) = env.table(
        "kw_get shop, f_sum(amt) kw_as total, f_count(kw_all) kw_from s kw_group shop \
         kw_having total > 3 kw_sort total kw_desc",
    );
    assert_eq!(cols, ["shop", "total", "f_count(kw_all)"]);
    assert_eq!(
        rows,
        vec![
            vec![text("c"), Int(100), Int(1)],
            vec![text("a"), Int(12), Int(2)],
        ]
    );
    // having / order mein aisa aggregate jo projection mein nahi; `kw_and`, between
    assert_eq!(
        env.rows(
            "kw_get shop kw_from s kw_group shop \
             kw_having f_count(kw_all) == 2 kw_and f_max(price) kw_between 0 kw_and 5 \
             kw_sort f_min(amt) kw_cap 1 kw_skip 1"
        ),
        vec![vec![text("a")]]
    );
    // row filter grouping se pehle
    assert_eq!(
        env.rows("kw_get item, f_count(kw_all) kw_from s kw_when amt < 100 kw_group item"),
        vec![vec![text("x"), Int(3)], vec![text("y"), Int(1)]]
    );
    // do group keys, float sum
    assert_eq!(
        env.rows(
            "kw_get shop, item, f_sum(price) kw_from s kw_group shop, item \
             kw_sort f_sum(price), shop kw_cap 2"
        ),
        vec![
            vec![text("b"), text("x"), Float(1.0)],
            vec![text("a"), text("x"), Float(1.5)],
        ]
    );
    // bina group ke offset
    assert_eq!(
        env.rows("kw_get id kw_from s kw_skip 3"),
        vec![vec![Int(4)], vec![Int(5)]]
    );
    // alias par sort, bina group
    assert_eq!(
        env.rows("kw_get id, amt kw_as q kw_from s kw_sort q kw_cap 2"),
        vec![vec![Int(3), Int(1)], vec![Int(4), Int(2)]]
    );
}

#[test]
fn wrong_queries_are_rejected() {
    let mut env = sales();
    for q in [
        "kw_get shop, amt kw_from s kw_group shop",
        "kw_get kw_all kw_from s kw_group shop",
        "kw_get f_sum(shop) kw_from s",
        "kw_get f_count(nope) kw_from s",
        "kw_get shop kw_from s kw_group nope",
        "kw_get shop kw_from s kw_group shop kw_having nope > 1",
        "kw_get shop kw_from s kw_group shop kw_sort amt",
    ] {
        assert_eq!(env.err(q).kind(), ErrKind::Invalid, "{q}");
    }
    // star sirf count mein
    assert!(env.lang.parse("kw_get f_sum(kw_all) kw_from s").is_err());
    // wide-column: partition ke bina aggregate bhi full scan nahi
    let (mut wide, _) = load("wide", &[]);
    let e = wide.err("kw_get f_count(kw_all) kw_from t");
    assert!(matches!(e, ExecError::Unsupported(_)), "{e}");
}

// Function ka word reserved nahi: usi naam ka column chalta hai. Aggregate ke bina query purana `Fetch`.
#[test]
fn function_words_are_not_reserved_and_plain_fetch_is_unchanged() {
    let env = Env::new(&[]);
    let op = env
        .lang
        .parse("kw_get f_sum kw_from t kw_sort f_sum kw_cap 1")
        .unwrap();
    assert!(matches!(op, Op::Fetch { .. }), "{op:?}");
    let op = env.lang.parse("kw_get f_sum(f_sum) kw_from t").unwrap();
    assert!(matches!(op, Op::Aggregate(_)), "{op:?}");
}

#[test]
fn int_sum_overflow_is_an_error_but_intermediate_overflow_is_not() {
    let mut env = Env::new(&["kw_make kw_tbl n ( id t_int, v t_int ) kw_key ( id )"]);
    let max = i64::MAX;
    env.run(&format!(
        "kw_put n ( id, v ) kw_rows (1,{max}), (2,{max}), (3,-{max})"
    ));
    assert_eq!(env.rows("kw_get f_sum(v) kw_from n"), vec![vec![Int(max)]]);
    let e = env.err("kw_get f_sum(v) kw_from n kw_when id < 3");
    assert!(matches!(e, ExecError::BadValue(_)), "{e}");
}

// Schemaless: string aur number alag groups; 1 aur 1.0 ek group; sum sirf numbers ka; Null pehle.
#[test]
fn mixed_types_in_documents() {
    let mut env = Env::new(&["kw_make kw_doc d"]);
    for (id, doc) in [
        (1, r#"{"k": 1, "v": 10}"#),
        (2, r#"{"k": "1", "v": "oops"}"#),
        (3, r#"{"k": 1.0, "v": 2.5}"#),
        (4, r#"{"v": [1]}"#),
    ] {
        env.run(&format!("kw_put d ( id, doc ) kw_rows ({id}, '{doc}')"));
    }
    assert_eq!(
        env.rows("kw_get k, f_count(kw_all), f_sum(v) kw_from d kw_group k kw_sort k"),
        vec![
            vec![Null, Int(1), Null],
            vec![Int(1), Int(2), Float(12.5)],
            vec![text("1"), Int(1), Null],
        ]
    );
    assert_eq!(
        env.rows("kw_get f_min(v), f_max(v) kw_from d"),
        vec![vec![Float(2.5), text("oops")]]
    );
}

fn many(groups: usize, per: usize) -> Env {
    let mut env = Env::new(&["kw_make kw_tbl g ( id t_int, k t_int, pad t_text ) kw_key ( id )"]);
    let pad = "x".repeat(50);
    let rows: Vec<String> = (0..groups * per)
        .map(|i| format!("({i}, {}, '{pad}')", i % groups))
        .collect();
    env.run(&format!(
        "kw_put g ( id, k, pad ) kw_rows {}",
        rows.join(",")
    ));
    env
}

#[test]
fn work_mem_bounds_hash_groups_but_not_top_n_or_stream_agg() {
    let mut env = many(500, 2);
    env.s.limits = ExecLimits {
        work_mem: Some(8_000),
        ..Default::default()
    };
    let hash = "kw_get k, f_count(kw_all) kw_from g kw_group k";
    let e = env.err(hash);
    assert!(matches!(e, ExecError::WorkMemExceeded(_)), "{e}");
    // `having` sab group gira de, output khaali: tab bhi group table akeli seema mein gini jaati hai
    let e = env.err(&format!("{hash} kw_having f_count(kw_all) > 100"));
    assert!(matches!(e, ExecError::WorkMemExceeded(_)), "{e}");
    // poore sort ke liye kam, top-5 ke liye kaafi
    let e = env.err("kw_get id, pad kw_as p kw_from g kw_sort p");
    assert!(matches!(e, ExecError::WorkMemExceeded(_)), "{e}");
    let top = env.rows("kw_get id, pad kw_as p kw_from g kw_sort p, id kw_desc kw_cap 5");
    assert_eq!(top.len(), 5);
    assert_eq!(top[0][0], Int(999));
    // index order: hash table nahi, sirf maange hue groups
    env.run("kw_make kw_idx g . k");
    env.s.limits = ExecLimits::default();
    env.run("kw_analyze g");
    env.s.limits.work_mem = Some(8_000);
    let q = "kw_get id, f_count(kw_all) kw_from g kw_group id kw_cap 3";
    assert!(
        env.plan(q).starts_with("Limit(StreamAgg("),
        "{}",
        env.plan(q)
    );
    let before = env.ex.rows_scanned();
    assert_eq!(env.rows(q).len(), 3);
    // chautha row dekhte hi teesra group poora: scan wahin ruka
    assert_eq!(env.ex.rows_scanned() - before, 4);
}

#[test]
fn explain_names_the_chosen_operators() {
    let mut env = sales();
    let count = "kw_get f_count(kw_all) kw_from s";
    assert_eq!(env.plan(count), "CountKeys(SeqScan)");
    assert_eq!(
        env.rows(&format!("kw_explain {count}"))[0][1..],
        [Int(1), Int(1), Null]
    );
    for (q, plan) in [
        ("kw_get f_sum(amt) kw_from s", "Aggregate(SeqScan)"),
        (
            "kw_get shop, f_count(kw_all) kw_from s kw_group shop",
            "HashAgg(SeqScan)",
        ),
        (
            "kw_get id, f_count(kw_all) kw_from s kw_group id",
            "StreamAgg(SeqScan)",
        ),
        (
            "kw_get shop kw_from s kw_group shop kw_having f_count(kw_all) > 1 kw_sort shop kw_cap 2 kw_skip 1",
            "Offset(TopN(Having(HashAgg(SeqScan))))",
        ),
        (
            "kw_get shop, f_count(kw_all) kw_from s kw_group shop kw_sort shop",
            "Sort(HashAgg(SeqScan))",
        ),
        ("kw_get id kw_from s kw_sort amt kw_cap 2", "TopN(SeqScan)"),
        ("kw_get id kw_from s kw_sort amt", "Sort(SeqScan)"),
        (
            "kw_get id kw_from s kw_sort amt kw_cap 2 kw_skip 1",
            "Offset(Limit(TopN(SeqScan)))",
        ),
    ] {
        assert_eq!(env.plan(q), plan, "{q}");
    }
}

// Composite index ka order group key se mel khaaye to stream; nateeja hash jaisa hi.
#[test]
fn index_order_gives_streaming_aggregate_with_the_same_answer() {
    let mut env = sales();
    let q = "kw_get item, f_sum(amt) kw_from s kw_when shop == 'b' kw_group item";
    let hashed = env.rows(q);
    env.run("kw_make kw_idx s . shop , item");
    assert!(
        env.plan(q).starts_with("StreamAgg(IndexScan("),
        "{}",
        env.plan(q)
    );
    assert_eq!(env.rows(q), hashed);
    assert_eq!(hashed, vec![vec![text("x"), Int(3)]]);
}

#[test]
fn params_in_filter_having_limit_and_offset() {
    let mut env = sales();
    let prepared = env
        .lang
        .prepare(
            "kw_get shop, f_sum(amt) kw_from s kw_when amt > kw_arg kw_group shop \
             kw_having f_sum(amt) > kw_arg kw_sort shop kw_cap kw_arg kw_skip kw_arg",
        )
        .unwrap();
    let ops = env
        .lang
        .bind(&prepared, &[Int(1), Int(1), Int(1), Int(1)])
        .unwrap();
    let QueryResult::Rows { rows, .. } = env.ex.execute(&mut env.s, ops[0].clone()).unwrap() else {
        panic!("rows");
    };
    assert_eq!(rows, vec![vec![text("b"), Int(2)]]);
    assert!(env
        .lang
        .prepare("kw_get shop kw_from s kw_group kw_arg")
        .is_err());
    assert!(env
        .lang
        .prepare("kw_get shop kw_from s kw_sort kw_arg")
        .is_err());
}

// Streaming: bade group nateeje chunks mein, `max_rows` ke bina; `execute` par `max_rows` lagta hai.
#[test]
fn aggregate_results_stream_in_chunks() {
    let mut env = many(25, 1);
    let op = env
        .lang
        .parse("kw_get k, f_count(kw_all) kw_from g kw_group k")
        .unwrap();
    env.s.limits.max_rows = Some(10);
    let e = env.ex.execute(&mut env.s, op.clone()).unwrap_err();
    assert!(matches!(e, ExecError::TooManyRows(..)), "{e}");
    let mut chunks = Vec::new();
    let opts = StreamOpts {
        chunk_rows: 10,
        chunk_bytes: 1 << 20,
    };
    env.ex
        .execute_stream(&mut env.s, op, opts, &mut |c| {
            let Chunk::Rows { cols, rows, last } = c else {
                panic!("rows chunk");
            };
            chunks.push((cols.is_some(), rows.len(), last));
            true
        })
        .unwrap();
    assert_eq!(
        chunks,
        vec![(true, 10, false), (false, 10, false), (false, 5, true)]
    );
    assert_eq!(env.s.limits.max_rows, Some(10));
}

// Instagram example: har topic mein post count, aur likes ke hisaab se top creators.
#[test]
fn instagram_analytics_example() {
    let mut env = Env::new(&["kw_make kw_doc posts"]);
    for i in 0..60i64 {
        let topic = ["food", "travel", "tech"][(i % 3) as usize];
        let user = i % 12;
        env.run(&format!(
            "kw_put posts ( id, doc ) kw_rows ({i}, '{{\"topic\": \"{topic}\", \"user\": {user}, \"stats\": {{\"likes\": {}}}}}')",
            user * 10
        ));
    }
    assert_eq!(
        env.rows("kw_get topic, f_count(kw_all) kw_from posts kw_group topic"),
        vec![
            vec![text("food"), Int(20)],
            vec![text("tech"), Int(20)],
            vec![text("travel"), Int(20)],
        ]
    );
    let top = env.rows(
        "kw_get user, f_sum(stats.likes) kw_as likes kw_from posts kw_group user \
         kw_sort likes kw_desc kw_cap 10",
    );
    assert_eq!(top.len(), 10);
    assert_eq!(top[0], vec![Int(11), Int(550)]);
    assert_eq!(top[9], vec![Int(2), Int(100)]);
}
