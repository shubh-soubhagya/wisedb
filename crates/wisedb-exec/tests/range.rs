//! Day 52: planner (pk prefix, composite index range), ORDER BY index se ya sort se, cursor pagination, unique.

use std::sync::Arc;

use proptest::prelude::*;
use tempfile::TempDir;
use wisedb_exec::{ErrKind, ExecError, ExecLimits, Executor, QueryResult, Session, StreamOpts};
use wisedb_lang::Language;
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

    fn rows(&mut self, text: &str) -> Vec<Vec<Datum>> {
        match self.run(text) {
            QueryResult::Rows { rows, .. } => rows,
            other => panic!("{other:?}"),
        }
    }

    // Pehle column ke Int values.
    fn ids(&mut self, text: &str) -> Vec<i64> {
        self.rows(text).iter().map(|r| int(&r[0])).collect()
    }

    // Query ke dauraan source se kitni rows nikli.
    fn scanned(&mut self, text: &str) -> (Vec<i64>, u64) {
        let before = self.ex.rows_scanned();
        let ids = self.ids(text);
        (ids, self.ex.rows_scanned() - before)
    }
}

fn int(d: &Datum) -> i64 {
    match d {
        Datum::Int(i) => *i,
        other => panic!("{other:?}"),
    }
}

const POSTS: &str =
    "kw_make kw_tbl p ( id t_int, user t_int, at t_int, tag t_text kw_maybe ) kw_key ( id )";

// 200 posts, 4 users: user = id % 4, at = id.
fn posts(indexes: &[&str]) -> Env {
    let mut env = Env::new(&[POSTS]);
    for ix in indexes {
        env.run(ix);
    }
    let rows: Vec<String> = (0..200)
        .map(|i| format!("({i}, {}, {i}, 't')", i % 4))
        .collect();
    env.run(&format!(
        "kw_put p ( id, user, at, tag ) kw_rows {}",
        rows.join(",")
    ));
    env
}

// Feed query: `user ==` + `order by at desc` + limit sirf utni rows padhta hai.
#[test]
fn order_by_with_limit_reads_only_that_many_rows_from_the_index() {
    let mut e = posts(&["kw_make kw_idx p . user , at kw_desc"]);
    let (ids, n) = e.scanned("kw_get id kw_from p kw_when user == 1 kw_sort at kw_desc kw_cap 3");
    assert_eq!(ids, vec![197, 193, 189]);
    assert_eq!(n, 3);
    // eq column ko ORDER BY mein likhna bhi chalega (wo constant hai)
    let (ids, n) =
        e.scanned("kw_get id kw_from p kw_when user == 1 kw_sort user , at kw_desc , id kw_cap 2");
    assert_eq!((ids, n), (vec![197, 193], 2));
    // ulti disha index se nahi milti: sort, poora user padhna padta hai
    let (ids, n) = e.scanned("kw_get id kw_from p kw_when user == 1 kw_sort at kw_cap 3");
    assert_eq!(ids, vec![1, 5, 9]);
    assert_eq!(n, 50);
}

// Range / between index se: sirf range wali rows padhi jaati hain.
#[test]
fn range_filters_read_only_the_range() {
    let mut e = posts(&["kw_make kw_idx p . user , at"]);
    let (ids, n) =
        e.scanned("kw_get id kw_from p kw_when user == 2 kw_and at >= 10 kw_and at < 22");
    assert_eq!(ids, vec![10, 14, 18]);
    assert_eq!(n, 3);
    let (ids, n) =
        e.scanned("kw_get id kw_from p kw_when user == 2 kw_and at kw_between 10 kw_and 18");
    assert_eq!((ids, n), (vec![10, 14, 18], 3));
    // do seemayein ek hi taraf: tang wali chalti hai
    let (ids, n) = e.scanned(
        "kw_get id kw_from p kw_when user == 2 kw_and at > 2 kw_and at > 190 kw_and at >= 2",
    );
    assert_eq!((ids, n), (vec![194, 198], 2));
    // khaali / ulti range
    let (ids, n) = e.scanned("kw_get id kw_from p kw_when user == 2 kw_and at > 50 kw_and at < 10");
    assert_eq!((ids, n), (vec![], 0));
}

