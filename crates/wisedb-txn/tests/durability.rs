//! Day 40 (txn): level ka faisla, Async commit ki visibility, aur crash (process turant khatam) ke baad kya bachta hai.

use std::process::Command;
use std::sync::Arc;

use tempfile::TempDir;
use wisedb_storage::{Db, DbOptions, MvccDb};
use wisedb_txn::{Durability, TxnManager};

use Durability::{Async, Strict};

// Ek ghanta: background syncer test ke dauran kabhi nahi chalta.
const NEVER: u64 = 3_600_000;
// Crash test ka child isi env var se apna data dir leta hai.
const CHILD_DIR: &str = "WISEDB_DURABILITY_CHILD_DIR";

fn open(path: &std::path::Path) -> Arc<TxnManager> {
    let db = Db::open_with_options(
        path,
        DbOptions {
            async_sync_ms: NEVER,
            ..DbOptions::default()
        },
    )
    .unwrap();
    TxnManager::open(Arc::new(MvccDb::new(db))).unwrap()
}

fn syncs(m: &TxnManager) -> u64 {
    m.engine().inner().metrics().group_syncs
}

fn put(m: &Arc<TxnManager>, key: &str, level: Option<Durability>) {
    let mut t = m.begin();
    t.put(key.as_bytes(), b"v").unwrap();
    t.set_durability(level);
    t.commit().unwrap();
}

#[test]
fn the_strictest_of_client_and_table_levels_wins() {
    let dir = TempDir::new().unwrap();
    let m = open(dir.path());
    // (client, tables ke levels jo likhe gaye, manager default) -> commit level.
    #[allow(clippy::type_complexity)]
    let cases: &[(
        Option<Durability>,
        &[Option<Durability>],
        Durability,
        Durability,
    )] = &[
        (None, &[], Strict, Strict),
        (None, &[], Async, Async),
        (Some(Async), &[], Strict, Async),
        (Some(Strict), &[], Async, Strict),
        // Table ne kuch na kaha: client ka level.
        (Some(Async), &[None], Strict, Async),
        // Table Strict + session Async = Strict.
        (Some(Async), &[Some(Strict)], Strict, Strict),
        (Some(Strict), &[Some(Async)], Strict, Strict),
        (None, &[Some(Async)], Strict, Async),
        (None, &[Some(Strict)], Async, Strict),
        // Do tables: ek Async, ek bina level (default Strict) -> Strict.
        (None, &[Some(Async), None], Strict, Strict),
        (None, &[Some(Async), None], Async, Async),
        (None, &[Some(Async), Some(Strict)], Strict, Strict),
        (Some(Async), &[Some(Strict), None], Strict, Strict),
    ];
    for (i, (client, tables, default, want)) in cases.iter().enumerate() {
        m.set_default_durability(*default);
        let mut t = m.begin();
        t.set_durability(*client);
        for table in *tables {
            t.note_table_durability(*table);
        }
        assert_eq!(t.durability(), *want, "case {i}");
    }
}

#[test]
fn async_commit_needs_no_fsync_and_is_visible_at_once() {
    let dir = TempDir::new().unwrap();
    let m = open(dir.path());
    put(&m, "a", Some(Async));
    assert_eq!(syncs(&m), 0);
    assert_eq!(m.last_committed().0, 1);
    // Read-your-writes: agla transaction dekhta hai.
    assert!(m.begin().get(b"a").unwrap().is_some());
    // Default level (kuch na bataya) = Strict.
    put(&m, "b", None);
    assert_eq!(syncs(&m), 1);
}

#[test]
fn periodic_default_skips_fsync_but_explicit_strict_does_not() {
    let dir = TempDir::new().unwrap();
    let m = open(dir.path());
    m.set_default_durability(Async);
    put(&m, "a", None);
    assert_eq!(syncs(&m), 0);
    put(&m, "b", Some(Strict));
    assert_eq!(syncs(&m), 1);
}

// Async commit apne se pehle ke (abhi na-fsync) Strict commit ko langhta nahi: wo fsync hone par dono dikhte hain.
#[test]
fn async_commit_waits_for_an_earlier_strict_one() {
    let dir = TempDir::new().unwrap();
    let m = open(dir.path());
    let mut strict = m.begin();
    strict.put(b"s", b"v").unwrap();
    let strict = strict.commit_async().unwrap();
    let mut later = m.begin();
    later.put(b"a", b"v").unwrap();
    later.set_durability(Some(Async));
    let later = later.commit_async().unwrap();
    assert_eq!(m.last_committed().0, 0, "Strict pending hai: prefix ruka");
    later.wait().unwrap();
    assert_eq!(syncs(&m), 1, "Async wait ne Strict ka fsync chalaya");
    assert_eq!(m.last_committed().0, 2);
    strict.wait().unwrap();
}

// Child process: commits ack karke bina kisi destructor ke khatam (buffer mein pada data kabhi disk par nahi jaata).
#[test]
fn crash_child() {
    let Ok(dir) = std::env::var(CHILD_DIR) else {
        return;
    };
    let m = open(std::path::Path::new(&dir));
    put(&m, "strict1", Some(Strict));
    put(&m, "async_before", Some(Async));
    put(&m, "strict2", Some(Strict));
    put(&m, "async_after", Some(Async));
    std::process::exit(0);
}

#[test]
fn after_a_crash_strict_survives_and_only_the_last_async_window_is_lost() {
    let dir = TempDir::new().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["crash_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_DIR, dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    let m = open(dir.path());
    let t = m.begin();
    let has = |k: &str| t.get(k.as_bytes()).unwrap().is_some();
    assert!(has("strict1"));
    assert!(has("strict2"));
    // Strict2 ke fsync ne usse pehle wali Async ko bhi bacha liya.
    assert!(has("async_before"));
    // Aakhri window: ja sakti hai, aur yahan (syncer band) zaroor gayi.
    assert!(!has("async_after"));
    assert_eq!(m.last_committed().0, 3);
}
