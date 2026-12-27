//! Projection pushdown (Kaam C): sirf zaroori columns decode karne se koi nateeja, error ya read tracking na badle.

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{Chunk, ExecError, ExecLimits, Executor, QueryResult, Session, StreamOpts};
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
    // Table `t`: overwritten, deleted, merge ki hui aur NULL wali rows, SSTable aur memtable dono mein.
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
        let mut e = Self {
            _dir: dir,
            lang: Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap(),
            ex: Executor::new(ModelDb::new(mgr)),
            s: Session::new(),
        };
        e.ok("kw_make kw_tbl t ( id t_int, n t_int kw_maybe, s t_text kw_maybe, f t_float, j t_json kw_maybe ) kw_key ( id )");
        let rows: Vec<String> = (0..200)
            .map(|i| {
                let n = if i % 7 == 0 {
                    "kw_nil".into()
                } else {
                    format!("{}", i % 5)
                };
                format!("({i},{n},'text-{i}',{i}.5,'{{\"a\":{{\"b\":{}}}}}')", i % 3)
            })
            .collect();
        e.ok(&format!(
            "kw_put t ( id, n, s, f, j ) kw_rows {}",
            rows.join(",")
        ));
        e.ok("kw_chg t kw_set s == 'changed' kw_when id == 3");
        e.ex.db().manager().engine().inner().flush().unwrap();
        e.ok("kw_del kw_from t kw_when id == 4");
        e.ok("kw_chg t kw_set s == 'again' kw_when id == 5");
        e.ok("kw_chg t kw_set n kw_add 100 kw_when id == 6");
        e
    }

    fn run(&mut self, text: &str) -> Result<QueryResult, ExecError> {
        let op = self
            .lang
            .parse(text)
            .unwrap_or_else(|e| panic!("`{text}`: {e:?}"));
        self.ex.execute(&mut self.s, op)
    }

    fn ok(&mut self, text: &str) -> QueryResult {
        self.run(text).unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }

    fn rows(&mut self, text: &str) -> Vec<Vec<Datum>> {
        match self.ok(text) {
            QueryResult::Rows { rows, .. } => rows,
            other => panic!("{other:?}"),
        }
    }

    // Row key par seedhe bytes: kharab row banane ke liye.
    fn corrupt(&mut self, id: i64, change: impl Fn(&mut Vec<u8>)) {
        let mgr = self.ex.db().manager();
        let mut txn = mgr.begin();
        let table = self.ex.db().begin().get_table("t").unwrap().unwrap();
        let key = wisedb_model::keys::row_key(table.id, &[Datum::Int(id)]).unwrap();
        let mut row = txn.get(&key).unwrap().unwrap().to_vec();
        change(&mut row);
        txn.put(&key, &row).unwrap();
        txn.commit().unwrap();
    }
}

const COLS: [&str; 5] = ["id", "n", "s", "f", "j"];

// Har projection aur filter: seedha, stream aur cursor teeno raaste poori row ke column chunne jaisa hi jawab dein, khuli
// transaction ki apni writes ke saath bhi.
#[test]
fn every_projection_matches_picking_from_full_rows() {
    let mut e = Env::new();
    let filters = [
        "",
        " kw_when n == 2",
        " kw_when s == 'again'",
        " kw_when j.a.b == 1 kw_and f > 20",
    ];
    // ek column, dohra column, ulta kram, aur filter / sort wala column projection se baahar
    let picks: [&[usize]; 6] = [&[0], &[2], &[3, 1], &[2, 2, 0], &[4], &[4, 3, 2, 1, 0]];
    for open_txn in [false, true] {
        if open_txn {
            e.ok("kw_begin");
            e.ok("kw_put t ( id, n, s, f, j ) kw_rows (1000,2,'mine',30.5,'{\"a\":{\"b\":1}}')");
            e.ok("kw_chg t kw_set s == 'mine too' kw_when id == 12");
            e.ok("kw_del kw_from t kw_when id == 17");
        }
        for filter in filters {
            for sort in ["", " kw_sort s kw_desc", " kw_sort f kw_desc kw_cap 9"] {
                let full = e.rows(&format!("kw_get kw_all kw_from t{filter}{sort}"));
                assert!(!full.is_empty(), "{filter}");
                for pick in picks {
                    let names: Vec<&str> = pick.iter().map(|&i| COLS[i]).collect();
                    let text = format!("kw_get {} kw_from t{filter}{sort}", names.join(", "));
                    let want: Vec<Vec<Datum>> = full
                        .iter()
                        .map(|r| pick.iter().map(|&i| r[i].clone()).collect())
                        .collect();
                    assert_eq!(e.rows(&text), want, "`{text}`");
                    let op = e.lang.parse(&text).unwrap();
                    let mut streamed = Vec::new();
                    let opts = StreamOpts {
                        chunk_rows: 7,
                        ..Default::default()
                    };
                    e.ex.execute_stream(&mut e.s, op.clone(), opts, &mut |c| {
                        if let Chunk::Rows { rows, .. } = c {
                            streamed.extend(rows);
                        }
                        true
                    })
                    .unwrap();
                    assert_eq!(streamed, want, "stream `{text}`");
                    if open_txn {
                        continue; // cursor khuli transaction mein nahi khulta
                    }
                    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
                    let mut paged = Vec::new();
                    while !c.is_done() {
                        paged.extend(e.ex.fetch_more(&mut c, 6).unwrap().0);
                    }
                    assert_eq!(paged, want, "cursor `{text}`");
                }
            }
        }
    }
}

