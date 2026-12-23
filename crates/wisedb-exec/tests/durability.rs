//! Day 40 (executor): session level, table level aur DDL milkar commit ka level tay karte hain.

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{ExecError, Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::{Durability, ModelDb};
use wisedb_storage::{Db, DbOptions, MvccDb};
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
        // Ek ghante ki window: syncer test ke dauran nahi chalta, fsync sirf Strict commit se.
        let db = Db::open_with_options(
            dir.path(),
            DbOptions {
                async_sync_ms: 3_600_000,
                ..DbOptions::default()
            },
        )
        .unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
        let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
        let ex = Executor::new(ModelDb::new(Arc::clone(&mgr)));
        let mut env = Self {
            _dir: dir,
            mgr,
            lang,
            ex,
            s: Session::new(),
        };
        env.run("kw_make kw_tbl plain ( id t_int ) kw_key ( id )");
        env.run("kw_make kw_tbl pay ( id t_int ) kw_key ( id ) kw_durable lv_strict");
        env.run("kw_make kw_tbl views ( id t_int ) kw_key ( id ) kw_durable lv_async");
        env.run("kw_make kw_wide w ( p t_int, v t_int ) kw_part ( p ) kw_durable lv_async");
        env.run("kw_make kw_doc d kw_durable lv_async");
        env
    }

    fn run(&mut self, text: &str) -> QueryResult {
        let op = self.lang.parse(text).unwrap();
        self.ex.execute(&mut self.s, op).unwrap()
    }

    fn syncs(&self) -> u64 {
        self.mgr.engine().inner().metrics().group_syncs
    }

    // Statements chalao aur batao ki fsync hua (Strict) ya nahi (Async).
    fn level(&mut self, statements: &[&str]) -> Durability {
        let before = self.syncs();
        for text in statements {
            self.run(text);
        }
        if self.syncs() > before {
            Durability::Strict
        } else {
            Durability::Async
        }
    }
}

use Durability::{Async, Strict};

#[test]
fn table_option_is_stored_and_applied() {
    let mut e = Env::new();
    for (name, want) in [
        ("plain", None),
        ("pay", Some(Strict)),
        ("views", Some(Async)),
        ("w", Some(Async)),
        ("d", Some(Async)),
    ] {
        let t = e.mgr.begin();
        let schema = ModelDb::new(Arc::clone(&e.mgr))
            .begin()
            .get_table(name)
            .unwrap()
            .unwrap();
        drop(t);
        assert_eq!(schema.durability, want, "{name}");
    }
    assert_eq!(e.level(&["kw_put plain ( id ) kw_rows (1)"]), Strict);
    assert_eq!(e.level(&["kw_put pay ( id ) kw_rows (1)"]), Strict);
    assert_eq!(e.level(&["kw_put views ( id ) kw_rows (1)"]), Async);
    assert_eq!(e.level(&["kw_del kw_from views kw_when id == 1"]), Async);
    assert_eq!(e.level(&["kw_put w ( p, v ) kw_rows (1, 2)"]), Async);
    assert_eq!(e.level(&["kw_put d ( id, doc ) kw_rows (1, '{}')"]), Async);
}

#[test]
fn session_level_applies_but_never_weakens_a_strict_table() {
    let mut e = Env::new();
    e.run("kw_dura lv_async");
    assert_eq!(e.level(&["kw_put plain ( id ) kw_rows (1)"]), Async);
    assert_eq!(e.level(&["kw_kvput 'k' 'v'"]), Async);
    // Table Strict + session Async = Strict.
    assert_eq!(e.level(&["kw_put pay ( id ) kw_rows (1)"]), Strict);
    // Schema badlav hamesha Strict.
    assert_eq!(
        e.level(&["kw_make kw_tbl other ( id t_int ) kw_key ( id )"]),
        Strict
    );
    e.run("kw_dura lv_strict");
    assert_eq!(e.level(&["kw_put views ( id ) kw_rows (2)"]), Strict);
}

#[test]
fn a_transaction_takes_the_strictest_table_it_wrote() {
    let mut e = Env::new();
    assert_eq!(
        e.level(&[
            "kw_begin",
            "kw_put views ( id ) kw_rows (1)",
            "kw_put d ( id, doc ) kw_rows (1, '{}')",
            "kw_commit",
        ]),
        Async
    );
    assert_eq!(
        e.level(&[
            "kw_begin",
            "kw_put views ( id ) kw_rows (2)",
            "kw_put pay ( id ) kw_rows (2)",
            "kw_commit",
        ]),
        Strict
    );
    // Commit ke waqt ka session level lagta hai.
    assert_eq!(
        e.level(&[
            "kw_begin",
            "kw_put plain ( id ) kw_rows (3)",
            "kw_dura lv_async",
            "kw_commit",
        ]),
        Async
    );
}

#[test]
fn request_level_overrides_the_session_level() {
    let mut e = Env::new();
    e.s.durability = Some(Strict);
    e.s.request_durability = Some(Async);
    assert_eq!(e.level(&["kw_put plain ( id ) kw_rows (1)"]), Async);
    e.s.request_durability = None;
    assert_eq!(e.level(&["kw_put plain ( id ) kw_rows (2)"]), Strict);
}

#[test]
fn set_durability_is_refused_inside_an_atomic_batch() {
    let e = Env::new();
    let err =
        e.ex.execute_atomic(vec![Op::SetDurability(Async)], &[])
            .unwrap_err();
    assert!(matches!(err, ExecError::Unsupported(_)), "{err:?}");
}

// Day 40 + Day 41 ka jod: merge write aur conflict-mode badlav bhi table/DDL ka level maanein.
#[test]
fn a_merge_on_a_strict_table_stays_strict_in_an_async_session() {
    let mut e = Env::new();
    e.run("kw_make kw_tbl cs ( id t_int, n t_int ) kw_key ( id ) kw_durable lv_strict");
    e.run("kw_make kw_tbl ca ( id t_int, n t_int ) kw_key ( id ) kw_durable lv_async");
    e.run("kw_put cs ( id, n ) kw_rows (1, 0)");
    e.run("kw_put ca ( id, n ) kw_rows (1, 0)");
    e.run("kw_dura lv_async");
    assert_eq!(
        e.level(&["kw_chg cs kw_set n kw_add 1 kw_when id == 1"]),
        Strict
    );
    assert_eq!(
        e.level(&["kw_chg ca kw_set n kw_add 1 kw_when id == 1"]),
        Async
    );
    // Conflict mode schema badlav hai: hamesha Strict.
    assert_eq!(e.level(&["kw_mode ca md_lww"]), Strict);
}
