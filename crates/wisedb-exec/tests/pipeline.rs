//! `Executor::execute_script`: ek request ke kai statements/transactions pipeline hote hain (Day 39).

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{ExecError, Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    mgr: Arc<TxnManager>,
    lang: Language,
    ex: Executor,
    s: Session,
}

impl Env {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
        let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
        let ex = Executor::new(ModelDb::new(Arc::clone(&mgr)));
        let mut env = Self {
            _dir: dir,
            mgr,
            lang,
            ex,
            s: Session::new(),
        };
        let (_, err) = env.script("kw_make kw_tbl t ( id t_int, v t_int ) kw_key ( id )");
        assert!(err.is_none());
        env
    }

    fn script(&mut self, text: &str) -> (Vec<QueryResult>, Option<ExecError>) {
        let ops = self.lang.parse_script(text).unwrap();
        self.ex.execute_script(&mut self.s, ops)
    }

    fn syncs(&self) -> u64 {
        self.mgr.engine().inner().metrics().group_syncs
    }
}

fn row_count(r: &QueryResult) -> usize {
    match r {
        QueryResult::Rows { rows, .. } => rows.len(),
        other => panic!("Rows chahiye the, mila {other:?}"),
    }
}

// Sau autocommit inserts ek script mein: bahut kam fsync, aur lautne tak sab durable.
#[test]
fn many_statements_in_one_script_share_fsyncs() {
    let mut e = Env::new();
    let text: Vec<String> = (0..100)
        .map(|i| format!("kw_put t ( id, v ) kw_rows ({i}, 1)"))
        .collect();
    let (before, ts) = (e.syncs(), e.mgr.last_committed().0);
    let (results, err) = e.script(&text.join(" ; "));
    assert!(err.is_none(), "{err:?}");
    assert_eq!(results.len(), 100);
    assert_eq!(e.mgr.last_committed().0, ts + 100);
    let used = e.syncs() - before;
    assert!(used <= 5, "100 statements ke liye {used} fsyncs");
}

// Script ke andar har transaction pichhle ke writes dekhta hai (autocommit aur BEGIN..COMMIT dono), bina conflict ke.
#[test]
fn later_transactions_in_a_script_read_earlier_pipelined_writes() {
    let mut e = Env::new();
    let (results, err) = e.script(
        "kw_put t ( id, v ) kw_rows (1, 10) ; \
         kw_get kw_all kw_from t ; \
         kw_begin ; kw_put t ( id, v ) kw_rows (2, 20) ; kw_commit ; \
         kw_begin ; kw_chg t kw_set v == 30 kw_when id == 1 ; kw_get kw_all kw_from t ; kw_commit ; \
         kw_chg t kw_set v == 40 kw_when id == 2 ; \
         kw_get kw_all kw_from t kw_when v == 40",
    );
    assert!(err.is_none(), "{err:?}");
    assert_eq!(row_count(&results[1]), 1);
    assert_eq!(row_count(&results[7]), 2);
    assert_eq!(row_count(results.last().unwrap()), 1);
    assert_eq!(e.mgr.stats().conflicts, 0);
}

// Beech ka statement fail ho: pehle ke nateeje lautte hain, unke commits durable hote hain, aage kuch nahi chalta.
#[test]
fn error_in_the_middle_keeps_earlier_commits() {
    let mut e = Env::new();
    let (results, err) = e.script(
        "kw_put t ( id, v ) kw_rows (1, 1) ; kw_put t ( id, v ) kw_rows (1, 2) ; kw_put t ( id, v ) kw_rows (3, 3)",
    );
    assert_eq!(results.len(), 1);
    assert!(err.is_some());
    let (results, _) = e.script("kw_get kw_all kw_from t");
    let QueryResult::Rows { rows, .. } = &results[0] else {
        panic!("{results:?}");
    };
    assert_eq!(rows, &vec![vec![Datum::Int(1), Datum::Int(1)]]);
}

// Commit ka write fail ho to us statement aur uske baad ka koi nateeja nahi lautta.
#[test]
fn failed_commit_is_reported_at_its_statement() {
    let mut e = Env::new();
    e.mgr.inject_write_failure();
    let (results, err) =
        e.script("kw_put t ( id, v ) kw_rows (1, 1) ; kw_put t ( id, v ) kw_rows (2, 2)");
    assert!(results.is_empty(), "{results:?}");
    assert!(err.is_some());
}

// Statement ka commit_async safal tha par `wait` fail hua (kisi doosre client ka chhota ts fail hua): us statement ka
// nateeja response mein nahi aata, usse pehle wale (read) ka aata hai.
#[test]
fn a_commit_that_fails_while_waiting_truncates_the_results() {
    let mut e = Env::new();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(Some(release_rx));
    let held_ts = e.mgr.last_committed().0 + 1;
    e.mgr.set_before_write_hook(Some(Arc::new(move |ts| {
        if ts == held_ts {
            if let Some(rx) = release_rx.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
    })));
    let mgr = Arc::clone(&e.mgr);
    let other = std::thread::spawn(move || {
        let mut t = mgr.begin();
        t.put(b"other", b"1").unwrap();
        t.commit().is_err()
    });
    let mgr = Arc::clone(&e.mgr);
    let releaser = std::thread::spawn(move || {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
        // Script aakhri `wait` mein atka: ab chhota ts fail karwao.
        while mgr.waiting_commits() == 0 {
            assert!(
                std::time::Instant::now() < end,
                "script wait tak nahi pahunchi"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        mgr.inject_write_failure();
        release_tx.send(()).unwrap();
    });
    // `other` ko `held_ts` milne tak ruko, taaki script ka ts usse bada ho.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while e.mgr.tracked_keys() == 0 {
        assert!(std::time::Instant::now() < end, "other ko ts nahi mila");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (results, err) = e.script("kw_get kw_all kw_from t ; kw_put t ( id, v ) kw_rows (1, 1)");
    assert!(err.is_some());
    assert_eq!(results.len(), 1, "{results:?}");
    releaser.join().unwrap();
    assert!(other.join().unwrap());
}
