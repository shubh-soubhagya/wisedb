//! Day 54: nested JSON path filter, contains, exists, projection aur partial update: text -> parse -> execute.

use std::sync::Arc;
use std::time::{Duration, Instant};

use proptest::prelude::*;
use serde_json::{json, Value};
use tempfile::TempDir;
use wisedb_exec::{ErrKind, ExecError, Executor, QueryResult, Session};
use wisedb_lang::{CmpOp, Expr, Language, Op, PathAssign, Projection};
use wisedb_model::{Datum, JsonPath, MergeKind, ModelDb, PathSeg};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    mgr: Arc<TxnManager>,
    lang: Language,
    ex: Executor,
}

impl Env {
    fn new(setup: &[&str]) -> Self {
        let dir = TempDir::new().unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
        mgr.set_lock_wait(Duration::from_secs(30));
        let env = Self {
            _dir: dir,
            lang: Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap(),
            ex: Executor::new(ModelDb::new(Arc::clone(&mgr))),
            mgr,
        };
        for text in setup {
            env.auto(text);
        }
        env
    }

    fn run(&self, s: &mut Session, text: &str) -> Result<QueryResult, ExecError> {
        self.ex.execute(s, self.lang.parse(text).unwrap())
    }

    fn auto(&self, text: &str) -> QueryResult {
        self.run(&mut Session::new(), text)
            .unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }

    fn fails(&self, text: &str) -> ExecError {
        match self.run(&mut Session::new(), text) {
            Ok(r) => panic!("`{text}` fail hona tha: {r:?}"),
            Err(e) => e,
        }
    }

    fn rows(&self, text: &str) -> Vec<Vec<Datum>> {
        match self.auto(text) {
            QueryResult::Rows { rows, .. } => rows,
            other => panic!("{other:?}"),
        }
    }

    // `id` column ke Int values.
    fn ids(&self, table: &str, cond: &str) -> Vec<i64> {
        self.rows(&format!("kw_get id kw_from {table} kw_when {cond}"))
            .iter()
            .map(|r| match r[0] {
                Datum::Int(i) => i,
                ref other => panic!("{other:?}"),
            })
            .collect()
    }

    fn put_doc(&self, table: &str, id: i64, doc: &Value) {
        let op = Op::Insert {
            ttl: None,
            table: table.into(),
            cols: vec!["id".into(), "doc".into()],
            rows: vec![vec![Datum::Int(id), Datum::Json(doc.clone())]],
        };
        self.ex.execute(&mut Session::new(), op).unwrap();
    }

    fn doc(&self, table: &str, id: i64) -> Value {
        match &self.rows(&format!("kw_get doc kw_from {table} kw_when id == {id}"))[0][0] {
            Datum::Json(v) => v.clone(),
            other => panic!("{other:?}"),
        }
    }
}

fn people() -> Env {
    let env = Env::new(&["kw_make kw_doc u"]);
    env.put_doc(
        "u",
        1,
        &json!({"address": {"city": "Pune", "pin": 411001}, "tags": ["ai", 7, true], "n": 5}),
    );
    env.put_doc(
        "u",
        2,
        &json!({"address": {"city": "Delhi", "pin": "110001"}, "tags": [], "nick": null}),
    );
    env.put_doc("u", 3, &json!({"address": "unknown", "tags": "ai"}));
    env
}

