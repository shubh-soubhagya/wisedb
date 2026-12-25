//! Day 42: row locks, poore text -> parse -> execute raaste se (test language ke words).

use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_exec::{ErrKind, ExecError, Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::{Db, DbOptions, MvccDb, SyncMode};
use wisedb_txn::TxnManager;

const LANG: &str = include_str!("../../../lang/test.lang.toml");

struct Env {
    mgr: Arc<TxnManager>,
    lang: Language,
    ex: Executor,
}

impl Env {
    // `t` table, ek row (id=1, n=0).
    fn counter(dir: &TempDir) -> Self {
        let options = DbOptions {
            sync_mode: SyncMode::OsDecides,
            ..DbOptions::default()
        };
        let db = Db::open_with_options(dir.path(), options).unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
        mgr.set_lock_wait(Duration::from_secs(30));
        let env = Self {
            lang: Language::from_toml(LANG).unwrap(),
            ex: Executor::new(ModelDb::new(Arc::clone(&mgr))),
            mgr,
        };
        env.auto("kw_make kw_tbl t ( id t_int, n t_int ) kw_key ( id )");
        env.auto("kw_put t ( id, n ) kw_rows (1, 0)");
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

    // `kw_get` / `kw_hold` ka pehla column, saari rows.
    fn ints(&self, s: &mut Session, text: &str) -> Vec<i64> {
        match self.ok(s, text) {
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

    fn n(&self) -> i64 {
        self.ints(&mut Session::new(), "kw_get n kw_from t kw_when id == 1")[0]
    }

    // Khuli transaction wala session.
    fn begun(&self) -> Session {
        let mut s = Session::new();
        self.ok(&mut s, BEGIN);
        s
    }

    fn until_waiting(&self, n: u64) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.mgr.lock_stats().waiting != n {
            assert!(
                Instant::now() < end,
                "waiting = {:?}",
                self.mgr.lock_stats()
            );
            std::thread::yield_now();
        }
    }
}

const BEGIN: &str = "kw_begin";
const COMMIT: &str = "kw_commit";
const HOLD: &str = "kw_hold n kw_from t kw_when id == 1";

fn set_n(n: i64) -> String {
    format!("kw_chg t kw_set n == {n} kw_when id == 1")
}

// 16 threads x 100: lock -> padho -> likho. 0 conflicts, jod sahi.
#[test]
fn locked_counter_increments_have_no_conflicts() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                for _ in 0..100 {
                    let mut s = env.begun();
                    let n = env.ints(&mut s, HOLD)[0];
                    env.ok(&mut s, &set_n(n + 1));
                    env.ok(&mut s, COMMIT);
                }
            });
        }
    });
    assert_eq!(env.n(), 1600);
    assert_eq!(env.mgr.stats().conflicts, 0);
}

// Lock khuli transaction mein hi; wide-column par abhi nahi.
#[test]
fn lock_needs_a_transaction_and_a_supported_table() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    let auto = env.run(&mut Session::new(), HOLD);
    assert!(matches!(auto, Err(ExecError::NoTransaction)), "{auto:?}");
    env.auto("kw_make kw_wide w ( p t_int, c t_int, v t_int ) kw_part ( p ) kw_clust ( c )");
    let mut s = env.begun();
    let wide = env.run(&mut s, "kw_hold v kw_from w kw_when p == 1");
    assert!(matches!(wide, Err(ExecError::Unsupported(_))), "{wide:?}");
    // Raft / atomic batch mein row lock nahi.
    let op = env.lang.parse(HOLD).unwrap();
    assert!(matches!(
        env.ex.execute_atomic(vec![op], &[]),
        Err(ExecError::Unsupported(_))
    ));
}

// Lock lautata hai abhi ki value, aur filter abhi ki row par dobara lagta hai.
#[test]
fn lock_returns_current_rows_and_rechecks_the_filter() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    let mut a = env.begun();
    let mut b = env.begun();
    env.auto(&set_n(7));
    assert_eq!(env.ints(&mut a, "kw_get n kw_from t"), [0], "snapshot");
    assert!(env
        .ints(&mut b, "kw_hold n kw_from t kw_when n == 0")
        .is_empty());
    assert_eq!(env.ints(&mut a, "kw_get n kw_from t"), [0]);
    env.ok(&mut b, COMMIT);
    assert_eq!(env.ints(&mut a, HOLD), [7]);
    // Lock ke baad aam `kw_get` bhi wahi dikhata hai.
    assert_eq!(env.ints(&mut a, "kw_get n kw_from t"), [7]);
    env.ok(&mut a, &set_n(8));
    env.ok(&mut a, COMMIT);
    assert_eq!(env.n(), 8);
}

