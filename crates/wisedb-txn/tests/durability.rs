//! Day 40 (txn): level ka faisla, Async commit ki visibility, aur crash (process turant khatam) ke baad kya bachta hai.

use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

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

// Shart sach hone tak dekhte raho (30 s ki seema).
fn until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < end, "shart poori nahi hui");
        std::thread::yield_now();
    }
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

// Async commit (ts 2) pehle so gaya, chhota Strict (ts 1) baad mein append hua aur uska handle kisi ne wait nahi kiya: Async
// ko jaagkar uska fsync khud chalana hai, warna wo hamesha sota rehta.
#[test]
fn sleeping_async_commit_drives_a_strict_one_that_lands_later() {
    let dir = TempDir::new().unwrap();
    let m = open(dir.path());
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    // ts 1 append se pehle ruka rahta hai.
    m.set_before_write_hook(Some(Arc::new(move |ts| {
        if ts == 1 {
            let _ = gate.lock().unwrap().recv();
        }
    })));
    let strict = {
        let m = Arc::clone(&m);
        std::thread::spawn(move || {
            let mut t = m.begin();
            t.put(b"s", b"v").unwrap();
            t.commit_async().unwrap()
        })
    };
    until(|| m.tracked_keys() == 1);
    let (acked, ack) = mpsc::channel();
    let later = {
        let m = Arc::clone(&m);
        std::thread::spawn(move || {
            put(&m, "a", Some(Async));
            acked.send(()).unwrap();
        })
    };
    until(|| m.waiting_commits() == 1);
    release.send(()).unwrap();
    let handle = strict.join().unwrap();
    // `handle` abhi zinda hai aur uspar koi `wait` nahi.
    ack.recv_timeout(Duration::from_secs(30))
        .expect("Async commit so hi gaya");
    assert_eq!(syncs(&m), 1);
    handle.wait().unwrap();
    later.join().unwrap();
}

// Sirf Async commits (koi Strict nahi jo sabko jaga de): ts 1 ruka hai, ts 2 aur 3 uske peeche so rahe hain. Ts 1 aate hi
// dono jaagne chahiye.
#[test]
fn async_commits_behind_a_hole_wake_when_it_fills() {
    let dir = TempDir::new().unwrap();
    let m = open(dir.path());
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    m.set_before_write_hook(Some(Arc::new(move |ts| {
        if ts == 1 {
            let _ = gate.lock().unwrap().recv();
        }
    })));
    let (acked, ack) = mpsc::channel();
    for n in 1..=3u64 {
        let (m2, acked) = (Arc::clone(&m), acked.clone());
        std::thread::spawn(move || {
            put(&m2, &format!("k{n}"), Some(Async));
            acked.send(n).unwrap();
        });
        // Ts isi order mein bantein, aur ts 2, 3 sach mein so jaayein.
        until(|| m.tracked_keys() == n as usize && m.waiting_commits() == n - 1);
    }
    release.send(()).unwrap();
    for _ in 0..3 {
        ack.recv_timeout(Duration::from_secs(30))
            .expect("chhed bharne par koi so hi gaya");
    }
    assert_eq!(syncs(&m), 0);
}

// Bahut saare threads, dono level mile hue, chhote ts jaan-boojh kar late: koi wakeup khoye to ye atak jaata hai. Har ack
// hua commit agle hi snapshot mein dikhna chahiye (read-your-writes).
#[test]
fn mixed_commits_from_many_threads_all_wake_up() {
    const THREADS: usize = 24;
    const EACH: usize = 150;
    let dir = TempDir::new().unwrap();
    let m = open(dir.path());
    m.set_before_write_hook(Some(Arc::new(|ts| {
        if ts % 7 == 0 {
            std::thread::yield_now();
        }
    })));
    let (done, all_done) = mpsc::channel();
    for t in 0..THREADS {
        let (m, done) = (Arc::clone(&m), done.clone());
        std::thread::spawn(move || {
            for i in 0..EACH {
                let key = format!("k{t}-{i}");
                let level = if (t + i) % 5 == 0 { Strict } else { Async };
                put(&m, &key, Some(level));
                assert!(m.begin().get(key.as_bytes()).unwrap().is_some());
            }
            done.send(()).unwrap();
        });
    }
    for _ in 0..THREADS {
        all_done
            .recv_timeout(Duration::from_secs(120))
            .expect("koi commit kabhi nahi jaga");
    }
    assert_eq!(m.last_committed().0, (THREADS * EACH) as u64);
}

// Async commits 12 threads se, MemTable itna chhota ki lagataar freeze / flush ho: har snapshot mein utni hi rows jitna uska
// `read_ts` (har commit ek row), aur band karke kholne par bhi sab. MemTable insert lock ke bahar hai, isliye freeze ke
// beech chhoota insert ya aadha dikhta commit yahin pakda jaata hai.
#[test]
fn snapshots_have_no_holes_while_memtables_rotate_under_async_writers() {
    const THREADS: u64 = 12;
    const EACH: u64 = 400;
    let dir = TempDir::new().unwrap();
    let options = DbOptions {
        memtable_size_limit: 4096,
        ..DbOptions::default()
    };
    let total = THREADS * EACH;
    {
        let db = Db::open_with_options(dir.path(), options).unwrap();
        let m = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let m = &m;
                s.spawn(move || {
                    for i in 0..EACH {
                        put(m, &format!("k{t:02}-{i:04}"), Some(Async));
                    }
                });
            }
            let m = &m;
            s.spawn(move || {
                let mut read_ts = 0;
                while read_ts < total {
                    let snap = m.snapshot();
                    read_ts = snap.read_ts().0;
                    let rows = snap.scan(b"k", b"l").unwrap().map(Result::unwrap).count();
                    assert_eq!(rows as u64, read_ts, "snapshot mein chhed");
                }
            });
        });
        assert!(
            m.engine().inner().metrics().flushes > 10,
            "rotation hua hi nahi"
        );
    }
    let m = open(dir.path());
    assert_eq!(m.last_committed().0, total);
    let rows = m.snapshot().scan(b"k", b"l").unwrap().count();
    assert_eq!(rows as u64, total);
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
