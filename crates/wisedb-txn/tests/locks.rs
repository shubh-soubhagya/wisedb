//! Day 42: row locks `Txn` ke level par. Thread ka rukna `lock_stats().waiting` poll karke pakadte hain (sleep-assert nahi).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_storage::{Db, DbOptions, MvccDb, SyncMode};
use wisedb_txn::{Durability, TxnError, TxnManager};

fn open(dir: &TempDir) -> Arc<TxnManager> {
    let options = DbOptions {
        sync_mode: SyncMode::OsDecides,
        ..DbOptions::default()
    };
    let db = Db::open_with_options(dir.path(), options).unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
    // Test atke to jaldi fail ho, par dheemi machine par jhootha timeout bhi na ho.
    mgr.set_lock_wait(Duration::from_secs(30));
    mgr
}

fn set(mgr: &Arc<TxnManager>, key: &str, value: &str) {
    let mut t = mgr.begin();
    t.put(key.as_bytes(), value.as_bytes()).unwrap();
    t.commit().unwrap();
}

fn read(mgr: &Arc<TxnManager>, key: &str) -> Option<Vec<u8>> {
    mgr.begin().get(key.as_bytes()).unwrap().map(|b| b.to_vec())
}

// `n` transactions lock ke liye ruk jaayein tak poll.
fn until_waiting(mgr: &Arc<TxnManager>, n: u64) {
    let end = Instant::now() + Duration::from_secs(20);
    while mgr.lock_stats().waiting != n {
        assert!(Instant::now() < end, "waiting = {:?}", mgr.lock_stats());
        std::thread::yield_now();
    }
}

// Doosra locker pehle ke commit tak rukta hai, phir NAYI value padhta hai aur bina conflict commit hota hai.
#[test]
fn second_locker_waits_and_then_sees_the_committed_value() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    set(&mgr, "k", "0");
    let mut first = mgr.begin();
    let mut second = mgr.begin();
    first.lock_key(b"k").unwrap();
    std::thread::scope(|s| {
        let other = s.spawn(|| {
            second.lock_key(b"k").unwrap();
            let seen = second.get(b"k").unwrap().unwrap();
            second.put(b"k", b"2").unwrap();
            second.commit().unwrap();
            seen
        });
        until_waiting(&mgr, 1);
        first.put(b"k", b"1").unwrap();
        first.commit().unwrap();
        assert_eq!(&other.join().unwrap()[..], b"1");
    });
    assert_eq!(read(&mgr, "k").unwrap(), b"2");
    assert_eq!(mgr.stats().conflicts, 0);
    assert!(!mgr.has_row_locks());
}

// Snapshot ke baad badli key: lock ke baad `get` aur `scan` dono nayi value dete hain, delete hui key gayab.
#[test]
fn locked_keys_read_the_latest_committed_value_in_get_and_scan() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    set(&mgr, "a", "old");
    set(&mgr, "b", "old");
    let mut t = mgr.begin();
    set(&mgr, "a", "new");
    let mut d = mgr.begin();
    d.delete(b"b").unwrap();
    d.commit().unwrap();
    assert_eq!(&t.get(b"a").unwrap().unwrap()[..], b"old");
    t.lock_key(b"a").unwrap();
    t.lock_key(b"b").unwrap();
    assert!(t.holds_lock(b"a") && t.has_locks());
    assert_eq!(&t.get(b"a").unwrap().unwrap()[..], b"new");
    assert_eq!(t.get(b"b").unwrap(), None);
    let seen: Vec<_> = t
        .scan(b"a", b"z")
        .unwrap()
        .map(|r| r.map(|(k, v)| (k.to_vec(), v.to_vec())).unwrap())
        .collect();
    assert_eq!(seen, vec![(b"a".to_vec(), b"new".to_vec())]);
    // Lock ke baad likhna conflict nahi, chahe key snapshot ke baad badli thi.
    t.put(b"a", b"mine").unwrap();
    t.commit().unwrap();
    assert_eq!(read(&mgr, "a").unwrap(), b"mine");
}