// Bina lock wale auto-commit writers: rukte hain, aur conflict client tak nahi pahunchta.
#[test]
fn autocommit_writers_wait_for_the_lock_and_succeed() {
    for writer in [
        set_n(100),
        "kw_chg t kw_set n kw_add 1 kw_when id == 1".to_string(),
    ] {
        let dir = TempDir::new().unwrap();
        let env = Env::counter(&dir);
        let mut holder = env.begun();
        env.ints(&mut holder, HOLD);
        std::thread::scope(|scope| {
            let other = scope.spawn(|| env.run(&mut Session::new(), &writer));
            env.until_waiting(1);
            env.ok(&mut holder, &set_n(10));
            env.ok(&mut holder, COMMIT);
            other.join().unwrap().unwrap();
        });
        let want = if writer.contains("kw_add") { 11 } else { 100 };
        assert_eq!(env.n(), want, "{writer}");
    }
}

// Indexed (aur unique) column: lock ke baad likhne par index keys par bhi conflict nahi, aur index sahi.
#[test]
fn locked_rows_update_their_indexes_from_current_data() {
    for unique in ["", "kw_unique "] {
        let dir = TempDir::new().unwrap();
        let env = Env::counter(&dir);
        env.auto(&format!("kw_make {unique}kw_idx t . n"));
        let mut a = env.begun();
        env.auto(&set_n(5));
        assert_eq!(env.ints(&mut a, HOLD), [5]);
        env.ok(&mut a, &set_n(6));
        env.ok(&mut a, COMMIT);
        let find = |n: i64| {
            env.ints(
                &mut Session::new(),
                &format!("kw_get id kw_from t kw_when n == {n}"),
            )
        };
        assert_eq!((find(0), find(5), find(6)), (vec![], vec![], vec![1]));
        // Delete bhi usi tarah.
        let mut d = env.begun();
        env.auto(&set_n(9));
        env.ints(&mut d, HOLD);
        env.ok(&mut d, "kw_del kw_from t kw_when id == 1");
        env.ok(&mut d, COMMIT);
        assert!(find(9).is_empty());
    }
}

// Deadlock: victim ki poori transaction rollback, doosra aage badhta hai.
#[test]
fn deadlock_victim_is_rolled_back() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    env.auto("kw_put t ( id, n ) kw_rows (2, 0)");
    let hold = |id| format!("kw_hold n kw_from t kw_when id == {id}");
    let mut big = env.begun();
    env.ok(&mut big, &set_n(1));
    env.ints(&mut big, &hold(1));
    let mut small = env.begun();
    env.ints(&mut small, &hold(2));
    std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            env.ints(&mut big, &hold(2));
            env.ok(&mut big, COMMIT);
        });
        env.until_waiting(1);
        let lost = env.run(&mut small, &hold(1)).unwrap_err();
        assert_eq!(lost.kind(), ErrKind::Conflict, "{lost}");
        assert!(!small.in_transaction());
        other.join().unwrap();
    });
    assert_eq!(env.n(), 1);
}

// Document rows bhi lock hoti hain.
#[test]
fn documents_can_be_locked() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    env.auto("kw_make kw_doc d");
    env.auto(r#"kw_put d ( id, doc ) kw_rows (1, "{\"a\":1}")"#);
    let mut a = env.begun();
    env.ok(&mut a, "kw_hold kw_all kw_from d kw_when id == 1");
    let writer = r#"kw_put d ( id, doc ) kw_rows (1, "{\"a\":2}")"#;
    std::thread::scope(|scope| {
        let other = scope.spawn(|| env.run(&mut Session::new(), writer));
        env.until_waiting(1);
        env.ok(&mut a, COMMIT);
        other.join().unwrap().unwrap();
    });
}