#[test]
fn nested_filters_match_missing_and_mismatched_paths_as_false() {
    let e = people();
    assert_eq!(e.ids("u", "address.city == 'Pune'"), [1]);
    assert_eq!(e.ids("u", "address.city < 'Pune'"), [2]);
    // pin ek doc mein number, doosre mein string: alag kism = match nahi, error nahi
    assert_eq!(e.ids("u", "address.pin > 100"), [1]);
    assert_eq!(e.ids("u", "address.pin == '110001'"), [2]);
    assert_eq!(e.ids("u", "address.pin kw_between 1 kw_and 999999"), [1]);
    assert_eq!(e.ids("u", "tags[0] == 'ai'"), [1]);
    assert_eq!(e.ids("u", "tags[9] == 'ai'"), [] as [i64; 0]);
    assert_eq!(e.ids("u", "kw_not address.city == 'Pune'"), [2, 3]);
    assert_eq!(e.ids("u", "address.city kw_present"), [1, 2]);
    assert_eq!(e.ids("u", "nick kw_present"), [2]);
    assert_eq!(e.ids("u", "doc.address.city == 'Delhi'"), [2]);
    // contains: array mein scalar; non-array par kabhi nahi
    assert_eq!(e.ids("u", "tags kw_has 'ai'"), [1]);
    assert_eq!(e.ids("u", "tags kw_has 7"), [1]);
    assert_eq!(e.ids("u", "tags kw_has kw_yes"), [1]);
    assert_eq!(e.ids("u", "tags kw_has '7'"), [] as [i64; 0]);
    assert_eq!(e.ids("u", "address kw_has 'unknown'"), [] as [i64; 0]);
}

