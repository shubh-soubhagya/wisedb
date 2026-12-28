//! Day 56: `ANALYZE`, cost-based planner aur `EXPLAIN`. Kasauti: stats se sirf **rasta** badle, nateeja kabhi nahi.

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{ErrKind, ExecError, Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    dir: TempDir,
    lang: Language,
    ex: Executor,
}

fn open(dir: &TempDir) -> Executor {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    Executor::new(ModelDb::new(mgr))
}

impl Env {
    fn new(setup: &[&str]) -> Self {
        let dir = TempDir::new().unwrap();
        let env = Self {
            ex: open(&dir),
            dir,
            lang: Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap(),
        };
        // auto-analyze band: har test tay kare ki stats kab bane (auto wale ka alag test hai)
        env.ex.db().set_auto_analyze_min(u64::MAX);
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

    fn rows(&self, text: &str) -> Vec<Vec<Datum>> {
        match self.auto(text) {
            QueryResult::Rows { rows, .. } => rows,
            other => panic!("{other:?}"),
        }
    }

    // Pehle column ke Int values, sorted (plan badalne par order badal sakta hai).
    fn ids(&self, text: &str) -> Vec<i64> {
        let mut out: Vec<i64> = self
            .rows(text)
            .iter()
            .map(|r| match r[0] {
                Datum::Int(i) => i,
                ref other => panic!("{other:?}"),
            })
            .collect();
        out.sort_unstable();
        out
    }

    // `explain <text>`: (plan, andaazan rows, asli rows).
    fn explain(&self, text: &str) -> (String, Option<i64>, i64) {
        let row = self.rows(&format!("kw_explain {text}")).remove(0);
        match (&row[0], &row[1], &row[2]) {
            (Datum::Text(plan), estimate, Datum::Int(actual)) => (
                plan.clone(),
                match estimate {
                    Datum::Int(e) => Some(*e),
                    _ => None,
                },
                *actual,
            ),
            other => panic!("{other:?}"),
        }
    }

    fn plan(&self, table: &str, cond: &str) -> String {
        self.explain(&format!("kw_get id kw_from {table} kw_when {cond}"))
            .0
    }

    // `n` rows 500 ke batches mein.
    fn fill(&self, head: &str, n: i64, row: impl Fn(i64) -> String) {
        for start in (0..n).step_by(500) {
            let rows: Vec<String> = (start..n.min(start + 500)).map(&row).collect();
            self.auto(&format!("{head} kw_rows {}", rows.join(", ")));
        }
    }
}

// 2000 rows: `kind` 99% 'a' (1% 'rare'), `uid` unique; dono par index.
fn skewed() -> Env {
    let env = Env::new(&[
        "kw_make kw_tbl t (id t_int, kind t_text, uid t_int) kw_key (id)",
        "kw_make kw_idx t . kind",
        "kw_make kw_idx t . uid",
    ]);
    env.fill("kw_put t (id, kind, uid)", 2000, |i| {
        let kind = if i % 100 == 0 { "rare" } else { "a" };
        format!("({i}, '{kind}', {i})")
    });
    env
}

#[test]
fn analyze_makes_the_planner_pick_the_selective_index_or_a_scan() {
    let env = skewed();
    let queries = [
        "kw_get id kw_from t kw_when kind == 'a'",
        "kw_get id kw_from t kw_when kind == 'rare'",
        "kw_get id kw_from t kw_when kind == 'a' kw_and uid == 5",
        "kw_get id kw_from t kw_when uid > 1990",
        "kw_get id kw_from t kw_when uid > 10",
    ];
    let before: Vec<Vec<i64>> = queries.iter().map(|q| env.ids(q)).collect();
    // bina stats: aam value par bhi index (niyam)
    assert_eq!(env.plan("t", "kind == 'a'"), "IndexScan(kind)");

    env.auto("kw_analyze t");

    assert_eq!(env.plan("t", "kind == 'a'"), "SeqScan");
    assert_eq!(env.plan("t", "kind == 'rare'"), "IndexScan(kind)");
    // dono index mein `==` hai: chhota wala jeetna chahiye
    assert_eq!(
        env.plan("t", "kind == 'a' kw_and uid == 5"),
        "IndexScan(uid)"
    );
    assert_eq!(env.plan("t", "uid > 1990"), "IndexScan(uid)");
    assert_eq!(env.plan("t", "uid > 10"), "SeqScan");
    for (q, want) in queries.iter().zip(before) {
        assert_eq!(env.ids(q), want, "{q}");
    }
}

#[test]
fn explain_output_is_stable() {
    let env = skewed();
    let q = "kw_get id kw_from t kw_when kind == 'rare'";
    // stats se pehle andaaza nahi
    assert_eq!(env.explain(q), ("IndexScan(kind)".into(), None, 20));
    env.auto("kw_analyze t");
    let QueryResult::Rows { cols, rows } = env.auto(&format!("kw_explain {q}")) else {
        panic!("rows chahiye");
    };
    assert_eq!(cols, ["plan", "estimated_rows", "actual_rows", "index"]);
    assert_eq!(
        rows,
        vec![vec![
            Datum::Text("IndexScan(kind)".into()),
            Datum::Int(20),
            Datum::Int(20),
            Datum::Null
        ]]
    );
    assert_eq!(
        env.explain("kw_get id kw_from t kw_when id == 7"),
        ("PkGet".into(), Some(1), 1)
    );
    assert_eq!(
        env.explain("kw_get id kw_from t kw_cap 3"),
        ("SeqScan".into(), Some(3), 3)
    );
    assert_eq!(
        env.explain("kw_get id kw_from t kw_when id > 1989 kw_sort uid kw_desc"),
        // histogram ka bucket ~31 rows ka hai, isliye range ka andaaza mota
        ("Sort(PkRange)".into(), Some(16), 10)
    );
    // `or` / `not` ka andaaza bhi column stats se
    let (_, estimate, actual) =
        env.explain("kw_get id kw_from t kw_when kind == 'rare' kw_or uid == 3");
    assert_eq!((estimate, actual), (Some(21), 21));

    // explain sirf read ka: andar likhne wala statement parse hi nahi hota
    assert!(env
        .lang
        .parse("kw_explain kw_del kw_from t kw_when id == 1")
        .is_err());
    let Err(e) = env.ex.execute(
        &mut Session::new(),
        wisedb_lang::Op::Explain(Box::new(wisedb_lang::Op::Begin)),
    ) else {
        panic!("fail hona tha");
    };
    assert_eq!(e.kind(), ErrKind::Invalid, "{e}");
}

#[test]
fn a_composite_pk_prefix_is_called_pk_prefix() {
    let env = Env::new(&["kw_make kw_tbl f (a t_int, b t_int) kw_key (a, b)"]);
    env.auto("kw_put f (a, b) kw_rows (1, 1), (1, 2), (2, 1)");
    let plan = env.explain("kw_get a kw_from f kw_when a == 1");
    assert_eq!(plan, ("PkPrefix".into(), None, 2));
}

#[test]
fn a_very_common_json_value_is_scanned_and_a_rare_one_uses_the_inverted_index() {
    let env = Env::new(&["kw_make kw_doc d", "kw_make kw_inv d . tag"]);
    env.fill("kw_put d (id, doc)", 2000, |i| {
        let tag = if i % 100 == 0 { "rare" } else { "common" };
        format!("({i}, '{{\"tag\": \"{tag}\"}}')")
    });
    let common = env.ids("kw_get id kw_from d kw_when tag == 'common'");
    assert_eq!(env.plan("d", "tag == 'common'"), "InvertedIndex");
    env.auto("kw_analyze d");
    assert_eq!(env.plan("d", "tag == 'common'"), "DocScan");
    assert_eq!(env.plan("d", "tag == 'rare'"), "InvertedIndex");
    assert_eq!(
        env.explain("kw_get id kw_from d kw_when tag == 'rare'"),
        ("InvertedIndex".into(), Some(20), 20)
    );
    assert_eq!(
        env.ids("kw_get id kw_from d kw_when tag == 'common'"),
        common
    );
}

#[test]
fn a_selective_inverted_index_beats_a_common_secondary_index() {
    let env = Env::new(&[
        "kw_make kw_tbl r (id t_int, kind t_text, meta t_json) kw_key (id)",
        "kw_make kw_idx r . kind",
        "kw_make kw_inv r . meta",
    ]);
    env.fill("kw_put r (id, kind, meta)", 1000, |i| {
        let tag = if i % 200 == 0 { "x" } else { "y" };
        format!("({i}, 'a', '{{\"tag\": \"{tag}\"}}')")
    });
    let cond = "kind == 'a' kw_and meta.tag == 'x'";
    assert_eq!(env.plan("r", cond), "IndexScan(kind)");
    env.auto("kw_analyze r");
    assert_eq!(env.plan("r", cond), "InvertedIndex");
    let ids = env.ids(&format!("kw_get id kw_from r kw_when {cond}"));
    assert_eq!(ids, [0, 200, 400, 600, 800]);
}

// Nearest ka jawab: (id, distance).
fn near(env: &Env, text: &str) -> Vec<(i64, f32)> {
    let QueryResult::Scored { rows, .. } = env.auto(text) else {
        panic!("Scored chahiye")
    };
    rows.iter()
        .map(|(row, d)| match row[0] {
            Datum::Int(i) => (i, *d),
            ref other => panic!("{other:?}"),
        })
        .collect()
}

// Bikhra hua 4d point.
fn point(i: i64) -> String {
    let x = |m: i64| (i * m + 13) % 101;
    format!("[{}, {}, {}, {}]", x(37), x(59), x(71), x(89))
}

#[test]
fn hybrid_strategy_follows_selectivity() {
    let env = Env::new(&[
        "kw_make kw_tbl v (id t_int, n t_int, c t_int, e t_vec(4)) kw_key (id)",
        "kw_make kw_idx v . c",
        // wahi data, bina vector index: hamesha exact
        "kw_make kw_tbl w (id t_int, n t_int, c t_int, e t_vec(4)) kw_key (id)",
    ]);
    for table in ["v", "w"] {
        env.fill(&format!("kw_put {table} (id, n, c, e)"), 3000, |i| {
            // aakhri 20% rows baaki sab se bahut door
            let e = if i < 2400 {
                point(i)
            } else {
                format!("[{i}, 900, 900, {}]", i % 7)
            };
            format!("({i}, {i}, {}, {e})", i64::from(i % 300 == 0))
        });
    }
    env.auto("kw_make kw_ann v . e");
    // Plan dekho, aur saath mein jawab ko exact se milao.
    let plan = |cond: &str| {
        let ask = |table: &str| {
            format!("kw_near 3 kw_in {table} . e kw_to [50, 50, 50, 50] kw_when {cond}")
        };
        let (got, want) = (near(&env, &ask("v")), near(&env, &ask("w")));
        assert_eq!(got.len(), want.len(), "{cond}");
        let far = |rows: &[(i64, f32)]| rows.last().map_or(0.0, |r| r.1);
        assert!(far(&got) <= far(&want) * 1.2, "{cond}: {got:?} {want:?}");
        env.explain(&ask("v")).0
    };
    // bina stats: matching rows ki list, phir asli ginti se
    near(&env, "kw_near 3 kw_in v . e kw_to [1, 1, 1, 1]");
    assert_eq!(plan("n < 1200"), "Nearest[FilteredAnn] filter=SeqScan");
    assert_eq!(plan("n < 50"), "Nearest[PreFilter] filter=SeqScan");
    env.auto("kw_analyze v");
    // bahut rows maanti hain: list banana hi mehnga
    assert_eq!(plan("n < 1200"), "Nearest[PostFilter] filter=RowCheck");
    assert_eq!(plan("c == 0"), "Nearest[PostFilter] filter=RowCheck");
    // Stats PostFilter kehte hain, par ye 20% rows query se door hain: list wale raaste par lautna hai.
    let far = plan("n >= 2400");
    assert!(
        far.starts_with("Nearest[FilteredAnn]") || far.starts_with("Nearest[Acorn]"),
        "{far}"
    );
    // kam rows, index se
    assert_eq!(plan("c == 1"), "Nearest[PreFilter] filter=IndexScan(c)");
    assert_eq!(plan("id < 20"), "Nearest[PreFilter] filter=PkRange");
    // Purane stats: ab c == 1 wali ek bhi nahi bachi, aur sab n bade ho gaye. Jawab phir bhi poora.
    env.auto("kw_del kw_from v kw_when n < 2990");
    env.auto("kw_del kw_from w kw_when n < 2990");
    plan("n < 2995");
    plan("c == 0");
    plan("c == 1");
    // Galat filter ki galti har raaste par dikhe.
    let mut s = Session::new();
    for cond in ["nope == 1", "n == 'x'"] {
        let ask = format!("kw_near 3 kw_in v . e kw_to [1, 1, 1, 1] kw_when {cond}");
        assert!(env.run(&mut s, &ask).is_err(), "{cond}");
    }
}

// Day 64: IVF index DDL se: bina filter, filter ke saath (har planner raasta), stats se pehle aur baad. `kw_probe` saari
// lists ho to jawab bina index wali table jaisa hi.
#[test]
fn an_ivf_index_answers_like_an_exact_search() {
    let env = Env::new(&[
        "kw_make kw_tbl v (id t_int, n t_int, c t_int, e t_vec(4)) kw_key (id)",
        "kw_make kw_idx v . c",
        "kw_make kw_tbl w (id t_int, n t_int, c t_int, e t_vec(4)) kw_key (id)",
    ]);
    for table in ["v", "w"] {
        env.fill(&format!("kw_put {table} (id, n, c, e)"), 3000, |i| {
            format!("({i}, {i}, {}, {})", i64::from(i % 300 == 0), point(i))
        });
    }
    let ask = |table: &str, cond: &str| {
        let cond = if cond.is_empty() {
            String::new()
        } else {
            format!("kw_when {cond}")
        };
        format!("kw_near 5 kw_in {table} . e kw_to [50, 50, 50, 50] {cond}")
    };
    let check = |plans: &[(&str, &str)]| {
        for (cond, plan) in plans {
            let (got, want) = (near(&env, &ask("v", cond)), near(&env, &ask("w", cond)));
            assert_eq!(got, want, "{cond}");
            let (used, _, _) = env.explain(&ask("v", cond));
            assert!(used.starts_with(plan), "{cond}: {used}");
        }
    };
    env.auto("kw_make kw_ann v . e kw_lists kw_count 30 kw_probe 30");
    let conds = ["", "n < 1200", "n < 3", "c == 0", "c == 1", "n > 5000"];
    check(&conds.map(|c| (c, "Nearest")));
    env.auto("kw_analyze v");
    check(&conds.map(|c| (c, "Nearest")));
    check(&[
        ("c == 0", "Nearest[PostFilter]"),
        ("c == 1", "Nearest[PreFilter]"),
    ]);
    // Recall target: `nprobe` khud chuna jaata hai, aur default bhi theek chalta hai.
    for ddl in ["kw_recall 100", "kw_count 30", ""] {
        env.auto(&format!("kw_make kw_ann v . e kw_lists {ddl}"));
        assert_eq!(near(&env, &ask("v", "")).len(), 5);
        assert_eq!(near(&env, &ask("v", "c == 1")).len(), 5);
    }
    let mut s = Session::new();
    for bad in [
        "kw_count 0",
        "kw_probe 0",
        "kw_recall 101",
        "kw_probe 3 kw_recall 90",
    ] {
        let ddl = format!("kw_make kw_ann v . e kw_lists {bad}");
        assert!(env.run(&mut s, &ddl).is_err(), "{bad}");
    }
}

// Day 65: DiskANN index DDL se. Beam poori table jitni: jawab bina index wali table jaisa, har planner raaste par; default
// beam par bhi ginti poori aur filter sahi.
#[test]
fn a_disk_ann_index_answers_like_an_exact_search() {
    let env = Env::new(&[
        "kw_make kw_tbl v (id t_int, n t_int, c t_int, e t_vec(4)) kw_key (id)",
        "kw_make kw_idx v . c",
        "kw_make kw_tbl w (id t_int, n t_int, c t_int, e t_vec(4)) kw_key (id)",
    ]);
    for table in ["v", "w"] {
        env.fill(&format!("kw_put {table} (id, n, c, e)"), 3000, |i| {
            format!("({i}, {i}, {}, {})", i64::from(i % 300 == 0), point(i))
        });
    }
    let ask = |table: &str, cond: &str| {
        let cond = if cond.is_empty() {
            String::new()
        } else {
            format!("kw_when {cond}")
        };
        format!("kw_near 5 kw_in {table} . e kw_to [50, 50, 50, 50] {cond}")
    };
    let conds = ["", "n < 1200", "n < 3", "c == 0", "c == 1", "n > 5000"];
    for (ddl, all) in [("kw_m 16 kw_ef 3000", true), ("", false)] {
        env.auto(&format!("kw_make kw_ann v . e kw_on_disk {ddl}"));
        for stats in [false, true] {
            if stats {
                env.auto("kw_analyze v");
            }
            for cond in conds {
                let (got, want) = (near(&env, &ask("v", cond)), near(&env, &ask("w", cond)));
                assert_eq!(got.len(), want.len(), "{ddl} {cond}");
                if all {
                    assert_eq!(got, want, "{cond}");
                }
                let (used, _, _) = env.explain(&ask("v", cond));
                assert!(used.starts_with("Nearest"), "{cond}: {used}");
            }
        }
    }
    let mut s = Session::new();
    for bad in ["kw_m 1", "kw_ef 0", "kw_m 100000"] {
        let ddl = format!("kw_make kw_ann v . e kw_on_disk {bad}");
        assert!(env.run(&mut s, &ddl).is_err(), "{bad}");
    }
}

#[test]
fn a_partitioned_vector_index_is_used_for_its_column() {
    let env = Env::new(&[
        "kw_make kw_tbl v (id t_int, team t_text, f t_float, n t_int, e t_vec(4)) kw_key (id)",
        "kw_make kw_tbl w (id t_int, team t_text, f t_float, n t_int, e t_vec(4)) kw_key (id)",
    ]);
    for table in ["v", "w"] {
        env.fill(&format!("kw_put {table} (id, team, f, n, e)"), 1500, |i| {
            let team = if i % 3 == 0 { "a" } else { "b" };
            format!("({i}, '{team}{}', {}.0, {i}, {})", i % 2, i % 4, point(i))
        });
    }
    let ask = |table: &str, cond: &str| {
        format!("kw_near 5 kw_in {table} . e kw_to [50, 50, 50, 50] kw_when {cond}")
    };
    let check = |conds: &[(&str, &str)]| {
        for (cond, plan) in conds {
            let (got, want) = (near(&env, &ask("v", cond)), near(&env, &ask("w", cond)));
            assert_eq!(got, want, "{cond}");
            let (used, _, _) = env.explain(&ask("v", cond));
            assert!(used.starts_with(plan), "{cond}: {used}");
        }
    };
    env.auto("kw_make kw_ann v . e kw_split_by team");
    let teams = [
        ("team == 'a0'", "Nearest[Partition]"),
        ("team == 'b1' kw_and n < 700", "Nearest[Partition]"),
        ("team == 'koi nahi'", "Nearest[Partition]"),
        // do teams ek saath: ek partition kaafi nahi
        ("team == 'a0' kw_or team == 'b1'", "Nearest["),
        ("n < 700", "Nearest["),
    ];
    check(&teams); // bina stats
    env.auto("kw_analyze v");
    check(&teams);
    // Float: 0.0 aur -0.0 barabar hain par alag groups; Int literal Float column par.
    env.auto("kw_put v (id, team, f, n, e) kw_rows (9000, 'a0', -0.0, 1, [50, 50, 50, 50])");
    env.auto("kw_put w (id, team, f, n, e) kw_rows (9000, 'a0', -0.0, 1, [50, 50, 50, 50])");
    env.auto("kw_make kw_ann v . e kw_split_by f");
    check(&[("f == 2", "Nearest[Partition]"), ("f == 0", "Nearest[")]);

    let mut s = Session::new();
    for bad in [
        "kw_make kw_ann v . e kw_split_by nope",
        "kw_make kw_ann v . e kw_split_by e",
        "kw_make kw_ann v . e kw_recall 95 kw_split_by team",
    ] {
        assert!(env.run(&mut s, bad).is_err(), "{bad}");
    }
}

#[test]
fn auto_analyze_runs_in_the_background_after_enough_changes() {
    let env = Env::new(&["kw_make kw_tbl a (id t_int) kw_key (id)"]);
    env.ex.db().set_auto_analyze_min(10);
    let all = "kw_get id kw_from a";
    let put = |from: i64, n: i64| env.fill("kw_put a (id)", n, |i| format!("({})", from + i));
    put(0, 9);
    env.ex.db().wait_auto_analyze();
    assert_eq!(env.explain(all).1, None, "seema se kam: stats nahi");
    put(9, 491);
    env.ex.db().wait_auto_analyze();
    assert_eq!(env.explain(all).1, Some(500));
    // 500 ka 10% = 50: 30 badlav par purane stats hi
    put(500, 30);
    env.ex.db().wait_auto_analyze();
    assert_eq!(env.explain(all).1, Some(500));
    put(530, 30);
    env.ex.db().wait_auto_analyze();
    assert_eq!(env.explain(all).1, Some(560));
}

#[test]
fn analyze_is_transactional_persisted_and_dropped_with_its_table() {
    let mut env = Env::new(&["kw_make kw_tbl p (id t_int, n t_int) kw_key (id)"]);
    env.auto("kw_put p (id, n) kw_rows (1, 0), (2, 0)");
    let all = "kw_get id kw_from p";

    // rollback: stats nahi
    let mut s = Session::new();
    env.ok(&mut s, "kw_begin");
    env.ok(&mut s, "kw_analyze p");
    env.ok(&mut s, "kw_rollback");
    assert_eq!(env.explain(all).1, None);

    // ANALYZE ka scan read set mein nahi: usi transaction ka blind merge blind hi rehta hai, to saath chalta merge
    // commit ho jaaye tab bhi Conflict nahi
    let add = "kw_chg p kw_set n kw_add 1 kw_when id == 1";
    env.ok(&mut s, "kw_begin");
    env.ok(&mut s, "kw_analyze p");
    env.ok(&mut s, add);
    env.auto(add);
    env.ok(&mut s, "kw_commit");
    assert_eq!(
        env.rows("kw_get n kw_from p kw_when id == 1")[0][0],
        Datum::Int(2)
    );
    assert_eq!(env.explain(all).1, Some(2));

    // dobara kholne par bhi
    drop(s);
    let spare = TempDir::new().unwrap();
    env.ex = open(&spare);
    env.ex = open(&env.dir);
    assert_eq!(env.explain(all).1, Some(2));

    let id = {
        let txn = env.ex.db().begin();
        txn.get_table("p").unwrap().unwrap()
    };
    assert!(env.ex.db().table_stats(&id).is_some());
    env.auto("kw_drop kw_tbl p");
    assert!(env.ex.db().table_stats(&id).is_none());
}

#[test]
fn wide_tables_can_be_analyzed() {
    let env =
        Env::new(&["kw_make kw_wide w (u t_int, ts t_int, x t_int) kw_part (u) kw_clust (ts)"]);
    env.auto("kw_put w (u, ts, x) kw_rows (1, 1, 1), (1, 2, 2), (2, 1, 3)");
    env.auto("kw_analyze w");
    let txn = env.ex.db().begin();
    let schema = txn.get_table("w").unwrap().unwrap();
    assert_eq!(env.ex.db().table_stats(&schema).unwrap().rows, 3);
}

#[test]
fn a_cached_schema_never_leaks_into_an_older_snapshot() {
    let env = Env::new(&["kw_make kw_tbl c (id t_int, n t_int) kw_key (id)"]);
    let old = env.ex.db().begin();
    assert!(old.get_table("c").unwrap().unwrap().indexes.is_empty());
    env.auto("kw_make kw_idx c . n");
    // naya snapshot naya schema, purana snapshot purana
    let new = env.ex.db().begin();
    assert_eq!(new.get_table("c").unwrap().unwrap().indexes.len(), 1);
    assert!(old.get_table("c").unwrap().unwrap().indexes.is_empty());
    assert_eq!(new.get_table("c").unwrap().unwrap().indexes.len(), 1);
}

#[test]
fn plans_chosen_by_cost_see_rows_locked_in_this_transaction() {
    let env = skewed();
    env.auto("kw_analyze t");
    let mut s = Session::new();
    env.ok(&mut s, "kw_begin");
    // snapshot ke baad doosra session row badalta hai, phir ye transaction use lock karti hai
    env.auto("kw_chg t kw_set kind == 'zzz' kw_when id == 7");
    env.ok(&mut s, "kw_hold kw_all kw_from t kw_when id == 7");
    // SeqScan (cost ne chuna) locked row ki abhi ki value dekhta hai
    let q = "kw_get id kw_from t kw_when kind == 'a' kw_or kind == 'zzz'";
    let QueryResult::Rows { rows, .. } = env.ok(&mut s, q) else {
        panic!("rows chahiye");
    };
    assert_eq!(rows.len(), 1980);
}

#[test]
fn explain_works_with_bound_parameters() {
    let env = Env::new(&["kw_make kw_tbl q (id t_int) kw_key (id)"]);
    env.auto("kw_put q (id) kw_rows (1), (2)");
    let prepared = env
        .lang
        .prepare("kw_explain kw_get id kw_from q kw_when id == kw_arg")
        .unwrap();
    let op = env
        .lang
        .bind(&prepared, &[Datum::Int(2)])
        .unwrap()
        .remove(0);
    let QueryResult::Rows { rows, .. } = env.ex.execute(&mut Session::new(), op).unwrap() else {
        panic!("rows chahiye");
    };
    assert_eq!(rows[0][0], Datum::Text("PkGet".into()));
    assert_eq!(rows[0][2], Datum::Int(1));
}
