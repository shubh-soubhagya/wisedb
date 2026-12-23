//! Day 41: transaction layer ke merge niyam (row format se azaad "string jodo" operator ke saath).

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tempfile::TempDir;
use wisedb_storage::{MergeOperator, MvccDb, MvccEngine, Ts};
use wisedb_txn::{TxnError, TxnManager};

struct Concat;

impl MergeOperator for Concat {
    fn apply(&self, base: &[u8], operand: &[u8]) -> wisedb_storage::Result<Vec<u8>> {
        Ok([base, operand].concat())
    }
}

fn open(dir: &TempDir) -> Arc<TxnManager> {
    let db = MvccDb::open(dir.path()).unwrap();
    db.set_merge_operator(Arc::new(Concat));
    let mgr = TxnManager::open(Arc::new(db)).unwrap();
    let mut t = mgr.begin();
    t.put(b"k", b"0").unwrap();
    t.commit().unwrap();
    mgr
}

fn value(mgr: &Arc<TxnManager>) -> Option<Bytes> {
    mgr.begin().get(b"k").unwrap()
}

fn text(s: &str) -> Option<Bytes> {
    Some(Bytes::copy_from_slice(s.as_bytes()))
}

// Blind merge commute karte hain; put/delete ke saath milne par local niyam sahi.
#[test]
fn blind_merges_commute_and_compose_with_local_writes() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let (mut a, mut b) = (mgr.begin(), mgr.begin());
    a.merge(b"k", b"a").unwrap();
    b.merge(b"k", b"b").unwrap();
    a.commit().unwrap();
    b.commit().unwrap();
    assert_eq!(value(&mgr), text("0ab"));
    let mut t = mgr.begin();
    t.put(b"k", b"P").unwrap();
    t.merge(b"k", b"m").unwrap();
    assert_eq!(t.get(b"k").unwrap(), text("Pm"));
    t.delete(b"k").unwrap();
    t.merge(b"k", b"z").unwrap();
    assert_eq!(t.get(b"k").unwrap(), None);
    t.commit().unwrap();
    assert_eq!(value(&mgr), None);
}

// Padhne ke baad merge (get ya scan) = normal check; bina tracking wala read nahi gina jaata.
#[test]
fn a_recorded_read_brings_the_conflict_check_back() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let other = |mgr: &Arc<TxnManager>| {
        let mut t = mgr.begin();
        t.merge(b"k", b"x").unwrap();
        t.commit().unwrap();
    };
    for scan in [false, true] {
        let mut t = mgr.begin();
        if scan {
            assert_eq!(t.scan(b"a", b"z").unwrap().count(), 1);
        } else {
            t.get(b"k").unwrap();
        }
        t.merge(b"k", b"y").unwrap();
        other(&mgr);
        assert!(matches!(t.commit(), Err(TxnError::Conflict)));
    }
    let mut t = mgr.begin();
    t.set_read_tracking(false);
    t.get(b"k").unwrap();
    t.merge(b"k", b"y").unwrap();
    other(&mgr);
    t.commit().unwrap();
    assert_eq!(value(&mgr), text("0xxxy"));
}

// Jis commit ne check skip kiya wo chhote ts ke append se PEHLE apna record nahi likhta.
#[test]
fn skipping_commits_append_in_ts_order() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let first = mgr.last_committed().0 + 1;
    let (release, blocked) = channel::<()>();
    let blocked = Mutex::new(blocked);
    mgr.set_before_write_hook(Some(Arc::new(move |ts| {
        if ts == first {
            let _ = blocked.lock().unwrap().recv();
        }
    })));
    let spawn = |operand: &'static [u8]| {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let mut t = mgr.begin();
            t.merge(b"k", operand).unwrap();
            t.commit().unwrap();
        })
    };
    let poll = |what: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !what() {
            assert!(Instant::now() < end, "timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let a = spawn(b"a");
    // A ne ts le liya (hook mein ruka hai; key history mein aa chuki) uske baad hi B shuru ho.
    poll(&|| mgr.tracked_keys() > 0);
    let b = spawn(b"b");
    poll(&|| mgr.waiting_commits() >= 1);
    // B ruka hua hai, aur uska operand abhi storage mein nahi.
    assert_eq!(mgr.engine().get_at(b"k", Ts(u64::MAX)).unwrap(), text("0"));
    release.send(()).unwrap();
    a.join().unwrap();
    b.join().unwrap();
    assert_eq!(value(&mgr), text("0ab"));
}

// Crash (bina flush ke drop) ke baad WAL replay wahi fold deta hai; conflict stats hot key batate hain.
#[test]
fn replay_gives_the_same_value_and_hot_keys_are_counted() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    for i in 0..40 {
        let mut t = mgr.begin();
        t.merge(b"k", b"+").unwrap();
        t.commit().unwrap();
        assert_eq!(value(&mgr).map(|v| v.len()), Some(i + 2));
    }
    for _ in 0..5 {
        let (mut a, mut b) = (mgr.begin(), mgr.begin());
        a.put(b"hot", b"1").unwrap();
        b.put(b"hot", b"2").unwrap();
        a.commit().unwrap();
        assert!(b.commit().is_err());
    }
    let stats = mgr.conflict_stats();
    assert_eq!(stats.by_group, vec![(None, 5)]);
    assert_eq!(stats.hot_keys, vec![(Bytes::from_static(b"hot"), 5)]);
    let before = value(&mgr);
    drop(mgr);
    let db = MvccDb::open(dir.path()).unwrap();
    db.set_merge_operator(Arc::new(Concat));
    let mgr = TxnManager::open(Arc::new(db)).unwrap();
    assert_eq!(value(&mgr), before);
}