#[test]
fn nested_projection_names_the_full_path() {
    let e = people();
    match e.auto("kw_get id, address.city, tags[1] kw_from u kw_when id == 1") {
        QueryResult::Rows { cols, rows } => {
            assert_eq!(cols, ["id", "address.city", "tags[1]"]);
            assert_eq!(
                rows,
                vec![vec![
                    Datum::Int(1),
                    Datum::Text("Pune".into()),
                    Datum::Int(7)
                ]]
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        e.rows("kw_get address.city kw_from u kw_when id == 3"),
        vec![vec![Datum::Null]]
    );
}

#[test]
fn partial_update_changes_only_the_path() {
    let e = people();
    assert_eq!(
        e.auto("kw_chg u kw_set address.city == 'Mumbai', tags kw_push 'db' kw_when id == 1"),
        QueryResult::Affected(1)
    );
    assert_eq!(
        e.doc("u", 1),
        json!({"address": {"city": "Mumbai", "pin": 411001}, "tags": ["ai", 7, true, "db"], "n": 5})
    );
    // push set jaisa hai: dobara nahi judta
    e.auto("kw_chg u kw_set tags kw_push 'db' kw_when id == 1");
    assert_eq!(e.doc("u", 1)["tags"].as_array().unwrap().len(), 4);
    // beech ka raasta na ho to ban jaata hai; top-level set aur add / max / min bhi
    e.auto("kw_chg u kw_set a.b.c == 1, list[0] == 'x', n kw_add 3, m kw_max 9, h.s kw_push 2 kw_when id == 2");
    assert_eq!(
        e.doc("u", 2),
        json!({"address": {"city": "Delhi", "pin": "110001"}, "tags": [], "nick": null,
               "a": {"b": {"c": 1}}, "list": ["x"], "n": 3, "m": 9, "h": {"s": [2]}})
    );
    e.auto("kw_chg u kw_set n kw_add 10, m kw_min 4, tags[0] == 'z', address.city == kw_nil kw_when id == 2");
    let d = e.doc("u", 2);
    assert_eq!(
        (&d["n"], &d["m"], &d["tags"], &d["address"]["city"]),
        (&json!(13), &json!(4), &json!(["z"]), &Value::Null)
    );
}

#[test]
fn bad_updates_are_refused_and_write_nothing() {
    let e = people();
    let before = [e.doc("u", 1), e.doc("u", 3)];
    for text in [
        // doc 3 mein `address` string hai: us par error, aur doc 1 bhi nahi badalna chahiye
        "kw_chg u kw_set address.city == 'x' kw_when id > 0",
        "kw_chg u kw_set tags[9] == 1 kw_when id == 1",
        "kw_chg u kw_set n kw_push 1 kw_when id == 1",
        "kw_chg u kw_set address kw_add 1 kw_when id == 1",
        "kw_chg u kw_set id == 9 kw_when id == 1",
        "kw_chg u kw_set doc == 'x' kw_when id == 1",
        "kw_chg u kw_set a == 1, a.b == 2 kw_when id == 1",
        // ulta order bina jaanch ke "safal" ho jaata (`a` baad mein `a.b` ko mita deta)
        "kw_chg u kw_set a.b == 2, a == 1 kw_when id == 1",
        "kw_chg u kw_set a.v == [1, 2] kw_when id == 1",
    ] {
        let err = e.fails(text);
        assert_eq!(err.kind(), ErrKind::Invalid, "{text}: {err}");
    }
    assert_eq!([e.doc("u", 1), e.doc("u", 3)], before);
}

// Bahut gehri value likh dein to document dobara padha hi nahi ja sakta: pehle hi mana.
#[test]
fn update_refuses_a_document_too_deep_to_read_back() {
    let e = Env::new(&["kw_make kw_doc u"]);
    e.put_doc("u", 1, &json!({}));
    let deep: Value =
        serde_json::from_str(&format!("{}{}", "[".repeat(120), "]".repeat(120))).unwrap();
    let op = Op::Update {
        table: "u".into(),
        set: vec![PathAssign {
            path: JsonPath {
                segs: (0..10).map(|i| PathSeg::Key(format!("k{i}"))).collect(),
            },
            merge: None,
            value: Datum::Json(deep),
        }],
        filter: Expr::Cmp {
            col: "id".into(),
            op: CmpOp::Eq,
            value: Datum::Int(1),
        },
    };
    let err = e.ex.execute(&mut Session::new(), op).unwrap_err();
    assert!(err.to_string().contains("gehra"), "{err}");
    assert_eq!(e.doc("u", 1), json!({}));
}

#[test]
fn relational_json_column() {
    let e = Env::new(&[
        "kw_make kw_tbl r ( id t_int, age t_int, hits t_int, profile t_json kw_maybe ) kw_key ( id )",
        r#"kw_put r ( id, age, hits, profile ) kw_rows (1, 30, 0, '{"address":{"city":"Pune"},"tags":["a"]}'), (2, 40, 0, kw_nil)"#,
        "kw_make kw_idx r . age",
    ]);
    assert_eq!(e.ids("r", "profile.address.city == 'Pune'"), [1]);
    assert_eq!(e.ids("r", "profile.address.city == 5"), [] as [i64; 0]);
    assert_eq!(e.ids("r", "profile.tags kw_has 'a'"), [1]);
    assert_eq!(e.ids("r", "profile kw_present"), [1]);
    assert_eq!(e.ids("r", "age kw_present kw_and age == 40"), [2]);
    assert_eq!(
        e.rows("kw_get profile.address.city, age kw_from r"),
        vec![
            vec![Datum::Text("Pune".into()), Datum::Int(30)],
            vec![Datum::Null, Datum::Int(40)]
        ]
    );
    // NULL column par partial update naya object banata hai; seedha column saath mein bhi (index ke saath)
    e.auto("kw_chg r kw_set profile.address.city == 'Goa', age == 41 kw_when id == 2");
    assert_eq!(
        e.ids("r", "profile.address.city == 'Goa' kw_and age == 41"),
        [2]
    );
    assert_eq!(e.ids("r", "age == 40"), [] as [i64; 0]);
    e.auto("kw_chg r kw_set profile.tags kw_push 'b', hits kw_add 1 kw_when id == 1");
    assert_eq!(e.ids("r", "profile.tags kw_has 'b' kw_and hits == 1"), [1]);
    // indexed column par merge operator yahan bhi mana (Day 41 wala niyam ek jaisa)
    e.fails("kw_chg r kw_set profile.tags kw_push 'c', age kw_add 1 kw_when id == 1");
    // Day 41 ka blind merge poore JSON column par pehle jaisa
    e.auto("kw_chg r kw_set profile kw_push 1 kw_when id == 2 kw_and age == 0");

    for bad in [
        "kw_get kw_all kw_from r kw_when age.x == 1",
        "kw_get kw_all kw_from r kw_when nahi.x == 1",
        "kw_get age.x kw_from r",
        "kw_get age.x kw_from r kw_when id == 99",
        "kw_chg r kw_set age.x == 1 kw_when id == 1",
        "kw_chg r kw_set id.x == 1 kw_when id == 1",
    ] {
        e.fails(bad);
    }
}

#[test]
fn wide_column_json_cell() {
    let e = Env::new(&[
        "kw_make kw_wide w ( d t_text, ts t_int, v t_int, meta t_json kw_maybe ) kw_part ( d ) kw_clust ( ts )",
        "kw_put w ( d, ts, v ) kw_rows ('a', 1, 0), ('a', 2, 0)",
    ]);
    e.auto("kw_chg w kw_set meta.src.page == 4 kw_when d == 'a' kw_and ts == 2");
    assert_eq!(
        e.rows("kw_get ts kw_from w kw_when d == 'a' kw_and meta.src.page == 4"),
        vec![vec![Datum::Int(2)]]
    );
}

// Instagram wala example: user settings collection par nested filter.
#[test]
fn instagram_settings_example() {
    let e = Env::new(&["kw_make kw_doc settings"]);
    e.put_doc(
        "settings",
        101,
        &json!({"privacy": {"private": true}, "notify": {"channels": ["push", "email"]}}),
    );
    e.put_doc(
        "settings",
        102,
        &json!({"privacy": {"private": false}, "notify": {"channels": ["push"]}}),
    );
    assert_eq!(
        e.ids(
            "settings",
            "privacy.private == kw_yes kw_and notify.channels kw_has 'email'"
        ),
        [101]
    );
    e.auto(
        "kw_chg settings kw_set notify.channels kw_push 'email' kw_when privacy.private == kw_no",
    );
    assert_eq!(
        e.ids("settings", "notify.channels kw_has 'email'"),
        [101, 102]
    );
}

// Do txns ek hi document ke ALAG paths badlein: doosra Conflict paata hai, koi update chupchap nahi khota.
#[test]
fn concurrent_partial_updates_of_one_document_cannot_lose_an_update() {
    let e = people();
    let (mut a, mut b) = (Session::new(), Session::new());
    e.run(&mut a, "kw_begin").unwrap();
    e.run(&mut b, "kw_begin").unwrap();
    e.run(&mut a, "kw_chg u kw_set x.a == 1 kw_when id == 1")
        .unwrap();
    e.run(&mut b, "kw_chg u kw_set x.b == 2 kw_when id == 1")
        .unwrap();
    e.run(&mut a, "kw_commit").unwrap();
    let err = e.run(&mut b, "kw_commit").unwrap_err();
    assert_eq!(err.kind(), ErrKind::Conflict);
    assert_eq!(e.doc("u", 1)["x"], json!({"a": 1}));
}

// Day 42: lock ke waqt ki taaza document par update lagta hai, aur auto-commit update lock ke peeche rukta hai.
#[test]
fn partial_update_respects_row_locks() {
    let e = people();
    for cond in ["id == 1", "address.city == 'Pune'"] {
        let mut a = Session::new();
        e.run(&mut a, "kw_begin").unwrap();
        // snapshot ke baad kisi aur ka commit: lock ko taaza value deni hai
        e.auto("kw_chg u kw_set before kw_add 1 kw_when id == 1");
        e.run(&mut a, &format!("kw_hold kw_all kw_from u kw_when {cond}"))
            .unwrap();
        std::thread::scope(|scope| {
            let other = scope.spawn(|| e.auto("kw_chg u kw_set waiter kw_add 1 kw_when id == 1"));
            let end = Instant::now() + Duration::from_secs(20);
            while e.mgr.lock_stats().waiting != 1 {
                assert!(Instant::now() < end, "{:?}", e.mgr.lock_stats());
                std::thread::yield_now();
            }
            e.run(
                &mut a,
                &format!("kw_chg u kw_set holder kw_add 1 kw_when {cond}"),
            )
            .unwrap();
            e.run(&mut a, "kw_commit").unwrap();
            other.join().unwrap();
        });
    }
    let d = e.doc("u", 1);
    assert_eq!(
        (&d["before"], &d["holder"], &d["waiter"]),
        (&json!(2), &json!(2), &json!(2))
    );
}

// ---- model test: random documents par filter aur update, ek alag (seedhe serde_json wale) reference se mel.

fn arb_scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        (-2i64..3).prop_map(Value::from),
        Just(json!(1.5)),
        "[ab]".prop_map(Value::from),
    ]
}