// Bina index ke bhi primary key par range aur prefix scan.
#[test]
fn primary_key_prefix_and_range_scan() {
    let mut e = Env::new(&["kw_make kw_tbl f ( a t_int, b t_int ) kw_key ( a, b )"]);
    let rows: Vec<String> = (0..10)
        .flat_map(|a| (0..10).map(move |b| format!("({a},{b})")))
        .collect();
    e.run(&format!("kw_put f ( a, b ) kw_rows {}", rows.join(",")));
    let (ids, n) = e.scanned("kw_get b kw_from f kw_when a == 3");
    assert_eq!((ids.len(), n), (10, 10));
    let (ids, n) = e.scanned("kw_get b kw_from f kw_when a == 3 kw_and b <= 2");
    assert_eq!((ids, n), (vec![0, 1, 2], 3));
    let (ids, n) = e.scanned("kw_get b kw_from f kw_when a == 3 kw_sort b kw_cap 2");
    assert_eq!((ids, n), (vec![0, 1], 2));
    let (_, n) = e.scanned("kw_get a kw_from f kw_when a > 7");
    assert_eq!(n, 20);
}

// Index na ho to sort: top-k sirf `limit` rows yaad rakhta hai, chhote work_mem mein bhi chalta hai.
#[test]
fn sort_without_index_keeps_only_limit_rows_in_memory() {
    let mut e = posts(&[]);
    e.s.limits = ExecLimits {
        work_mem: Some(2000),
        ..ExecLimits::default()
    };
    let ids = e.ids("kw_get id kw_from p kw_sort at kw_desc kw_cap 3");
    assert_eq!(ids, vec![199, 198, 197]);
    let all = e.try_run("kw_get id kw_from p kw_sort at kw_desc");
    assert!(matches!(all, Err(ExecError::WorkMemExceeded(_))), "{all:?}");
}

// Cursor aur stream: index wala aur sort wala dono raste "aakhri row ke aage se" sahi pages dete hain.
#[test]
fn cursor_pages_follow_the_order() {
    for index in [true, false] {
        let mut e = posts(if index {
            &["kw_make kw_idx p . user , at kw_desc"][..]
        } else {
            &[]
        });
        let q = "kw_get id kw_from p kw_when user == 3 kw_sort at kw_desc kw_cap 23";
        let want = e.ids(q);
        assert_eq!(want.len(), 23);
        assert_eq!(want[0], 199);
        let op = e.lang.parse(q).unwrap();
        let mut c = e.ex.open_cursor(&e.s, op.clone()).unwrap();
        let mut got = Vec::new();
        while !c.is_done() {
            let (rows, _) = e.ex.fetch_more(&mut c, 5).unwrap();
            assert!(rows.len() <= 5);
            got.extend(rows.iter().map(|r| int(&r[0])));
        }
        assert_eq!(got, want, "index={index}");
        let mut streamed = Vec::new();
        e.ex.execute_stream(
            &mut e.s,
            op,
            StreamOpts {
                chunk_rows: 4,
                ..StreamOpts::default()
            },
            &mut |chunk| {
                if let wisedb_exec::Chunk::Rows { rows, .. } = chunk {
                    streamed.extend(rows.iter().map(|r| int(&r[0])));
                }
                true
            },
        )
        .unwrap();
        assert_eq!(streamed, want, "index={index}");
    }
}