// Bina lock wala writer commit par rukta hai; maalik badal de to `LockedConflict` (key ke saath).
#[test]
fn unlocked_writer_waits_at_commit() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    set(&mgr, "k", "0");
    let mut holder = mgr.begin();
    holder.lock_key(b"k").unwrap();
    let mut writer = mgr.begin();
    writer.put(b"k", b"w").unwrap();
    std::thread::scope(|s| {
        let other = s.spawn(move || writer.commit());
        until_waiting(&mgr, 1);
        holder.put(b"k", b"h").unwrap();
        // Maalik ko writer ki wajah se conflict nahi.
        holder.commit().unwrap();
        match other.join().unwrap() {
            Err(TxnError::LockedConflict { key }) => assert_eq!(&key[..], b"k"),
            other => panic!("{other:?}"),
        }
    });
    assert_eq!(read(&mgr, "k").unwrap(), b"h");
    assert!(!mgr.has_row_locks());
}

// Maalik rollback kare to ruka writer seedha commit ho jaata hai.
#[test]
fn rollback_lets_the_waiting_writer_commit() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let mut holder = mgr.begin();
    holder.lock_key(b"k").unwrap();
    let mut writer = mgr.begin();
    writer.put(b"k", b"w").unwrap();
    std::thread::scope(|s| {
        let other = s.spawn(move || writer.commit());
        until_waiting(&mgr, 1);
        holder.rollback();
        other.join().unwrap().unwrap();
    });
    assert_eq!(read(&mgr, "k").unwrap(), b"w");
}

// 2 txns ka cycle: theek ek abort, aur wo chhota wala (kam kaam), chahe cycle kisi ne bhi band kiya ho.
#[test]
fn deadlock_aborts_the_smaller_transaction() {
    for small_closes_the_cycle in [true, false] {
        let dir = TempDir::new().unwrap();
        let mgr = open(&dir);
        let mut big = mgr.begin();
        for k in ["x", "y", "z"] {
            big.put(k.as_bytes(), b"1").unwrap();
        }
        let mut small = mgr.begin();
        big.lock_key(b"a").unwrap();
        small.lock_key(b"b").unwrap();
        let (mut first, mut second, first_key, second_key): (_, _, &[u8], &[u8]) =
            if small_closes_the_cycle {
                (big, small, b"b", b"a")
            } else {
                (small, big, b"a", b"b")
            };
        std::thread::scope(|s| {
            let waiter = s.spawn(move || {
                let got = first.lock_key(first_key);
                (got, first.commit())
            });
            until_waiting(&mgr, 1);
            let got = second.lock_key(second_key);
            let mine = (got, second.commit());
            let theirs = waiter.join().unwrap();
            let (big_side, small_side) = if small_closes_the_cycle {
                (theirs, mine)
            } else {
                (mine, theirs)
            };
            assert!(big_side.0.is_ok() && big_side.1.is_ok(), "{big_side:?}");
            assert!(
                matches!(small_side.0, Err(TxnError::Deadlock)),
                "{small_side:?}"
            );
            assert!(matches!(small_side.1, Err(TxnError::Deadlock)));
        });
        assert_eq!(mgr.lock_stats().deadlocks, 1);
        assert_eq!(mgr.lock_stats().timeouts, 0);
        assert!(!mgr.has_row_locks());
    }
}

// Commit ke waqt ke lock waits bhi graph mein: holder ka lock wait + writer ka commit wait = cycle, pakda jaata hai.
#[test]
fn deadlock_through_a_commit_time_wait_is_detected() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let mut holder = mgr.begin();
    holder.lock_key(b"a").unwrap();
    let mut writer = mgr.begin();
    writer.lock_key(b"b").unwrap();
    writer.put(b"a", b"w").unwrap();
    std::thread::scope(|s| {
        let other = s.spawn(move || writer.commit());
        until_waiting(&mgr, 1);
        // Holder (bina writes) chhota hai: wahi victim.
        assert!(matches!(holder.lock_key(b"b"), Err(TxnError::Deadlock)));
        other.join().unwrap().unwrap();
    });
    assert!(!mgr.has_row_locks());
}