// Aggregate: sirf group / argument / filter ke columns decode hote hain, jawab poori rows se haath se nikale jaisa.
#[test]
fn aggregates_match_a_hand_computed_answer() {
    let mut e = Env::new();
    let full = e.rows("kw_get kw_all kw_from t");
    let of = |keep: &dyn Fn(&Vec<Datum>) -> bool| -> Vec<Datum> {
        let kept: Vec<_> = full.iter().filter(|r| keep(r)).collect();
        let sum = kept.iter().filter_map(|r| match r[1] {
            Datum::Int(n) => Some(n),
            _ => None,
        });
        let ns = sum.clone().count() as i64;
        let max = kept.iter().map(|r| r[2].clone()).max().unwrap();
        // saari values NULL hon to SUM bhi NULL
        let sum = if ns == 0 {
            Datum::Null
        } else {
            Datum::Int(sum.sum())
        };
        vec![Datum::Int(kept.len() as i64), Datum::Int(ns), sum, max]
    };
    let calls = "f_count(kw_all), f_count(n), f_sum(n), f_max(s)";
    assert_eq!(
        e.rows(&format!("kw_get {calls} kw_from t")),
        vec![of(&|_| true)]
    );
    assert_eq!(
        e.rows(&format!("kw_get {calls} kw_from t kw_when f > 50")),
        vec![of(&|r| matches!(r[3], Datum::Float(f) if f > 50.0))]
    );
    // JSON path par group; aur NULL group
    let groups = e.rows(&format!("kw_get j.a.b, {calls} kw_from t kw_group j.a.b"));
    let want: Vec<Vec<Datum>> = (0..3)
        .map(|b| {
            let is_b = |r: &Vec<Datum>| r[4] == Datum::Json(serde_json::json!({ "a": { "b": b } }));
            [vec![Datum::Int(b)], of(&is_b)].concat()
        })
        .collect();
    assert_eq!(groups, want);
    let nulls = e.rows(&format!("kw_get n, {calls} kw_from t kw_group n"));
    let first: Vec<Datum> = [vec![Datum::Null], of(&|r| r[1] == Datum::Null)].concat();
    assert_eq!(nulls[0], first);
}

// Expire hui rows projected scan aur count mein bhi nahi.
#[test]
fn expired_rows_stay_hidden() {
    let mut e = Env::new();
    let now = e.ex.db().manager().engine().now();
    e.ok("kw_put t ( id, f ) kw_rows (900,1.0), (901,1.0) kw_ttl 10");
    let count = |e: &mut Env| {
        (
            e.rows("kw_get id kw_from t").len(),
            e.rows("kw_get f_count(kw_all) kw_from t"),
        )
    };
    assert_eq!(count(&mut e), (201, vec![vec![Datum::Int(201)]]));
    e.ex.db()
        .manager()
        .engine()
        .set_clock(Arc::new(move || now + 10_000));
    assert_eq!(count(&mut e), (199, vec![vec![Datum::Int(199)]]));
}

// Kharab row: dhancha toota ho to har projection par error (pehle jaisa). Sirf ek text ke andar ka UTF-8 kharab ho to error
// tab jab wo column maanga jaaye; bina maange wala column ab decode hi nahi hota (ye badla hua vyavhaar hai).
#[test]
fn corrupt_rows_still_fail() {
    // aakhri byte gayab, ya row ke baad ek faltu byte
    let broken: [fn(&mut Vec<u8>); 2] = [|row| row.truncate(row.len() - 1), |row| row.push(0)];
    for change in broken {
        let mut e = Env::new();
        e.corrupt(9, change);
        for q in ["id", "s", "kw_all", "f_sum(n)"] {
            assert!(e.run(&format!("kw_get {q} kw_from t")).is_err(), "{q}");
        }
    }
    let mut e = Env::new();
    e.corrupt(9, |row| {
        let at = row.windows(6).position(|w| w == b"text-9").unwrap();
        row[at] = 0xFF;
    });
    assert!(e.run("kw_get s kw_from t").is_err());
    assert!(e.run("kw_get id kw_from t kw_when s == 'zz'").is_err());
    assert!(e.run("kw_get kw_all kw_from t").is_err());
    assert_eq!(e.rows("kw_get id kw_from t").len(), 199);
}

