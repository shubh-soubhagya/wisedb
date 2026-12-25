//! Commit guards (decision 0042): `shared` aapas mein kabhi nahi takraata, `update` / `exclusive` DDL jaise kaam ke liye.
//!
//! Har test transactions ko haath se interleave karta hai (koi thread / sleep nahi).

use std::sync::Arc;

use wisedb_storage::MvccDb;
use wisedb_txn::{Txn, TxnError, TxnManager};

// Temp folder par manager.
fn open(dir: &std::path::Path) -> Arc<TxnManager> {
    TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap()
}

// `key` likhta hua aur guard "s" par nirbhar txn (writer jaisa).
fn writer(mgr: &Arc<TxnManager>, key: &str) -> Txn {
    let mut t = mgr.begin();
    t.guard_shared(b"s");
    t.put(key.as_bytes(), b"v").unwrap();
    t
}

// "s" badalne wala txn; `exclusive` = purane writers bhi use fail kar dein.
fn ddl(mgr: &Arc<TxnManager>, exclusive: bool, key: &str) -> Txn {
    let mut t = mgr.begin();
    if exclusive {
        t.guard_exclusive(b"s");
    } else {
        t.guard_update(b"s");
    }
    t.put(key.as_bytes(), b"v").unwrap();
    t
}

// Commit `Conflict` hi de.
fn conflicts(t: Txn) -> bool {
    matches!(t.commit(), Err(TxnError::Conflict))
}

#[test]
fn shared_guards_never_conflict_with_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = open(dir.path());
    let a = writer(&mgr, "a");
    let b = writer(&mgr, "b");
    a.commit().unwrap();
    b.commit().unwrap();
}

#[test]
fn update_fails_older_dependants_only() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = open(dir.path());
    let old = writer(&mgr, "a");
    ddl(&mgr, false, "d").commit().unwrap();
    assert!(conflicts(old));
    // baad mein shuru hua writer theek
    writer(&mgr, "b").commit().unwrap();
    assert_eq!(mgr.stats().conflicts, 1);
}

#[test]
fn exclusive_fails_after_a_dependant_commit_but_update_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = open(dir.path());
    let plain = ddl(&mgr, false, "d1");
    writer(&mgr, "a").commit().unwrap();
    plain.commit().unwrap();

    let backfill = ddl(&mgr, true, "d2");
    writer(&mgr, "b").commit().unwrap();
    assert!(conflicts(backfill));
    // writer ke baad shuru hua DDL theek
    ddl(&mgr, true, "d3").commit().unwrap();
}

#[test]
fn stronger_mode_is_kept_and_other_keys_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = open(dir.path());
    // exclusive ke baad shared maangne se mode kamzor nahi hota
    let mut backfill = ddl(&mgr, true, "d");
    backfill.guard_shared(b"s");
    writer(&mgr, "a").commit().unwrap();
    assert!(conflicts(backfill));

    // doosri guard key ka DDL is writer ko nahi rokta
    let w = writer(&mgr, "b");
    let mut other = mgr.begin();
    other.guard_exclusive(b"other");
    other.put(b"o", b"v").unwrap();
    other.commit().unwrap();
    w.commit().unwrap();
}

// Schema badlav purani history saaf karta hai, par jo kisi chalte txn ke kaam ki hai wo nahi.
#[test]
fn pruning_keeps_history_a_running_txn_still_needs() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = open(dir.path());
    let backfill = ddl(&mgr, true, "d");
    writer(&mgr, "a").commit().unwrap();
    // doosri key ka DDL: prune chalta hai
    let mut other = mgr.begin();
    other.guard_update(b"other");
    other.put(b"o", b"v").unwrap();
    other.commit().unwrap();
    assert!(conflicts(backfill));
}