// Timeout: error, apne saare locks chhoote, aur line mein bhoot nahi bachta.
#[test]
fn lock_wait_timeout_releases_everything() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let mut holder = mgr.begin();
    holder.lock_key(b"k").unwrap();
    mgr.set_lock_wait(Duration::from_millis(20));
    let mut late = mgr.begin();
    late.lock_key(b"other").unwrap();
    assert!(matches!(late.lock_key(b"k"), Err(TxnError::LockTimeout)));
    assert!(!late.has_locks());
    assert!(matches!(late.commit(), Err(TxnError::LockTimeout)));
    assert_eq!(mgr.lock_stats().timeouts, 1);
    holder.rollback();
    // Line mein bacha hua naam lock ka "maalik" ban jaata to ye timeout hota.
    let mut next = mgr.begin();
    next.lock_key(b"k").unwrap();
    next.lock_key(b"other").unwrap();
}

// Request ka deadline lock wait se pehle aaye to wahi error.
#[test]
fn request_deadline_bounds_the_lock_wait() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let mut holder = mgr.begin();
    holder.lock_key(b"k").unwrap();
    let mut late = mgr.begin();
    late.set_deadline(Some(Instant::now() + Duration::from_millis(20)));
    assert!(matches!(
        late.lock_key(b"k"),
        Err(TxnError::DeadlineExceeded)
    ));
}

// 16 threads x 200: lock -> padho -> likho. Ek bhi conflict / lost update nahi. Strict aur Async dono.
#[test]
fn locked_counter_has_no_conflicts_and_an_exact_sum() {
    for durability in [Durability::Strict, Durability::Async] {
        let dir = TempDir::new().unwrap();
        let mgr = open(&dir);
        mgr.set_default_durability(durability);
        set(&mgr, "n", "0");
        std::thread::scope(|s| {
            for _ in 0..16 {
                s.spawn(|| {
                    for _ in 0..200 {
                        let mut t = mgr.begin();
                        t.lock_key(b"n").unwrap();
                        let n: u64 = std::str::from_utf8(&t.get(b"n").unwrap().unwrap())
                            .unwrap()
                            .parse()
                            .unwrap();
                        t.put(b"n", (n + 1).to_string().as_bytes()).unwrap();
                        t.commit().unwrap();
                    }
                });
            }
        });
        assert_eq!(read(&mgr, "n").unwrap(), b"3200", "{durability:?}");
        assert_eq!(mgr.stats().conflicts, 0, "{durability:?}");
        assert!(!mgr.has_row_locks());
    }
}

// Day 42 + 0042 ka jod: row lock ke intezaar mein commit schema guard pakde na rahe, warna lock holder (jise wahi guard
// chahiye) kabhi commit nahi kar pata aur dono lock timeout tak atke rehte.
#[test]
fn waiting_for_a_row_lock_does_not_hold_the_schema_guard() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    mgr.set_lock_wait(Duration::from_secs(5));
    set(&mgr, "k", "0");
    let mut holder = mgr.begin();
    holder.lock_key(b"k").unwrap();
    holder.put(b"k", b"1").unwrap();
    holder.guard_update(b"tbl");
    let mut writer = mgr.begin();
    writer.put(b"k", b"2").unwrap();
    writer.guard_shared(b"tbl");
    std::thread::scope(|s| {
        let other = s.spawn(move || writer.commit());
        until_waiting(&mgr, 1);
        holder.commit().unwrap();
        // Writer ko lock timeout nahi, conflict milna chahiye (schema aur key dono badal chuke).
        let err = other.join().unwrap().unwrap_err();
        assert!(!matches!(err, TxnError::LockTimeout), "{err:?}");
    });
    assert_eq!(read(&mgr, "k").as_deref(), Some(&b"1"[..]));
}

