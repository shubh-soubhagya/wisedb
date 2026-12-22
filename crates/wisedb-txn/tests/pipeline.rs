//! Commit pipeline (Day 39): sharded conflict check, lock-free durable prefix aur `commit_async`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_storage::{MvccDb, MvccEngine, Ts};
use wisedb_txn::{CommitHandle, TxnError, TxnManager};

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

// `f` alag thread par; 120 s mein khatam na ho (deadlock/hang) to test fail, latka nahi rehta.
fn finishes<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(120)) {
        Ok(out) => out,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what}: hang"),
        // Thread panic hua: asli message aage do.
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            std::panic::resume_unwind(worker.join().unwrap_err())
        }
    }
}

fn syncs(mgr: &TxnManager) -> u64 {
    mgr.engine().inner().metrics().group_syncs
}

fn put_async(mgr: &Arc<TxnManager>, key: &str, value: &str) -> CommitHandle {
    let mut t = mgr.begin();
    t.put(key.as_bytes(), value.as_bytes()).unwrap();
    t.commit_async().unwrap()
}

// Ek committed transaction ka record: (read_ts, commit_ts, do accounts).
type Committed = (u64, u64, [u64; 2]);

const ACCOUNTS: u64 = 24;
const START: u64 = 100;

fn account(n: u64) -> Vec<u8> {
    format!("acct{n:03}").into_bytes()
}

fn number(raw: &[u8]) -> u64 {
    String::from_utf8(raw.to_vec()).unwrap().parse().unwrap()
}

// Model test: `threads` writers accounts ke beech transfer karte hain (kuch commits pipeline mein latke rehte hain),
// ek reader har snapshot mein total jaanchta hai. Ant mein: first-committer-wins (do committed txns jinki key overlap ho
// kabhi concurrent nahi), ts bina chhed ke, aur ts order mein replay = asli data.
fn transfer_model(threads: u64, per_thread: u64) {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let mut init = mgr.begin();
    for n in 0..ACCOUNTS {
        init.put(&account(n), START.to_string().as_bytes()).unwrap();
    }
    init.commit().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let reader = {
        let (mgr, stop) = (Arc::clone(&mgr), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut checked = 0;
            loop {
                let snap = mgr.snapshot();
                let total: u64 = snap
                    .scan(b"acct", b"accu")
                    .unwrap()
                    .map(|r| number(&r.unwrap().1))
                    .sum();
                assert_eq!(total, ACCOUNTS * START, "read_ts {:?}", snap.read_ts());
                checked += 1;
                if stop.load(Ordering::SeqCst) {
                    return checked;
                }
            }
        })
    };
    let writers: Vec<_> = (0..threads)
        .map(|t| {
            let mgr = Arc::clone(&mgr);
            std::thread::spawn(move || {
                let mut done: Vec<(Committed, [u64; 2])> = Vec::new();
                let mut waiting: Vec<CommitHandle> = Vec::new();
                // Chhota deterministic LCG (har thread ka apna).
                let mut seed = t + 1;
                let mut next = |n: u64| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    (seed >> 33) % n
                };
                for _ in 0..per_thread {
                    let from = next(ACCOUNTS);
                    let to = (from + 1 + next(ACCOUNTS - 1)) % ACCOUNTS;
                    let mut txn = mgr.begin();
                    let a = number(&txn.get(&account(from)).unwrap().unwrap());
                    let b = number(&txn.get(&account(to)).unwrap().unwrap());
                    let amount = a.min(1 + next(5));
                    let new = [a - amount, b + amount];
                    txn.put(&account(from), new[0].to_string().as_bytes())
                        .unwrap();
                    txn.put(&account(to), new[1].to_string().as_bytes())
                        .unwrap();
                    let read_ts = txn.read_ts().0;
                    match txn.commit_async() {
                        Ok(h) => {
                            done.push(((read_ts, h.ts().0, [from, to]), new));
                            waiting.push(h);
                        }
                        Err(TxnError::Conflict) => {}
                        Err(e) => panic!("{e}"),
                    }
                    if waiting.len() >= 4 {
                        for h in waiting.drain(..) {
                            h.wait().unwrap();
                        }
                    }
                }
                for h in waiting {
                    h.wait().unwrap();
                }
                done
            })
        })
        .collect();
    let mut all: Vec<(Committed, [u64; 2])> = writers
        .into_iter()
        .flat_map(|w| w.join().unwrap())
        .collect();
    stop.store(true, Ordering::SeqCst);
    assert!(reader.join().unwrap() > 0);
    all.sort_by_key(|((_, ts, _), _)| *ts);
    assert!(!all.is_empty());
    // ts 2..=N+1 bina chhed ke (ts 1 = init), aur sab durable.
    for (i, ((_, ts, _), _)) in all.iter().enumerate() {
        assert_eq!(*ts, i as u64 + 2);
    }
    assert_eq!(mgr.last_committed(), Ts(all.len() as u64 + 1));
    // First-committer-wins: kisi key par har writer ka snapshot pichhle writer ke commit ke BAAD ka hona chahiye.
    let mut last_writer: BTreeMap<u64, u64> = BTreeMap::new();
    let mut model: BTreeMap<u64, u64> = (0..ACCOUNTS).map(|n| (n, START)).collect();
    for ((read_ts, ts, keys), new) in &all {
        for (key, value) in keys.iter().zip(new) {
            if let Some(&prev) = last_writer.get(key) {
                assert!(
                    *read_ts >= prev,
                    "key {key}: txn ts {ts} (read {read_ts}) aur ts {prev} dono jeet gaye"
                );
            }
            last_writer.insert(*key, *ts);
            model.insert(*key, *value);
        }
    }
    let snap = mgr.snapshot();
    for (n, want) in model {
        assert_eq!(number(&snap.get(&account(n)).unwrap().unwrap()), want);
    }
    assert!(mgr.commit_metrics().shard_locks > 0);
}

