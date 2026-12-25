//! Day 55: JSON par inverted index: text -> parse -> execute. Har jagah asli kasauti: index ke saath nateeja wahi jo
//! bina index (poora scan) ke, aur index ki entries wahi jo maujooda data se banti hain.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use proptest::prelude::*;
use serde_json::{json, Value};
use tempfile::TempDir;
use wisedb_exec::{ErrKind, ExecError, Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::{Catalog, Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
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
            ex: Executor::new(ModelDb::new(mgr)),
        };
        for text in setup {
            env.auto(text);
        }
        env
    }

    fn run(&self, s: &mut Session, text: &str) -> Result<QueryResult, ExecError> {
        self.ex.execute(s, self.lang.parse(text).unwrap())
    }

    fn ok(&self, s: &mut Session, text: &str) -> QueryResult {
        self.run(s, text)
            .unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }

    fn auto(&self, text: &str) -> QueryResult {
        self.ok(&mut Session::new(), text)
    }

    fn fails(&self, text: &str) -> ExecError {
        match self.run(&mut Session::new(), text) {
            Ok(r) => panic!("`{text}` fail hona tha: {r:?}"),
            Err(e) => e,
        }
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

    // Query ke ids, aur source se kitni rows padhi gayi (index laga ya nahi, isse dikhta hai).
    fn ids_read(&self, table: &str, cond: &str) -> (Vec<i64>, u64) {
        let before = self.ex.rows_scanned();
        let ids = ints(self.auto(&format!("kw_get id kw_from {table} kw_when {cond}")));
        (ids, self.ex.rows_scanned() - before)
    }

    fn ids(&self, table: &str, cond: &str) -> Vec<i64> {
        self.ids_read(table, cond).0
    }

    // Storage mein padi inverted entries.
    fn entries(&self) -> BTreeSet<Vec<u8>> {
        let txn = self.ex.db().begin();
        let keys = txn
            .raw()
            .scan(&[0x08], &[0x09])
            .unwrap()
            .map(|i| i.unwrap().0.to_vec())
            .collect();
        keys
    }

    // Maujooda data se index kya hona chahiye.
    fn expected_entries(&self, table: &str) -> BTreeSet<Vec<u8>> {
        let txn = self.ex.db().begin();
        let schema = Catalog::get_table(txn.raw(), table).unwrap().unwrap();
        let mut out = BTreeSet::new();
        for item in txn.scan_docs_iter(&schema, None).unwrap() {
            let (_, (id, doc)) = item.unwrap();
            let pk = wisedb_model::encode_key(&[id]).unwrap();
            for ix in &schema.inverted {
                ix.keys_into(&doc, &pk, &mut out);
            }
        }
        out
    }
}

