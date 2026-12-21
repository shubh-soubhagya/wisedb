//! Group commit (Day 35): commit ka disk write lock ke bahar; `last_committed` sirf tab aage jab saare chhote ts durable hon.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_storage::{MvccDb, MvccEngine, Ts};
use wisedb_txn::{TxnError, TxnManager};

fn open(dir: &TempDir) -> Arc<TxnManager> {
    TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap()
}

// `cond` true hone tak poll (sleep par assert nahi), 30 s timeout.
fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !cond() {
        assert!(Instant::now() < end, "intezaar poora: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// 16 writer threads (har commit ek key, alag), 2 reader threads. Har snapshot (read_ts = R) mein kam se kam wahi aur utni hi rows
// dikhni chahiye jitne commits ka ts <= R: har commit exactly ek row likhta hai aur ts 1..N bina chhed ke, to rows == R.
// Chhed wala snapshot (R = 11 par ts 10 abhi disk par nahi) yahan `rows < R` ke roop mein pakda jaata hai.
#[test]
fn concurrent_commits_never_expose_a_hole_and_ts_order_is_kept() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let stop = Arc::new(AtomicBool::new(false));
    // Har teesra ts ka write thoda late: bade ts pehle durable hon (chhed ke mauke badhane ke liye; assert timing par nahi).
    mgr.set_before_write_hook(Some(Arc::new(|ts| {
        if ts % 3 == 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
    })));
    let writers: Vec<_> = (0..16)
        .map(|t| {
            let mgr = Arc::clone(&mgr);
            std::thread::spawn(move || {
                let mut got = Vec::new();
                for i in 0..30 {
                    let mut txn = mgr.begin();
                    txn.put(format!("k{t:02}-{i:03}").as_bytes(), b"v").unwrap();
                    got.push(txn.commit().unwrap().0);
                }
                got
            })
        })
        .collect();
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (mgr, stop) = (Arc::clone(&mgr), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut checked = 0u32;
                while !stop.load(Ordering::SeqCst) {
                    let snap = mgr.snapshot();
                    let r = snap.read_ts().0;
                    let rows = snap.scan(b"k", b"l").unwrap().count() as u64;
                    assert_eq!(
                        rows, r,
                        "snapshot read_ts={r} par {rows} rows: chhed/aadha commit dikha"
                    );
                    checked += 1;
                }
                checked
            })
        })
        .collect();
    let mut all = Vec::new();
    for w in writers {
        let ts = w.join().unwrap();
        // ek thread ke apne commits ke ts badhte hue (commit order = ts order)
        assert!(ts.windows(2).all(|p| p[0] < p[1]), "{ts:?}");
        all.extend(ts);
    }
    stop.store(true, Ordering::SeqCst);
    let checks: u32 = readers.into_iter().map(|r| r.join().unwrap()).sum();
    assert!(checks > 0, "readers ne kuch check hi nahi kiya");
    all.sort();
    // saare ts alag aur 1..=480 bina chhed ke
    assert_eq!(all, (1..=480u64).collect::<Vec<_>>());
    assert_eq!(mgr.last_committed(), Ts(480));
}

// ts 1 ka write rok kar ts 2 ko aage nikalne do: ts 2 disk par pahunch jaye to bhi naya reader use nahi dekhta (ts 1 nahi aaya),
// aur ts 2 ka commit tab tak nahi lautta. Ts 1 chhootte hi dono lautte hain aur dono dikhte hain.
#[test]
fn later_ts_that_is_durable_first_stays_invisible_until_the_earlier_one_lands() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(Some(release_rx));
    // Hook: ts 1 ka write release hone tak rukta hai.
    mgr.set_before_write_hook(Some(Arc::new(move |ts| {
        if ts == 1 {
            if let Some(rx) = release_rx.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
    })));
    let a = {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let mut t = mgr.begin();
            t.put(b"a", b"1").unwrap();
            t.commit()
        })
    };
    // ts 1 allot hone tak ruko (a ab hook mein hai), phir b (ts 2).
    wait_until("a ko ts 1 mila", || mgr.tracked_keys() == 1);
    let b = {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let mut t = mgr.begin();
            t.put(b"b", b"2").unwrap();
            t.commit()
        })
    };
    // b ka data engine mein pahunch gaya (ts 2 par) aur b ab "ts 1 ka intezaar" mein hai (deterministic signal, sleep nahi);
    // last_committed ab bhi 0.
    wait_until("b ka write disk par", || {
        mgr.engine().get_at(b"b", Ts(u64::MAX)).unwrap().is_some()
    });
    wait_until("b ts 1 ka intezaar kar raha hai", || {
        mgr.waiting_commits() == 1
    });
    assert_eq!(
        mgr.last_committed(),
        Ts(0),
        "chhed ke saath last_committed aage badh gaya"
    );
    let snap = mgr.snapshot();
    assert_eq!(snap.read_ts(), Ts(0));
    assert!(
        snap.get(b"b").unwrap().is_none(),
        "ts 2 ka row ts 1 se pehle dikha"
    );
    assert!(!b_finished(&mgr), "b ka commit ts 1 se pehle lauta");
    drop(snap);
    // ab ts 1 chhodo.
    release_tx.send(()).unwrap();
    assert_eq!(a.join().unwrap().unwrap(), Ts(1));
    assert_eq!(b.join().unwrap().unwrap(), Ts(2));
    assert_eq!(mgr.last_committed(), Ts(2));
    let snap = mgr.snapshot();
    assert!(snap.get(b"a").unwrap().is_some() && snap.get(b"b").unwrap().is_some());
}