// ---- Decision 0055: lock ke waqt fsync ka intezaar talna ----

// Har write par fsync wala manager: `commit_async` ka handle `wait` hone tak commit durable nahi hota (deterministic).
fn open_fsync(dir: &TempDir) -> Arc<TxnManager> {
    let db = Db::open(dir.path()).unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
    mgr.set_lock_wait(Duration::from_secs(30));
    mgr
}

#[test]
fn deferred_lock_reads_a_not_yet_durable_commit_and_reports_it() {
    let dir = TempDir::new().unwrap();
    let mgr = open_fsync(&dir);
    set(&mgr, "k", "0");
    let mut first = mgr.begin();
    first.put(b"k", b"1").unwrap();
    let pending = first.commit_async().unwrap();
    let barrier = Arc::new(AtomicU64::new(0));
    let mut second = mgr.begin();
    second.defer_lock_durability(Some(Arc::clone(&barrier)));
    second.lock_key(b"k").unwrap();
    assert_eq!(&second.get(b"k").unwrap().unwrap()[..], b"1");
    // Value mil gayi par fsync abhi hua hi nahi, aur caller ko pata hai kis ts tak rukna hai.
    assert_eq!(barrier.load(Ordering::SeqCst), pending.ts().0);
    assert!(mgr.last_committed() < pending.ts());
    // Aam `begin` wale ko na-durable value nahi dikhti.
    assert_eq!(read(&mgr, "k").unwrap(), b"0");
    mgr.wait_durable_ts(pending.ts()).unwrap();
    assert!(mgr.last_committed() >= pending.ts());
    pending.wait().unwrap();
}

#[test]
fn a_lock_without_deferral_still_waits_for_the_fsync() {
    let dir = TempDir::new().unwrap();
    let mgr = open_fsync(&dir);
    set(&mgr, "k", "0");
    let mut first = mgr.begin();
    first.put(b"k", b"1").unwrap();
    let pending = first.commit_async().unwrap();
    let mut second = mgr.begin();
    second.lock_key(b"k").unwrap();
    assert!(mgr.last_committed() >= pending.ts());
    pending.wait().unwrap();
}

// Deferred lockers ek doosre ki na-durable value padhte hain: phir bhi koi lost update / conflict nahi.
#[test]
fn deferred_locked_counter_has_an_exact_sum() {
    let dir = TempDir::new().unwrap();
    let mgr = open_fsync(&dir);
    set(&mgr, "k", "0");
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                for _ in 0..50 {
                    let barrier = Arc::new(AtomicU64::new(0));
                    let mut t = mgr.begin();
                    t.defer_lock_durability(Some(barrier));
                    t.lock_key(b"k").unwrap();
                    let n: u32 = String::from_utf8(t.get(b"k").unwrap().unwrap().to_vec())
                        .unwrap()
                        .parse()
                        .unwrap();
                    t.put(b"k", (n + 1).to_string().as_bytes()).unwrap();
                    t.commit().unwrap();
                }
            });
        }
    });
    assert_eq!(read(&mgr, "k").unwrap(), b"400");
    assert_eq!(mgr.stats().conflicts, 0);
}

// Predecessor ka write fail ho gaya: deferred locker ko uski value nahi milti.
#[test]
fn deferred_lock_fails_when_the_predecessor_write_failed() {
    let dir = TempDir::new().unwrap();
    let mgr = open_fsync(&dir);
    set(&mgr, "k", "0");
    mgr.inject_write_failure();
    let mut first = mgr.begin();
    first.put(b"k", b"1").unwrap();
    assert!(first.commit_async().is_err());
    let mut second = mgr.begin();
    second.defer_lock_durability(Some(Arc::new(AtomicU64::new(0))));
    assert!(matches!(second.lock_key(b"k"), Err(TxnError::Poisoned(_))));
}