fn ints(r: QueryResult) -> Vec<i64> {
    match r {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| match r[0] {
                Datum::Int(i) => i,
                ref other => panic!("{other:?}"),
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

// 100 posts: tag `travel` har 10ve par, `food` har 4the par, author.id = i % 20.
fn posts() -> Env {
    let env = Env::new(&["kw_make kw_doc posts"]);
    for i in 0..100 {
        let mut tags = vec![json!("all")];
        if i % 10 == 0 {
            tags.push(json!("travel"));
        }
        if i % 4 == 0 {
            tags.push(json!("food"));
        }
        env.put_doc(
            "posts",
            i,
            &json!({"meta": {"tags": tags}, "author": {"id": i % 20}, "n": i % 5}),
        );
    }
    env
}

const QUERIES: &[&str] = &[
    "meta.tags kw_has 'travel'",
    "meta.tags kw_has 'travel' kw_and meta.tags kw_has 'food'",
    "meta.tags kw_has 'travel' kw_or author.id == 7",
    "author.id == 3 kw_and n == 3",
    "n == 2",
    "meta.tags[1] == 'food'",
    "doc.author.id == 4",
    "meta.tags kw_has 'food' kw_and n > 2",
    "kw_not meta.tags kw_has 'food' kw_and n == 1",
    "meta.tags kw_has 'nahi_hai'",
    // ek lambi (100) aur ek chhitri (5) list: merge-join ko beech ki entries kood kar seek karna padta hai
    "meta.tags kw_has 'all' kw_and author.id == 19",
    "meta.tags kw_has 'all' kw_and author.id == 19 kw_and meta.tags kw_has 'all'",
];

#[test]
fn an_index_built_over_existing_documents_gives_the_same_answers_and_reads_far_fewer() {
    let env = posts();
    let full: Vec<Vec<i64>> = QUERIES.iter().map(|q| env.ids("posts", q)).collect();
    assert_eq!(
        env.ids_read("posts", QUERIES[0]).1,
        100,
        "bina index poora scan"
    );
    env.auto("kw_make kw_inv posts");
    for (q, want) in QUERIES.iter().zip(&full) {
        assert_eq!(&env.ids("posts", q), want, "{q}");
    }
    assert_eq!(env.entries(), env.expected_entries("posts"));
    // index ke saath sirf candidates padhe jaate hain
    assert_eq!(env.ids_read("posts", QUERIES[0]).1, 10);
    assert_eq!(env.ids_read("posts", QUERIES[1]).1, 5, "AND = intersection");
    assert_eq!(env.ids_read("posts", QUERIES[2]).1, 15, "OR = union");
    assert_eq!(env.ids_read("posts", QUERIES[3]).1, 5);
    // `or` ka ek hissa index se na ho to poora scan
    assert_eq!(env.ids_read("posts", "n == 1 kw_or n > 3").1, 100);
}

#[test]
fn updates_and_deletes_move_the_entries_in_the_same_transaction() {
    let env = posts();
    env.auto("kw_make kw_inv posts");
    env.auto("kw_chg posts kw_set meta.tags kw_push 'new', author.id == 99 kw_when id == 10");
    assert_eq!(env.ids("posts", "meta.tags kw_has 'new'"), vec![10]);
    assert_eq!(env.ids("posts", "author.id == 99"), vec![10]);
    assert!(!env.ids("posts", "author.id == 10").contains(&10));
    // poora doc badlo: purane saare terms gayab
    env.put_doc("posts", 10, &json!({"n": 77}));
    assert_eq!(env.ids_read("posts", "meta.tags kw_has 'new'"), (vec![], 0));
    assert_eq!(env.ids("posts", "n == 77"), vec![10]);
    env.auto("kw_del kw_from posts kw_when meta.tags kw_has 'travel'");
    assert_eq!(
        env.ids_read("posts", "meta.tags kw_has 'travel'"),
        (vec![], 0)
    );
    assert_eq!(env.entries(), env.expected_entries("posts"));

    // rollback: na data, na entry
    let before = env.entries();
    let mut s = Session::new();
    env.ok(&mut s, "kw_begin");
    env.ok(&mut s, "kw_chg posts kw_set n == 1234 kw_when id == 11");
    // apni likhi hui index se bhi dikhti hai
    assert_eq!(
        ints(env.ok(&mut s, "kw_get id kw_from posts kw_when n == 1234")),
        vec![11]
    );
    env.ok(&mut s, "kw_rollback");
    assert_eq!(env.entries(), before);

    env.auto("kw_drop kw_tbl posts");
    assert!(env.entries().is_empty());
}

#[test]
fn a_path_index_serves_only_its_path() {
    let env = posts();
    env.auto("kw_make kw_inv posts . meta.tags");
    assert_eq!(env.ids_read("posts", "meta.tags kw_has 'travel'").1, 10);
    assert_eq!(env.ids_read("posts", "meta.tags[1] == 'travel'").1, 10);
    // doosra path: poora scan, nateeja sahi
    let (ids, read) = env.ids_read("posts", "author.id == 7");
    assert_eq!((ids.len(), read), (5, 100));
    assert_eq!(env.entries(), env.expected_entries("posts"));
    let e = env.fails("kw_make kw_inv posts . doc.meta.tags");
    assert!(e.to_string().contains("pehle se"), "{e}");
    env.auto("kw_make kw_inv posts . author.id");
    assert_eq!(env.ids_read("posts", "author.id == 7").1, 5);
}

#[test]
fn a_relational_json_column_is_indexed_and_merges_on_it_are_refused() {
    let env = Env::new(&[
        "kw_make kw_tbl u ( id t_int, p t_json kw_maybe, v t_vec(2), hits t_int ) kw_key ( id )",
    ]);
    for i in 0..30 {
        let p = if i % 7 == 0 {
            "kw_nil".to_string()
        } else {
            format!(r#"'{{"city":"c{}","tags":["t{}"]}}'"#, i % 3, i % 5)
        };
        env.auto(&format!(
            "kw_put u ( id, p, v, hits ) kw_rows ({i}, {p}, [{i}.0, 1.0], 0)"
        ));
    }
    let conds = [
        "p.city == 'c1'",
        "p.tags kw_has 't2' kw_and p.city == 'c0'",
        "p.tags kw_has 't2' kw_and id < 20",
    ];
    let full: Vec<Vec<i64>> = conds.iter().map(|q| env.ids("u", q)).collect();
    let near = "kw_near 3 kw_in u . v kw_to [29.0, 1.0] kw_when p.tags kw_has 't2'";
    let scored = env.auto(near);
    assert_eq!(env.fails("kw_make kw_inv u").kind(), ErrKind::Invalid);
    env.fails("kw_make kw_inv u . hits");
    env.fails("kw_make kw_inv u . nahi");
    env.auto("kw_make kw_inv u . p");
    for (q, want) in conds.iter().zip(&full) {
        assert_eq!(&env.ids("u", q), want, "{q}");
    }
    assert!(env.ids_read("u", conds[0]).1 < 15);
    assert_eq!(env.auto(near), scored, "hybrid nearest + JSON filter");
    // JSON column par `==` pehle jaisa error hi hai: index use chupchaap khaali nateeja nahi banata
    env.fails("kw_get id kw_from u kw_when p == 'x'");

    // indexed column par blind merge mana, doosre column par chalta hai
    let e = env.fails("kw_chg u kw_set p kw_push 'x' kw_when id == 1");
    assert!(e.to_string().contains("indexed column"), "{e}");
    env.auto("kw_chg u kw_set hits kw_add 1 kw_when id == 1");
    // andar ka update = read-modify-write, index saath mein
    env.auto("kw_chg u kw_set p.city == 'zz' kw_when id == 1");
    assert_eq!(env.ids_read("u", "p.city == 'zz'"), (vec![1], 1));
    env.auto("kw_del kw_from u kw_when p.city == 'zz'");
    assert_eq!(env.ids_read("u", "p.city == 'zz'"), (vec![], 0));
    env.fails("kw_mode u md_lww");
}

#[test]
fn order_limit_and_cursor_pages_work_over_the_index() {
    let env = posts();
    env.auto("kw_make kw_inv posts");
    let cond = "meta.tags kw_has 'food'";
    let all = env.ids("posts", cond);
    let first = env.ids_read("posts", &format!("{cond} kw_cap 3"));
    assert_eq!(first, (all[..3].to_vec(), 3), "limit par scan ruke");
    let desc = env.ids("posts", &format!("{cond} kw_sort id kw_desc kw_cap 2"));
    assert_eq!(desc, vec![96, 92]);

    let session = Session::new();
    let op = env
        .lang
        .parse(&format!("kw_get id kw_from posts kw_when {cond}"))
        .unwrap();
    let mut c = env.ex.open_cursor(&session, op).unwrap();
    let mut got = Vec::new();
    loop {
        let (rows, done) = env.ex.fetch_more(&mut c, 4).unwrap();
        got.extend(ints(QueryResult::Rows { cols: vec![], rows }));
        if done {
            break;
        }
    }
    assert_eq!(got, all);
}

#[test]
fn a_locked_row_is_found_by_its_latest_value_and_keeps_the_index_right() {
    let env = posts();
    env.auto("kw_make kw_inv posts");
    let mut a = Session::new();
    env.ok(&mut a, "kw_begin");
    env.ok(&mut a, "kw_get id kw_from posts kw_when id == 1");
    // A ke snapshot ke baad B badalta hai; A ab lock leta hai, to use nayi value dikhti hai
    env.auto("kw_chg posts kw_set n == 500 kw_when id == 1");
    env.ok(&mut a, "kw_hold id kw_from posts kw_when id == 1");
    // nayi value ki index entry A ke snapshot mein nahi, phir bhi row milni chahiye (scan jaisa)
    assert_eq!(
        ints(env.ok(&mut a, "kw_get id kw_from posts kw_when n == 500")),
        vec![1]
    );
    env.ok(&mut a, "kw_chg posts kw_set n == 501 kw_when id == 1");
    env.ok(&mut a, "kw_commit");
    assert_eq!(env.ids("posts", "n == 501"), vec![1]);
    assert_eq!(env.ids_read("posts", "n == 500"), (vec![], 0));
    assert_eq!(env.entries(), env.expected_entries("posts"));
}

#[test]
fn create_inverted_index_conflicts_with_concurrent_writers_both_ways() {
    let env = posts();
    // writer pehle khula, DDL beech mein commit: writer haarta hai
    let mut w = Session::new();
    env.ok(&mut w, "kw_begin");
    env.ok(&mut w, "kw_chg posts kw_set n == 9 kw_when id == 1");
    env.auto("kw_make kw_inv posts . n");
    assert_eq!(
        env.run(&mut w, "kw_commit").unwrap_err().kind(),
        ErrKind::Conflict
    );

    // DDL pehle khula, writer beech mein commit: DDL haarta hai (warna wo row index mein na aati)
    let mut d = Session::new();
    env.ok(&mut d, "kw_begin");
    env.ok(&mut d, "kw_make kw_inv posts . author.id");
    env.put_doc("posts", 500, &json!({"author": {"id": 1}}));
    assert_eq!(
        env.run(&mut d, "kw_commit").unwrap_err().kind(),
        ErrKind::Conflict
    );
    assert_eq!(env.entries(), env.expected_entries("posts"));
}

// ---- model test: index wali collection vs bina index wali (poora scan), random likhai ke saath.

#[derive(Clone, Debug)]
enum Write {
    Put(i64, Value),
    Delete(i64),
    Set(i64, &'static str, Value),
    Push(i64, &'static str, Value),
}

fn arb_scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        (-2i64..3).prop_map(Value::from),
        Just(json!(1.0)),
        "[ab]{0,2}".prop_map(Value::from),
    ]
}

fn arb_value() -> impl Strategy<Value = Value> {
    arb_scalar().prop_recursive(3, 16, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..3).prop_map(Value::from),
            prop::collection::btree_map("[abc]", inner, 0..3)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn arb_doc() -> impl Strategy<Value = Value> {
    prop::collection::btree_map("[abc]", arb_value(), 0..4)
        .prop_map(|m| Value::Object(m.into_iter().collect()))
}

const PATHS: &[&str] = &["a", "b", "c", "a.b", "a[0]", "a.b[1]", "b[0].c", "c.a.a"];

fn arb_path() -> impl Strategy<Value = &'static str> {
    prop::sample::select(PATHS)
}

fn arb_write() -> impl Strategy<Value = Write> {
    prop_oneof![
        3 => (0i64..6, arb_doc()).prop_map(|(i, d)| Write::Put(i, d)),
        1 => (0i64..6).prop_map(Write::Delete),
        2 => (0i64..6, arb_path(), arb_scalar()).prop_map(|(i, p, v)| Write::Set(i, p, v)),
        1 => (0i64..6, arb_path(), arb_scalar()).prop_map(|(i, p, v)| Write::Push(i, p, v)),
    ]
}

fn literal(v: &Value) -> String {
    match v {
        Value::Null => "kw_nil".into(),
        Value::Bool(true) => "kw_yes".into(),
        Value::Bool(false) => "kw_no".into(),
        Value::String(s) => format!("'{s}'"),
        other => other.to_string(),
    }
}

fn arb_leaf() -> impl Strategy<Value = String> {
    (arb_path(), arb_scalar(), any::<bool>()).prop_map(|(p, v, contains)| {
        let op = if contains { "kw_has" } else { "==" };
        format!("{p} {op} {}", literal(&v))
    })
}

fn arb_cond() -> impl Strategy<Value = String> {
    arb_leaf().prop_recursive(2, 6, 2, |inner| {
        (inner.clone(), inner, any::<bool>()).prop_map(|(a, b, and)| {
            let op = if and { "kw_and" } else { "kw_or" };
            format!("({a} {op} {b})")
        })
    })
}

// Ek likhai dono collections par; fail (jaise scalar ke andar set) bhi dono par ek jaisa hona chahiye.
fn apply(env: &Env, table: &str, w: &Write) -> bool {
    let text = match w {
        Write::Put(id, d) => {
            env.put_doc(table, *id, d);
            return true;
        }
        Write::Delete(id) => format!("kw_del kw_from {table} kw_when id == {id}"),
        Write::Set(id, p, v) => {
            format!(
                "kw_chg {table} kw_set {p} == {} kw_when id == {id}",
                literal(v)
            )
        }
        Write::Push(id, p, v) => {
            format!(
                "kw_chg {table} kw_set {p} kw_push {} kw_when id == {id}",
                literal(v)
            )
        }
    };
    env.run(&mut Session::new(), &text).is_ok()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn indexed_answers_match_a_full_scan_and_entries_match_the_documents(
        before in prop::collection::vec(arb_write(), 0..8),
        after in prop::collection::vec(arb_write(), 0..12),
        conds in prop::collection::vec(arb_cond(), 1..10),
    ) {
        // plain = koi index nahi (reference), all = saare paths, one = sirf `a.b`
        let env = Env::new(&["kw_make kw_doc plain", "kw_make kw_doc all", "kw_make kw_doc one"]);
        let tables = ["plain", "all", "one"];
        for w in &before {
            let ok: Vec<bool> = tables.iter().map(|t| apply(&env, t, w)).collect();
            prop_assert!(ok.iter().all(|&o| o == ok[0]), "{w:?}");
        }
        // beech mein index: backfill
        env.auto("kw_make kw_inv all");
        env.auto("kw_make kw_inv one . a.b");
        for w in &after {
            let ok: Vec<bool> = tables.iter().map(|t| apply(&env, t, w)).collect();
            prop_assert!(ok.iter().all(|&o| o == ok[0]), "{w:?}");
        }
        let mut want = env.expected_entries("all");
        want.extend(env.expected_entries("one"));
        prop_assert_eq!(env.entries(), want);
        for c in &conds {
            let full = env.ids("plain", c);
            prop_assert_eq!(&env.ids("all", c), &full, "all: {}", c);
            prop_assert_eq!(&env.ids("one", c), &full, "one: {}", c);
        }
    }
}

// Oracle khud index code se entries banata hai, to ek BTreeMap wala reference bhi: term -> ids, seedhe serde_json se.
#[test]
fn a_hand_built_reference_map_agrees_with_contains() {
    let env = posts();
    env.auto("kw_make kw_inv posts");
    let mut reference: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for i in 0..100 {
        reference.entry("all").or_default().push(i);
        if i % 10 == 0 {
            reference.entry("travel").or_default().push(i);
        }
        if i % 4 == 0 {
            reference.entry("food").or_default().push(i);
        }
    }
    for (tag, ids) in reference {
        let got = env.ids_read("posts", &format!("meta.tags kw_has '{tag}'"));
        assert_eq!(got, (ids.clone(), ids.len() as u64), "{tag}");
    }
}