#[test]
fn model_16_threads_first_committer_wins_and_consistent_snapshots() {
    finishes("16 threads", || transfer_model(16, 40));
}

#[test]
fn model_64_threads_first_committer_wins_and_consistent_snapshots() {
    finishes("64 threads", || transfer_model(64, 12));
}

// Same key par commits ka order = ts order: har safal writer ki value apne ts par padhi jaati hai, aur ts order mein har
// writer ne pichhle writer ko dekha tha.
#[test]
fn same_key_commit_order_equals_ts_order() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let writers: Vec<_> = (0..16)
        .map(|t| {
            let mgr = Arc::clone(&mgr);
            std::thread::spawn(move || {
                let mut got = Vec::new();
                for i in 0..20 {
                    let value = format!("{t}-{i}");
                    loop {
                        let mut txn = mgr.begin();
                        txn.put(b"hot", value.as_bytes()).unwrap();
                        let read_ts = txn.read_ts().0;
                        match txn.commit() {
                            Ok(ts) => {
                                got.push((ts.0, read_ts, value));
                                break;
                            }
                            Err(TxnError::Conflict) => std::thread::yield_now(),
                            Err(e) => panic!("{e}"),
                        }
                    }
                }
                got
            })
        })
        .collect();
    let mut all: Vec<(u64, u64, String)> = writers
        .into_iter()
        .flat_map(|w| w.join().unwrap())
        .collect();
    all.sort();
    assert_eq!(all.len(), 320);
    let mut prev = 0;
    for (ts, read_ts, value) in &all {
        assert!(*read_ts >= prev, "ts {ts} ne ts {prev} ko dekhe bina likha");
        prev = *ts;
        let stored = mgr.engine().get_at(b"hot", Ts(*ts)).unwrap().unwrap();
        assert_eq!(&stored[..], value.as_bytes());
    }
}

// Ek client, 1000 pipelined commits: fsync 1000 se bahut kam. Sirf aakhri handle par `wait` karna bhi atakta nahi, kyunki
// ek fsync saare pehle wale ts ko durable mark karta hai.
#[test]
fn thousand_pipelined_commits_from_one_client_share_fsyncs() {
    finishes("1000 pipelined", || {
        let dir = TempDir::new().unwrap();
        let mgr = open(&dir);
        let before = syncs(&mgr);
        let mut handles: Vec<_> = (0..1000)
            .map(|i| put_async(&mgr, &format!("k{i:04}"), "v"))
            .collect();
        // Abhi tak koi fsync nahi, isliye kuch bhi visible nahi.
        assert_eq!(mgr.last_committed(), Ts(0));
        assert_eq!(mgr.begin().get(b"k0000").unwrap(), None);
        let last = handles.pop().unwrap();
        assert_eq!(last.wait().unwrap(), Ts(1000));
        assert_eq!(mgr.last_committed(), Ts(1000));
        for h in handles {
            h.wait().unwrap();
        }
        let used = syncs(&mgr) - before;
        assert!(used <= 5, "1000 commits ke liye {used} fsyncs");
        assert_eq!(mgr.stats().commits, 1000);
        assert_eq!(mgr.commit_metrics().phase1_count, 1000);
        assert!(mgr.commit_metrics().sync_waits >= 1);
        drop(mgr);
        // Reopen: sab durable.
        let mgr = open(&dir);
        assert_eq!(mgr.last_committed(), Ts(1000));
        assert_eq!(mgr.snapshot().scan(b"k", b"l").unwrap().count(), 1000);
    });
}

// Ring (in-flight seema) se zyada commits bina `wait` ke: commit_async khud purane durable karwata hai, atakta nahi.
#[test]
fn pipeline_longer_than_the_window_does_not_deadlock() {
    finishes("window", || {
        let dir = TempDir::new().unwrap();
        let engine = Arc::new(MvccDb::open(dir.path()).unwrap());
        let mgr = TxnManager::open_with_window(engine, 8).unwrap();
        let handles: Vec<_> = (0..100)
            .map(|i| put_async(&mgr, &format!("k{i:03}"), "v"))
            .collect();
        assert!(mgr.commit_metrics().window_stalls > 0);
        for h in handles {
            h.wait().unwrap();
        }
        assert_eq!(mgr.last_committed(), Ts(100));
    });
}