fn arb_json() -> impl Strategy<Value = Value> {
    arb_scalar().prop_recursive(3, 16, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..3).prop_map(Value::Array),
            prop::collection::btree_map("[pq]", inner, 0..3)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn arb_doc() -> impl Strategy<Value = Value> {
    prop::collection::btree_map("[pq]", arb_json(), 0..3)
        .prop_map(|m| Value::Object(m.into_iter().collect()))
}

fn arb_path() -> impl Strategy<Value = JsonPath> {
    let seg = prop_oneof![
        "[pq]".prop_map(PathSeg::Key),
        (0usize..3).prop_map(PathSeg::Index),
    ];
    ("[pq]", prop::collection::vec(seg, 0..3)).prop_map(|(root, mut rest)| {
        rest.insert(0, PathSeg::Key(root));
        JsonPath { segs: rest }
    })
}

#[derive(Debug, Clone)]
enum Cond {
    Cmp(JsonPath, CmpOp, Value),
    Has(JsonPath, Value),
    Present(JsonPath),
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
}

fn arb_cond() -> impl Strategy<Value = Cond> {
    let op = prop_oneof![
        Just(CmpOp::Eq),
        Just(CmpOp::Lt),
        Just(CmpOp::Gt),
        Just(CmpOp::Le),
        Just(CmpOp::Ge),
    ];
    let leaf = prop_oneof![
        (arb_path(), op, arb_scalar()).prop_map(|(p, o, v)| Cond::Cmp(p, o, v)),
        (arb_path(), arb_scalar()).prop_map(|(p, v)| Cond::Has(p, v)),
        arb_path().prop_map(Cond::Present),
    ];
    leaf.prop_recursive(2, 8, 2, |inner| {
        prop_oneof![
            inner.clone().prop_map(|c| Cond::Not(c.into())),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| Cond::And(a.into(), b.into())),
            (inner.clone(), inner).prop_map(|(a, b)| Cond::Or(a.into(), b.into())),
        ]
    })
}