// `commits` counter sirf ack hue commits ginta hai: b abhi wait mein hai to 0.
fn b_finished(mgr: &Arc<TxnManager>) -> bool {
    mgr.stats().commits > 0
}

// ts 1 ka write fail ho (ts 2 pehle durable ho chuka): manager poisoned, ts 1 ko storage error, ts 2 ko Poisoned (ack nahi),
// aage ke saare commit Poisoned; padhna chalta rehta hai; restart par storage se sahi state (b durable hai par kabhi ack nahi).
#[test]
fn failed_write_poisons_the_manager_and_nobody_after_it_is_acked() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    {
        let mut t = mgr.begin();
        t.put(b"seed", b"0").unwrap();
        t.commit().unwrap();
    }
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(Some(release_rx));
    mgr.set_before_write_hook(Some(Arc::new(move |ts| {
        if ts == 2 {
            if let Some(rx) = release_rx.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
    })));
    let a = {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let mut t = mgr.begin();
            t.put(b"a", b"1").unwrap();
            t.commit()
        })
    };
    wait_until("a ko ts 2 mila", || mgr.tracked_keys() == 1);
    let b = {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let mut t = mgr.begin();
            t.put(b"b", b"2").unwrap();
            t.commit()
        })
    };
    wait_until("b (ts 3) disk par", || {
        mgr.engine().get_at(b"b", Ts(u64::MAX)).unwrap().is_some()
    });
    wait_until("b ts 2 ka intezaar kar raha hai", || {
        mgr.waiting_commits() == 1
    });
    // a ka write (agla write) fail karwao, phir use chhodo.
    mgr.inject_write_failure();
    release_tx.send(()).unwrap();
    assert!(matches!(a.join().unwrap(), Err(TxnError::Storage(_))));
    assert!(matches!(b.join().unwrap(), Err(TxnError::Poisoned(_))));
    assert!(mgr.poisoned().is_some());
    // ab koi bhi naya commit mana.
    let mut t = mgr.begin();
    t.put(b"c", b"3").unwrap();
    assert!(matches!(t.commit(), Err(TxnError::Poisoned(_))));
    // padhna chalta hai: seed dikhta hai, a/b kabhi ack nahi hue aur last_committed 1 par atka.
    let snap = mgr.snapshot();
    assert_eq!(snap.read_ts(), Ts(1));
    assert!(snap.get(b"seed").unwrap().is_some());
    assert!(snap.get(b"a").unwrap().is_none() && snap.get(b"b").unwrap().is_none());
}

// Restart: `TxnManager::open` storage se aakhri durable ts uthata hai, aur uske baad ke commits chalte hain.
#[test]
fn restart_after_concurrent_commits_continues_from_durable_ts() {
    let dir = TempDir::new().unwrap();
    {
        let mgr = open(&dir);
        let hs: Vec<_> = (0..8)
            .map(|t| {
                let mgr = Arc::clone(&mgr);
                std::thread::spawn(move || {
                    for i in 0..10 {
                        let mut txn = mgr.begin();
                        txn.put(format!("k{t}-{i}").as_bytes(), b"v").unwrap();
                        txn.commit().unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(mgr.last_committed(), Ts(80));
    }
    let mgr = open(&dir);
    assert_eq!(mgr.last_committed(), Ts(80));
    let mut t = mgr.begin();
    t.put(b"after", b"x").unwrap();
    assert_eq!(t.commit().unwrap(), Ts(81));
    assert_eq!(mgr.snapshot().scan(b"k", b"l").unwrap().count(), 80);
}

// Write abhi disk par nahi pahunchi (pending) tab bhi uski key conflict history mein hai: mere `read_ts` ke baad usi key ko
// likhne wala doosra transaction Conflict paata hai (warna lost update: dono jeet jaate).
#[test]
fn a_pending_commit_still_conflicts_with_a_later_writer_of_the_same_key() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(Some(release_rx));
    mgr.set_before_write_hook(Some(Arc::new(move |_| {
        if let Some(rx) = release_rx.lock().unwrap().take() {
            let _ = rx.recv();
        }
    })));
    // x pehle shuru: uska snapshot ts 0 par.
    let mut x = mgr.begin();
    let a = {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let mut t = mgr.begin();
            t.put(b"k", b"a").unwrap();
            t.commit()
        })
    };
    wait_until("a pending (ts allot hua)", || mgr.tracked_keys() == 1);
    x.put(b"k", b"x").unwrap();
    assert!(matches!(x.commit(), Err(TxnError::Conflict)));
    release_tx.send(()).unwrap();
    assert_eq!(a.join().unwrap().unwrap(), Ts(1));
    assert_eq!(&mgr.snapshot().get(b"k").unwrap().unwrap()[..], b"a");
}