// Ek request mein poora script (pipelined commits): lock agle statement tak, aur agla txn pichhla dekhta hai.
#[test]
fn a_pipelined_script_can_lock() {
    let dir = TempDir::new().unwrap();
    let env = Env::counter(&dir);
    let script = format!("{BEGIN}; {HOLD}; {}; {COMMIT};", set_n(1));
    let script = format!("{script} {BEGIN}; {HOLD}; {COMMIT};");
    let ops = env.lang.parse_script(&script).unwrap();
    let (results, error) = env.ex.execute_script(&mut Session::new(), ops);
    assert!(error.is_none(), "{error:?}");
    assert!(matches!(&results[5], QueryResult::Rows { rows, .. } if rows[0][0] == Datum::Int(1)));
    assert!(!env.mgr.has_row_locks());
}

// ---- Decision 0055: ek script wali transaction pichhle fsync ke peeche lock pakad kar nahi rukti ----

// Har write par fsync wala env, aur `n` ko 7 karne wala ek commit jo abhi durable NAHI (handle `wait` nahi hua).
fn env_with_pending_write(dir: &TempDir) -> (Env, wisedb_model::ModelCommitHandle) {
    let db = Db::open(dir.path()).unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
    let env = Env {
        lang: Language::from_toml(LANG).unwrap(),
        ex: Executor::new(ModelDb::new(Arc::clone(&mgr))),
        mgr,
    };
    env.auto("kw_make kw_tbl t ( id t_int, n t_int ) kw_key ( id )");
    env.auto("kw_put t ( id, n ) kw_rows (1, 0)");
    let mut txn = env.ex.db().begin();
    let schema = txn.get_table("t").unwrap().unwrap();
    txn.upsert_row(&schema, vec![Datum::Int(1), Datum::Int(7)])
        .unwrap();
    let pending = txn.commit_async().unwrap();
    assert!(env.mgr.last_committed() < pending.ts());
    (env, pending)
}

// Script rollback par khatam hoti hai (apna koi commit nahi): tab bhi padhi hui value jawab se pehle durable ho.
#[test]
fn script_results_wait_for_the_commit_they_read_under_a_lock() {
    for end in ["kw_rollback", COMMIT] {
        let dir = TempDir::new().unwrap();
        let (env, pending) = env_with_pending_write(&dir);
        let ops = [BEGIN, HOLD, end]
            .iter()
            .map(|t| env.lang.parse(t).unwrap())
            .collect();
        let mut s = Session::new();
        let (results, error) = env.ex.execute_script(&mut s, ops);
        assert!(error.is_none(), "{error:?}");
        match &results[1] {
            QueryResult::Rows { rows, .. } => assert_eq!(rows[0], vec![Datum::Int(7)]),
            other => panic!("{other:?}"),
        }
        assert!(env.mgr.last_committed() >= pending.ts(), "{end}");
        pending.wait().unwrap();
    }
}

// Script khuli transaction chhod kar lautti hai: jawab durable, aur aage ke akele statements aam tareeke se rukte hain.
#[test]
fn a_transaction_left_open_by_a_script_stops_deferring() {
    let dir = TempDir::new().unwrap();
    let (env, pending) = env_with_pending_write(&dir);
    env.auto("kw_put t ( id, n ) kw_rows (2, 0)");
    let mut s = Session::new();
    let ops = vec![
        env.lang.parse(BEGIN).unwrap(),
        env.lang.parse(HOLD).unwrap(),
    ];
    let (_, error) = env.ex.execute_script(&mut s, ops);
    assert!(error.is_none(), "{error:?}");
    assert!(env.mgr.last_committed() >= pending.ts());
    pending.wait().unwrap();
    let mut txn = env.ex.db().begin();
    let schema = txn.get_table("t").unwrap().unwrap();
    txn.upsert_row(&schema, vec![Datum::Int(2), Datum::Int(9)])
        .unwrap();
    let later = txn.commit_async().unwrap();
    let seen = env.ints(&mut s, "kw_hold n kw_from t kw_when id == 2");
    assert_eq!(seen, vec![9]);
    assert!(env.mgr.last_committed() >= later.ts());
    later.wait().unwrap();
}