fn datum(v: &Value) -> Datum {
    match v {
        Value::Null => Datum::Null,
        Value::Bool(b) => Datum::Bool(*b),
        Value::Number(n) => n
            .as_i64()
            .map_or_else(|| Datum::Float(n.as_f64().unwrap()), Datum::Int),
        Value::String(s) => Datum::Text(s.clone()),
        other => Datum::Json(other.clone()),
    }
}

// Parser jaisa: ek segment = `Cmp`, warna `PathCmp`.
fn expr(c: &Cond) -> Expr {
    match c {
        Cond::Cmp(p, op, v) => match p.as_column() {
            Some(col) => Expr::Cmp {
                col: col.into(),
                op: *op,
                value: datum(v),
            },
            None => Expr::PathCmp {
                path: p.clone(),
                op: *op,
                value: datum(v),
            },
        },
        Cond::Has(p, v) => Expr::Contains {
            path: p.clone(),
            value: datum(v),
        },
        Cond::Present(p) => Expr::Exists { path: p.clone() },
        Cond::Not(a) => Expr::Not(expr(a).into()),
        Cond::And(a, b) => Expr::And(expr(a).into(), expr(b).into()),
        Cond::Or(a, b) => Expr::Or(expr(a).into(), expr(b).into()),
    }
}