// Float -0.0 aur 0.0 barabar hain: index par bhi dono milne chahiye.
#[test]
fn negative_zero_is_equal_to_zero_through_an_index() {
    let mut e = Env::new(&[
        "kw_make kw_tbl z ( id t_int, x t_float ) kw_key ( id )",
        "kw_make kw_idx z . x",
        "kw_put z ( id, x ) kw_rows (1, -0.0), (2, 0.0), (3, 1.5), (4, -1.5)",
    ]);
    assert_eq!(e.ids("kw_get id kw_from z kw_when x == 0"), vec![1, 2]);
    assert_eq!(e.ids("kw_get id kw_from z kw_when x >= 0.0"), vec![1, 2, 3]);
    assert_eq!(
        e.ids("kw_get id kw_from z kw_when x <= -0.0"),
        vec![4, 1, 2]
    );
    assert_eq!(e.ids("kw_get id kw_from z kw_when x > 0"), vec![3]);
    assert_eq!(e.ids("kw_get id kw_from z kw_when x < 0"), vec![4]);
}

// Upar ki seema wali range Null rows ko scan hi nahi karti (ORDER BY + limit un par atke nahi).
#[test]
fn upper_bound_only_range_skips_nulls() {
    let mut e = Env::new(&[
        "kw_make kw_tbl n ( id t_int, x t_int kw_maybe ) kw_key ( id )",
        "kw_make kw_idx n . x",
        "kw_put n ( id, x ) kw_rows (1, kw_nil), (2, kw_nil), (3, 5), (4, 9)",
    ]);
    let (ids, n) = e.scanned("kw_get id kw_from n kw_when x < 7");
    assert_eq!((ids, n), (vec![3], 1));
    // bina filter ke order: Null sabse pehle
    let (ids, n) = e.scanned("kw_get id kw_from n kw_sort x kw_cap 3");
    assert_eq!((ids, n), (vec![1, 2, 3], 3));
}

// Wide partition aur document par bhi ORDER BY.
#[test]
fn order_by_on_wide_and_document() {
    let mut e = Env::new(&[
        "kw_make kw_wide w ( d t_text, ts t_int, v t_int ) kw_part ( d ) kw_clust ( ts )",
        "kw_put w ( d, ts, v ) kw_rows ('a', 1, 9), ('a', 2, 7), ('a', 3, 8)",
        "kw_make kw_doc c",
        "kw_put c ( id, doc ) kw_rows (1, '{\"n\": 2}'), (2, '{\"n\": 10.5}'), (3, '{\"n\": 3}')",
    ]);
    let (ids, n) = e.scanned("kw_get ts kw_from w kw_when d == 'a' kw_sort ts kw_cap 2");
    assert_eq!((ids, n), (vec![1, 2], 2));
    assert_eq!(
        e.ids("kw_get ts kw_from w kw_when d == 'a' kw_sort v"),
        vec![2, 3, 1]
    );
    assert_eq!(
        e.ids("kw_get ts kw_from w kw_when d == 'a' kw_sort ts kw_desc"),
        vec![3, 2, 1]
    );
    assert_eq!(e.ids("kw_get id kw_from c kw_sort n"), vec![1, 3, 2]);
    assert_eq!(
        e.ids("kw_get id kw_from c kw_sort id kw_desc"),
        vec![3, 2, 1]
    );
    assert!(matches!(
        e.try_run("kw_get ts kw_from w kw_when d == 'a' kw_sort nope"),
        Err(ExecError::NoSuchColumn { .. })
    ));
}

// Unique: INVALID error, khuli transaction mein fail statement ka koi asar nahi.
#[test]
fn unique_violation_is_invalid_and_leaves_no_half_row() {
    let mut e = Env::new(&[
        "kw_make kw_tbl u ( id t_int, name t_text ) kw_key ( id )",
        "kw_make kw_unique kw_idx u . name",
        "kw_put u ( id, name ) kw_rows (1, 'neo')",
    ]);
    e.run("kw_begin");
    let err = e
        .try_run("kw_put u ( id, name ) kw_rows (2, 'neo')")
        .unwrap_err();
    assert_eq!(err.kind(), ErrKind::Invalid);
    e.run("kw_commit");
    assert_eq!(e.ids("kw_get id kw_from u"), vec![1]);
}