// Pending commit: aam `begin` ko nahi dikhta, `begin_after` ko dikhta hai; GC watermark durable prefix se upar nahi jaata.
// Same key par purane snapshot wala doosra writer turant Conflict paata hai.
#[test]
fn pending_commit_is_visible_only_to_begin_after_and_still_conflicts() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let mut old = mgr.begin();
    let h = put_async(&mgr, "k", "v1");
    assert_eq!(h.ts(), Ts(1));
    assert_eq!(mgr.begin().get(b"k").unwrap(), None);
    old.put(b"k", b"lost").unwrap();
    assert!(matches!(old.commit_async(), Err(TxnError::Conflict)));
    let mut next = mgr.begin_after(h.ts());
    assert_eq!(next.read_ts(), Ts(1));
    assert_eq!(&next.get(b"k").unwrap().unwrap()[..], b"v1");
    assert_eq!(
        mgr.engine().gc_watermark(),
        Ts(0),
        "watermark durable se aage"
    );
    // Apne pichhle commit ke upar likhna conflict nahi.
    next.put(b"k", b"v2").unwrap();
    let h2 = next.commit_async().unwrap();
    assert_eq!(mgr.last_committed(), Ts(0));
    h2.wait().unwrap();
    assert_eq!(mgr.last_committed(), Ts(2));
    assert_eq!(mgr.engine().gc_watermark(), Ts(2));
    assert_eq!(&mgr.begin().get(b"k").unwrap().unwrap()[..], b"v2");
    h.wait().unwrap();
}

// Handle drop karna = wait: commit adhar mein nahi rehta.
#[test]
fn dropping_a_handle_still_completes_the_commit() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    drop(put_async(&mgr, "k", "v"));
    assert_eq!(mgr.last_committed(), Ts(1));
    assert_eq!(mgr.stats().commits, 1);
}

// `begin_after` doosre thread ke chhote ts ke APPEND hone tak rukta hai, warna apna hi write (ts 2) snapshot mein nahi aata.
#[test]
fn begin_after_waits_for_earlier_timestamps_to_be_appended() {
    let dir = TempDir::new().unwrap();
    let mgr = open(&dir);
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(Some(release_rx));
    mgr.set_before_write_hook(Some(Arc::new(move |ts| {
        if ts == 1 {
            if let Some(rx) = release_rx.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
    })));
    let a = {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || put_async(&mgr, "a", "1").wait())
    };
    wait_until("a ko ts 1 mila", || mgr.tracked_keys() == 1);
    let b = put_async(&mgr, "b", "2");
    assert_eq!(b.ts(), Ts(2));
    let reader = {
        let mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let t = mgr.begin_after(Ts(2));
            (t.read_ts(), t.get(b"a").unwrap(), t.get(b"b").unwrap())
        })
    };
    // `is_finished` wali shart: bug ho (ruke bina laute) to bhi aage badho aur neeche assert fail ho. Yahan panic karte to
    // `b` handle ka Drop ts 1 ke intezaar mein test ko latka deta.
    wait_until("begin_after ruka hai", || {
        mgr.waiting_commits() == 1 || reader.is_finished()
    });
    release_tx.send(()).unwrap();
    let (read_ts, a_value, b_value) = reader.join().unwrap();
    assert_eq!(read_ts, Ts(2));
    assert!(a_value.is_some() && b_value.is_some());
    assert_eq!(a.join().unwrap().unwrap(), Ts(1));
    b.wait().unwrap();
}

// Poison path pipeline mein: fail se chhote ts wala commit ack ho sakta hai, fail wala Storage error, baad wale Poisoned.
#[test]
fn write_failure_in_a_pipeline_stops_every_later_commit() {
    finishes("poison", || {
        let dir = TempDir::new().unwrap();
        let mgr = open(&dir);
        let first = put_async(&mgr, "a", "1");
        mgr.inject_write_failure();
        let mut t = mgr.begin();
        t.put(b"b", b"2").unwrap();
        assert!(matches!(t.commit_async(), Err(TxnError::Storage(_))));
        assert!(mgr.poisoned().is_some());
        assert_eq!(first.wait().unwrap(), Ts(1));
        let mut t = mgr.begin();
        t.put(b"c", b"3").unwrap();
        assert!(matches!(t.commit_async(), Err(TxnError::Poisoned(_))));
        // Poison ke baad `begin_after` atakta nahi, aur jo likha hi nahi gaya wo nahi dikhata.
        let t = mgr.begin_after(Ts(2));
        assert_eq!(t.read_ts(), Ts(1));
        assert_eq!(mgr.last_committed(), Ts(1));
    });
}