fn walk<'a>(doc: &'a Value, p: &JsonPath) -> Option<&'a Value> {
    let mut cur = doc;
    for seg in &p.segs {
        cur = match (seg, cur) {
            (PathSeg::Key(k), Value::Object(m)) => m.get(k)?,
            (PathSeg::Index(i), Value::Array(a)) => a.get(*i)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn compare_ref(have: &Value, op: CmpOp, want: &Value) -> bool {
    use std::cmp::Ordering::*;
    let order = match (have, want) {
        (Value::Null, Value::Null) => return op == CmpOp::Eq,
        (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        (Value::Number(a), Value::Number(b)) => a.as_f64().partial_cmp(&b.as_f64()),
        _ => None,
    };
    order.is_some_and(|o| match op {
        CmpOp::Eq => o == Equal,
        CmpOp::Lt => o == Less,
        CmpOp::Gt => o == Greater,
        CmpOp::Le => o != Greater,
        CmpOp::Ge => o != Less,
    })
}

fn holds(doc: &Value, c: &Cond) -> bool {
    match c {
        Cond::Cmp(p, op, v) => walk(doc, p).is_some_and(|h| compare_ref(h, *op, v)),
        Cond::Has(p, v) => walk(doc, p)
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|x| compare_ref(x, CmpOp::Eq, v))),
        Cond::Present(p) => walk(doc, p).is_some(),
        Cond::Not(a) => !holds(doc, a),
        Cond::And(a, b) => holds(doc, a) && holds(doc, b),
        Cond::Or(a, b) => holds(doc, a) || holds(doc, b),
    }
}

// Reference update: recursive, `None` = galat raasta.
fn set_ref(cur: &Value, segs: &[PathSeg], value: &Value, push: bool) -> Option<Value> {
    let Some((head, rest)) = segs.split_first() else {
        if !push {
            return Some(value.clone());
        }
        let mut items = match cur {
            Value::Null => Vec::new(),
            Value::Array(a) => a.clone(),
            _ => return None,
        };
        if !items.contains(value) {
            items.push(value.clone());
        }
        return Some(Value::Array(items));
    };
    match head {
        PathSeg::Key(k) => {
            let mut map = match cur {
                Value::Null => Default::default(),
                Value::Object(m) => m.clone(),
                _ => return None,
            };
            let old = map.get(k).cloned().unwrap_or(Value::Null);
            map.insert(k.clone(), set_ref(&old, rest, value, push)?);
            Some(Value::Object(map))
        }
        PathSeg::Index(i) => {
            let mut items = match cur {
                Value::Null => Vec::new(),
                Value::Array(a) => a.clone(),
                _ => return None,
            };
            if *i > items.len() {
                return None;
            }
            if *i == items.len() {
                items.push(Value::Null);
            }
            items[*i] = set_ref(&items[*i], rest, value, push)?;
            Some(Value::Array(items))
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn filters_and_updates_match_a_plain_serde_json_oracle(
        docs in prop::collection::vec(arb_doc(), 1..6),
        conds in prop::collection::vec(arb_cond(), 1..6),
        updates in prop::collection::vec((0usize..6, arb_path(), arb_scalar(), any::<bool>()), 0..8),
    ) {
        let e = Env::new(&["kw_make kw_doc c"]);
        let mut model = docs.clone();
        for (i, d) in docs.iter().enumerate() {
            e.put_doc("c", i as i64, d);
        }
        for (id, path, value, push) in updates {
            let id = id % model.len();
            let want = set_ref(&model[id], &path.segs, &value, push);
            let op = Op::Update {
                table: "c".into(),
                set: vec![PathAssign {
                    path,
                    merge: push.then_some(MergeKind::SetAppend),
                    value: datum(&value),
                }],
                filter: Expr::Cmp { col: "id".into(), op: CmpOp::Eq, value: Datum::Int(id as i64) },
            };
            let got = e.ex.execute(&mut Session::new(), op);
            prop_assert_eq!(got.is_ok(), want.is_some(), "{:?}", got);
            if let Some(w) = want {
                model[id] = w;
            }
            prop_assert_eq!(e.doc("c", id as i64), model[id].clone());
        }
        for cond in &conds {
            let op = Op::Fetch {
                table: "c".into(),
                cols: Projection::Columns(vec!["id".into()]),
                filter: Some(expr(cond)),
                limit: None,
                order: vec![],
            };
            let got = match e.ex.execute(&mut Session::new(), op).unwrap() {
                QueryResult::Rows { rows, .. } => rows,
                other => panic!("{other:?}"),
            };
            let want: Vec<Vec<Datum>> = (0..model.len())
                .filter(|&i| holds(&model[i], cond))
                .map(|i| vec![Datum::Int(i as i64)])
                .collect();
            prop_assert_eq!(got, want, "{:?} {:?}", cond, model);
        }
    }
}