// `work_mem` wahi ginta hai jo sach mein RAM mein hai: chhota projection kam, poori rows zyada; seema phir bhi lagti hai.
#[test]
fn work_mem_counts_the_projected_rows() {
    let mut e = Env::new();
    // 199 rows x (Vec 24 + 5 x Datum) ~ 37 KB khaali Datum; poori rows (text + json) isse kaafi zyada.
    e.s.limits = ExecLimits {
        work_mem: Some(45_000),
        ..Default::default()
    };
    assert_eq!(e.rows("kw_get id kw_from t").len(), 199);
    assert!(matches!(
        e.run("kw_get kw_all kw_from t"),
        Err(ExecError::WorkMemExceeded(_))
    ));
    e.s.limits.work_mem = Some(10_000);
    assert!(matches!(
        e.run("kw_get id kw_from t"),
        Err(ExecError::WorkMemExceeded(_))
    ));
}

// Column decode na ho tab bhi poori range read set mein: kisi bhi column ka badlav purane read ko stale banata hai.
#[test]
fn projection_does_not_shrink_the_read_set() {
    let mut e = Env::new();
    for q in [
        "kw_get id kw_from t",
        "kw_get f_count(kw_all) kw_from t",
        "kw_get f_sum(n) kw_from t",
    ] {
        let op = e.lang.parse(q).unwrap();
        let (_, checks, _) =
            e.ex.read_checked(ExecLimits::default(), op, usize::MAX)
                .unwrap();
        e.ex.validate_reads(&checks).unwrap();
        // `f` in queries ne maanga hi nahi tha
        e.ok("kw_chg t kw_set f == 1.25 kw_when id == 150");
        assert!(
            matches!(e.ex.validate_reads(&checks), Err(ExecError::StaleRead)),
            "{q}"
        );
        e.ok("kw_chg t kw_set f == 150.5 kw_when id == 150");
    }
}

// Vector search aur update filter se rows padhte hain, par unhe poori row chahiye: jo column filter mein nahi (partition,
// vector, text) wo `Null` ban kar na aaye, na wapas likha jaaye. Bina index, partition wala HNSW aur IVF, stats ke saath bhi.
#[test]
fn vector_search_and_updates_keep_whole_rows() {
    let mut e = Env::new();
    e.ok("kw_make kw_tbl v ( id t_int, team t_text, n t_int, note t_text, e t_vec(2) ) kw_key ( id )");
    let rows: Vec<String> = (0..300)
        .map(|i| {
            format!(
                "({i},'team{}',{},'note-{i}',[{i},{}])",
                i % 3,
                i % 10,
                i % 7
            )
        })
        .collect();
    e.ok(&format!(
        "kw_put v ( id, team, n, note, e ) kw_rows {}",
        rows.join(",")
    ));
    let conds = [
        "n == 4",
        "n < 8",
        "team == 'team1'",
        "team == 'team1' kw_and n > 2",
    ];
    for ddl in [
        "",
        "kw_make kw_ann v . e kw_split_by team",
        "kw_make kw_ann v . e kw_lists kw_count 5 kw_probe 5",
        "kw_analyze v",
    ] {
        if !ddl.is_empty() {
            e.ok(ddl);
        }
        for cond in conds {
            let all = e.rows(&format!("kw_get kw_all kw_from v kw_when {cond}"));
            let ask = format!("kw_near 5 kw_in v . e kw_to [150, 3] kw_when {cond}");
            let QueryResult::Scored { rows, .. } = e.ok(&ask) else {
                panic!("Scored chahiye")
            };
            assert_eq!(rows.len(), 5, "{ddl} {cond}");
            for (row, _) in rows {
                assert!(all.contains(&row), "{ddl} {cond}: {row:?}");
            }
        }
    }
    let mut want = e.rows("kw_get kw_all kw_from v");
    e.ok("kw_chg v kw_set n == 77 kw_when team == 'team2'");
    for row in want
        .iter_mut()
        .filter(|r| r[1] == Datum::Text("team2".into()))
    {
        row[2] = Datum::Int(77);
    }
    assert_eq!(e.rows("kw_get kw_all kw_from v"), want);
}