// Random filter + ORDER BY + limit: index wale database ka nateeja saade Rust oracle jaisa.
#[derive(Debug, Clone)]
struct Cond {
    col: usize,
    op: &'static str,
    value: i64,
}

fn holds(row: &[Option<i64>; 3], c: &Cond) -> bool {
    row[c.col].is_some_and(|v| match c.op {
        "==" => v == c.value,
        "<" => v < c.value,
        "<=" => v <= c.value,
        ">" => v > c.value,
        _ => v >= c.value,
    })
}

const NAMES: [&str; 3] = ["id", "a", "b"];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn planned_queries_match_a_plain_oracle(
        data in prop::collection::vec(
            (prop::option::weighted(0.85, 0i64..5), prop::option::weighted(0.85, 0i64..5)),
            1..40,
        ),
        dirs in (any::<bool>(), any::<bool>()),
        conds in prop::collection::vec(
            (0usize..3, prop_oneof![Just("=="), Just("<"), Just("<="), Just(">"), Just(">=")], -1i64..6)
                .prop_map(|(col, op, value)| Cond { col, op, value }),
            0..4,
        ),
        order in prop::sample::subsequence(vec![(1usize, false), (1, true), (2, false), (2, true)], 0..3),
        limit in prop::option::of(0usize..8),
    ) {
        let word = |desc: bool| if desc { " kw_desc" } else { "" };
        let mut e = Env::new(&["kw_make kw_tbl t ( id t_int, a t_int kw_maybe, b t_int kw_maybe ) kw_key ( id )"]);
        e.run(&format!("kw_make kw_idx t . a{} , b{}", word(dirs.0), word(dirs.1)));
        e.run("kw_make kw_idx t . b");
        let lit = |v: Option<i64>| v.map_or("kw_nil".to_string(), |v| v.to_string());
        let rows: Vec<[Option<i64>; 3]> = data
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| [Some(i as i64), a, b])
            .collect();
        let text: Vec<String> = rows
            .iter()
            .map(|r| format!("({}, {}, {})", lit(r[0]), lit(r[1]), lit(r[2])))
            .collect();
        e.run(&format!("kw_put t ( id, a, b ) kw_rows {}", text.join(",")));

        let mut q = "kw_get id kw_from t".to_string();
        if !conds.is_empty() {
            let parts: Vec<String> = conds
                .iter()
                .map(|c| format!("{} {} {}", NAMES[c.col], c.op, c.value))
                .collect();
            q += &format!(" kw_when {}", parts.join(" kw_and "));
        }
        // ant mein id: poora (deterministic) order
        let mut order = order;
        order.push((0, false));
        let parts: Vec<String> = order
            .iter()
            .map(|&(c, desc)| format!("{}{}", NAMES[c], word(desc)))
            .collect();
        q += &format!(" kw_sort {}", parts.join(" , "));
        if let Some(l) = limit {
            q += &format!(" kw_cap {l}");
        }
        let mut want: Vec<[Option<i64>; 3]> = rows
            .into_iter()
            .filter(|r| conds.iter().all(|c| holds(r, c)))
            .collect();
        // `Option` ka order: None (Null) sabse chhota
        want.sort_by(|x, y| {
            order.iter().fold(std::cmp::Ordering::Equal, |acc, &(c, desc)| {
                acc.then_with(|| {
                    let o = x[c].cmp(&y[c]);
                    if desc { o.reverse() } else { o }
                })
            })
        });
        let want: Vec<i64> = want
            .iter()
            .filter_map(|r| r[0])
            .take(limit.unwrap_or(usize::MAX))
            .collect();
        prop_assert_eq!(e.ids(&q), want, "{}", q);
    }
}
