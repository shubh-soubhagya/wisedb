use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use tempfile::tempdir;

use super::*;
use crate::manifest::CrashPoint;
use crate::{CompactionStrategy, DbOptions, Engine, MvccDb, MvccEngine, SyncMode, Ts, WriteBatch};

type Rows = BTreeMap<Vec<u8>, Vec<u8>>;

fn opts() -> DbOptions {
    DbOptions {
        memtable_size_limit: 2048,
        target_file_size: 2048,
        l1_bytes: 8192,
        ..DbOptions::default()
    }
}

fn open(dir: &Path) -> Db {
    Db::open_with_options(dir, opts()).unwrap()
}

fn rows(db: &Db) -> Rows {
    db.scan(b"", &[0xff; 8])
        .unwrap()
        .map(|r| r.map(|(k, v)| (k.to_vec(), v.to_vec())).unwrap())
        .collect()
}

fn put(db: &Db, key: impl AsRef<[u8]>, value: impl AsRef<[u8]>) {
    db.put(
        Bytes::copy_from_slice(key.as_ref()),
        Bytes::copy_from_slice(value.as_ref()),
    )
    .unwrap();
}

// Kai families, kai levels, tombstones, aur MemTable mein pada data.
fn fill(db: &Db, tag: &str, n: usize) {
    for (prefix, strategy) in [
        (&b"s/"[..], CompactionStrategy::SizeTiered),
        (b"w/", CompactionStrategy::TimeWindow { window_secs: 60 }),
        (b"l/", CompactionStrategy::Leveled),
    ] {
        db.declare_family(&[prefix.to_vec()], strategy).unwrap();
    }
    for i in 0..n {
        for prefix in ["a/", "s/", "w/", "l/"] {
            put(
                db,
                format!("{prefix}{:05}", i % (n / 2 + 1)),
                format!("{tag}-{i}-{}", "x".repeat(40)),
            );
        }
        if i % 7 == 0 {
            db.delete(Bytes::from(format!("a/{:05}", i / 2))).unwrap();
        }
    }
}

fn install(db: &Db, from: &Path) -> Result<()> {
    let staged = StagedCheckpoint::open(from)?;
    staged.verify()?;
    db.commit_install(db.prepare_install(staged)?)
}

// Folder mein kaun si `.sst` / `.wal` hain.
fn data_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".sst") || n.ends_with(".wal"))
        .collect();
    names.sort();
    names
}

#[test]
fn checkpoint_opens_as_the_same_database() {
    let tmp = tempdir().unwrap();
    let db = open(&tmp.path().join("db"));
    fill(&db, "v", 200);
    let before = rows(&db);
    let made = db.checkpoint(tmp.path().join("cp")).unwrap();
    assert!(made.linked > 0, "{made:?}");
    // Baad ki writes checkpoint mein nahi.
    put(&db, "a/after", "x");
    db.compact_all().unwrap();
    let copy = open(&tmp.path().join("cp"));
    assert_eq!(rows(&copy), before);
    // Families ki paribhasha bhi aayi: nayi writes usi family mein.
    assert_eq!(copy.family_stats().len(), 4);
    put(&copy, "s/00000", "new");
    drop(copy);
    assert_eq!(rows(&open(&tmp.path().join("cp")))[&b"s/00000"[..]], b"new");
    assert!(
        db.checkpoint(tmp.path().join("cp")).is_err(),
        "folder pehle se hai"
    );
}

// Har batch char families mein wahi number likhta hai: checkpoint mein charon barabar hone chahiye (ek hi pal).
#[test]
fn checkpoint_is_one_point_in_time_across_families_while_writes_run() {
    let tmp = tempdir().unwrap();
    let db = Arc::new(open(&tmp.path().join("db")));
    fill(&db, "v", 20);
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let (db, stop) = (Arc::clone(&db), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut n = 0u64;
            while !stop.load(Ordering::SeqCst) {
                n += 1;
                let mut batch = WriteBatch::new();
                for prefix in ["a/", "s/", "w/", "l/"] {
                    batch.put(format!("{prefix}marker").into(), n.to_string().into());
                    batch.put(
                        format!("{prefix}{:05}", n % 50).into(),
                        "y".repeat(100).into(),
                    );
                }
                db.write_batch(batch).unwrap();
            }
            n
        })
    };
    let mut last = 0u64;
    for round in 0..12 {
        let floor = db.get(b"a/marker").unwrap();
        let dir = tmp.path().join(format!("cp{round}"));
        db.checkpoint(&dir).unwrap();
        let copy = open(&dir);
        let got: Vec<_> = ["a/", "s/", "w/", "l/"]
            .iter()
            .map(|p| copy.get(format!("{p}marker").as_bytes()).unwrap())
            .collect();
        assert!(
            got.windows(2).all(|w| w[0] == w[1]),
            "families alag pal ki: {got:?}"
        );
        let number = |v: &Option<Bytes>| {
            v.as_ref()
                .map_or(0u64, |v| std::str::from_utf8(v).unwrap().parse().unwrap())
        };
        assert!(
            number(&got[0]) >= number(&floor).max(last),
            "ack hui write chhooti"
        );
        last = number(&got[0]);
    }
    stop.store(true, Ordering::SeqCst);
    assert!(writer.join().unwrap() >= last);
}

#[test]
fn compaction_cannot_delete_files_a_cut_still_needs() {
    let tmp = tempdir().unwrap();
    let live = tmp.path().join("db");
    let db = open(&live);
    fill(&db, "v", 200);
    db.flush().unwrap();
    let before = rows(&db);
    let cut = db.begin_checkpoint().unwrap();
    let pinned: Vec<String> = cut.pinned.iter().map(|id| format!("{id:06}.sst")).collect();
    fill(&db, "w", 200);
    db.compact_all().unwrap();
    let files = data_files(&live);
    assert!(pinned.iter().all(|f| files.contains(f)));
    cut.write_to(&tmp.path().join("cp")).unwrap();
    // Pin chhootte hi purani files gayab, par checkpoint ke link zinda.
    drop(cut);
    let files = data_files(&live);
    assert!(
        !pinned.iter().all(|f| files.contains(f)),
        "purani files padi reh gayi"
    );
    assert_eq!(rows(&open(&tmp.path().join("cp"))), before);
}

#[test]
fn crash_while_writing_a_checkpoint_never_leaves_a_usable_half() {
    for point in [
        CheckpointCrash::AfterLinks,
        CheckpointCrash::BeforeManifest,
        CheckpointCrash::BeforeRename,
    ] {
        let tmp = tempdir().unwrap();
        let db = open(&tmp.path().join("db"));
        fill(&db, "v", 100);
        let before = rows(&db);
        let dir = tmp.path().join("cp");
        let mut cut = db.begin_checkpoint().unwrap();
        cut.crash = Some(point);
        assert!(db.checkpoint_from(&cut, &dir).is_err());
        drop(cut);
        assert!(!dir.exists(), "{point:?}");
        // Dobara koshish adhoore folder par nahi atakti, aur asli data ko kuch nahi hua.
        db.checkpoint(&dir).unwrap();
        assert_eq!(rows(&open(&dir)), before, "{point:?}");
        assert_eq!(rows(&db), before);
    }
}

#[test]
fn install_replaces_everything_and_leaves_no_old_files() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 200);
    let want = rows(&source);
    source.checkpoint(tmp.path().join("cp")).unwrap();
    let live = tmp.path().join("db");
    let db = open(&live);
    // Purana data: alag families, aur aisi keys jo naye mein hain hi nahi.
    db.declare_family(&[b"old/".to_vec()], CompactionStrategy::SizeTiered)
        .unwrap();
    for i in 0..300 {
        put(&db, format!("old/{i:05}"), "o".repeat(60));
        put(&db, format!("a/{i:05}"), "o".repeat(60));
    }
    let old = rows(&db);
    // Khula iterator apna purana data poora dega.
    let open_scan = db.scan(b"", &[0xff; 8]).unwrap();
    install(&db, &tmp.path().join("cp")).unwrap();
    let seen: Rows = open_scan
        .map(|r| r.map(|(k, v)| (k.to_vec(), v.to_vec())).unwrap())
        .collect();
    assert_eq!(seen, old);
    assert_eq!(rows(&db), want);
    assert_eq!(db.family_stats().len(), 4);
    // Baad ki writes, flush, compaction aur reopen: sab naye data par.
    put(&db, "a/00001", "after");
    db.flush().unwrap();
    db.compact_all().unwrap();
    let mut want = want;
    want.insert(b"a/00001".to_vec(), b"after".to_vec());
    assert_eq!(rows(&db), want);
    let ids: Vec<String> = db
        .inner
        .snapshot()
        .tables()
        .map(|t| format!("{:06}.sst", t.id))
        .collect();
    let on_disk = data_files(&live);
    assert_eq!(
        on_disk.iter().filter(|f| f.ends_with(".sst")).count(),
        ids.len()
    );
    assert_eq!(on_disk.iter().filter(|f| f.ends_with(".wal")).count(), 1);
    drop(db);
    assert_eq!(rows(&open(&live)), want);
}

// Swap ke har kadam par "crash": dobara kholne par poora purana ya poora naya.
#[test]
fn crash_at_any_step_of_the_install_reopens_as_all_old_or_all_new() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 120);
    let new = rows(&source);
    enum At {
        Install(InstallCrash),
        Manifest(CrashPoint),
    }
    let steps = [
        (At::Install(InstallCrash::FilesMoved), false),
        (At::Install(InstallCrash::WalReady), false),
        (At::Manifest(CrashPoint::HalfWritten), false),
        (At::Manifest(CrashPoint::BeforeCurrent), false),
        (At::Manifest(CrashPoint::AfterCurrent), true),
        (At::Install(InstallCrash::Committed), true),
    ];
    for (n, (at, committed)) in steps.into_iter().enumerate() {
        let cp = tmp.path().join(format!("cp{n}"));
        source.checkpoint(&cp).unwrap();
        let live = tmp.path().join(format!("db{n}"));
        let db = open(&live);
        fill(&db, "old", 90);
        put(&db, "a/unflushed", "sirf WAL mein");
        let old = rows(&db);
        match at {
            At::Install(point) => db.crash_next_install(point),
            At::Manifest(point) => db.crash_next_manifest_rewrite(point),
        }
        assert!(install(&db, &cp).is_err(), "kadam {n}");
        drop(db);
        let db = open(&live);
        assert_eq!(
            rows(&db),
            if committed { new.clone() } else { old },
            "kadam {n}"
        );
        // Safai: jo files manifest mein nahi wo bachi nahi.
        let live_ids = db.inner.snapshot().tables().count();
        let on_disk = data_files(&live);
        assert_eq!(
            on_disk.iter().filter(|f| f.ends_with(".sst")).count(),
            live_ids
        );
        put(&db, "a/zzz", "1");
        drop(db);
        assert!(rows(&open(&live)).contains_key(&b"a/zzz"[..]));
    }
}

// `CURRENT` badalne ke baad install fail ho to purana `Db` naye manifest mein kuch nahi likh sakta.
#[test]
fn a_compaction_after_a_failed_commit_cannot_bring_old_data_back() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 120);
    let new = rows(&source);
    source.checkpoint(tmp.path().join("cp")).unwrap();
    let live = tmp.path().join("db");
    let db = open(&live);
    fill(&db, "old", 90);
    db.flush().unwrap();
    db.crash_next_manifest_rewrite(CrashPoint::AfterCurrent);
    assert!(install(&db, &tmp.path().join("cp")).is_err());
    // Wahi jo background compactor fail-stop ke baad bhi kar sakta hai.
    let _ = db.inner.compact(true, true);
    drop(db);
    assert_eq!(rows(&open(&live)), new);
}

#[test]
fn a_dropped_prepare_changes_nothing() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 100);
    source.checkpoint(tmp.path().join("cp")).unwrap();
    let live = tmp.path().join("db");
    let db = open(&live);
    fill(&db, "old", 60);
    db.flush().unwrap();
    db.compact_all().unwrap();
    let (old, files) = (rows(&db), data_files(&live));
    let staged = StagedCheckpoint::open(&tmp.path().join("cp")).unwrap();
    let ready = db.prepare_install(staged).unwrap();
    assert!(data_files(&live).len() > files.len());
    drop(ready);
    assert_eq!(data_files(&live), files);
    assert_eq!(rows(&db), old);
}

// Install ke dauran compaction, flush aur nayi families chal rahi hon: na deadlock, na mila-jula data.
#[test]
fn install_races_with_writes_flush_and_compaction() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 150);
    let want = rows(&source);
    let db = Arc::new(open(&tmp.path().join("db")));
    fill(&db, "old", 60);
    let stop = Arc::new(AtomicBool::new(false));
    let threads: Vec<_> = (0..3)
        .map(|n| {
            let (db, stop) = (Arc::clone(&db), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut i = 0u32;
                while !stop.load(Ordering::SeqCst) {
                    i += 1;
                    match n {
                        // Ye keys kisi bhi install mein nahi: bas shor.
                        0 => put(&db, format!("s/noise{:03}", i % 200), "z".repeat(80)),
                        1 => db.compact_all().unwrap(),
                        _ => {
                            let prefix = format!("f{}/", i % 40).into_bytes();
                            db.declare_family(&[prefix], CompactionStrategy::SizeTiered)
                                .unwrap();
                            db.flush().unwrap();
                        }
                    }
                }
            })
        })
        .collect();
    for round in 0..6 {
        let cp = tmp.path().join(format!("cp{round}"));
        source.checkpoint(&cp).unwrap();
        install(&db, &cp).unwrap();
        let mut now = rows(&db);
        now.retain(|k, _| !k.starts_with(b"s/noise"));
        assert_eq!(now, want, "round {round}");
    }
    stop.store(true, Ordering::SeqCst);
    for t in threads {
        t.join().unwrap();
    }
    drop(db);
    let db = open(&tmp.path().join("db"));
    let mut now = rows(&db);
    now.retain(|k, _| !k.starts_with(b"s/noise"));
    assert_eq!(now, want);
}

#[test]
fn broken_or_hostile_checkpoints_are_rejected_before_anything_changes() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 100);
    let db = open(&tmp.path().join("db"));
    put(&db, "k", "v");
    let fresh = |name: &str| {
        let dir = tmp.path().join(name);
        source.checkpoint(&dir).unwrap();
        dir
    };
    // Khaali folder khaali database nahi mana jaata.
    let empty = tmp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(install(&db, &empty).is_err());
    // Manifest ki ginayi ek file gayab.
    let dir = fresh("missing");
    let victim = StagedCheckpoint::open(&dir).unwrap().table_names()[0].clone();
    std::fs::remove_file(dir.join(&victim)).unwrap();
    assert!(install(&db, &dir).is_err());
    // Data block mein ek bit (link todkar, warna source ki file bhi kharab hoti).
    let dir = fresh("flipped");
    let mut data = std::fs::read(dir.join(&victim)).unwrap();
    data[10] ^= 1;
    std::fs::remove_file(dir.join(&victim)).unwrap();
    std::fs::write(dir.join(&victim), data).unwrap();
    assert!(install(&db, &dir).is_err());
    // Bahut badi file id: hamari id ginti overflow na ho.
    let dir = fresh("huge-id");
    let (mut manifest, _) = Manifest::open(&dir).unwrap();
    manifest
        .append(&VersionEdit {
            next_file_id: Some(u64::MAX),
            ..VersionEdit::default()
        })
        .unwrap();
    drop(manifest);
    assert!(StagedCheckpoint::open(&dir).is_err());
    assert_eq!(rows(&db).len(), 1);
    put(&db, "k2", "v");
}

// Checkpoint se MVCC marker bina Db khole padha jaata hai, aur TTL / tombstone / merge versions jaise ke taise aate hain.
#[test]
fn staged_marker_read_sees_the_newest_version() {
    let tmp = tempdir().unwrap();
    let db = MvccDb::new(
        Db::open_with_options(
            tmp.path().join("db"),
            DbOptions {
                sync_mode: SyncMode::OsDecides,
                ..opts()
            },
        )
        .unwrap(),
    );
    for ts in 1..=5u64 {
        let mut batch = WriteBatch::new();
        batch.put("marker".into(), ts.to_string().into());
        batch.put("marker2".into(), "other".into());
        if ts == 3 {
            batch.put("gone".into(), "x".into());
        }
        if ts == 4 {
            batch.delete("gone".into());
        }
        db.write_batch_at(batch, Ts(ts)).unwrap();
    }
    db.inner().checkpoint(tmp.path().join("cp")).unwrap();
    let staged = StagedCheckpoint::open(&tmp.path().join("cp")).unwrap();
    assert_eq!(staged.get_latest(b"marker").unwrap().unwrap(), "5");
    assert_eq!(staged.get_latest(b"gone").unwrap(), None);
    assert_eq!(staged.get_latest(b"mark").unwrap(), None);
}

#[test]
fn a_cut_outlives_its_database() {
    let tmp = tempdir().unwrap();
    let live = tmp.path().join("db");
    let db = open(&live);
    fill(&db, "v", 60);
    let before = rows(&db);
    let cut = db.begin_checkpoint().unwrap();
    drop(db);
    // Folder ka lock chhoot chuka: dobara khulna chahiye.
    let db = open(&live);
    drop(cut);
    assert_eq!(rows(&db), before);
}

// Jo compaction install se PEHLE ke lock ke intezaar mein thi use lock milne par kaam chhodna hai: wo lock naye data ko
// kisi doosri compaction se nahi bachata, aur do compactions ek hi tables utha leti.
#[test]
fn a_compaction_lock_from_before_an_install_is_not_trusted() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 60);
    source.checkpoint(tmp.path().join("cp")).unwrap();
    let db = open(&tmp.path().join("db"));
    fill(&db, "old", 60);
    db.declare_family(&[b"gone/".to_vec()], CompactionStrategy::Leveled)
        .unwrap();
    let ctls = |db: &Db| -> Vec<(u32, Arc<FamilyCtl>)> {
        let state = db.inner.snapshot();
        let all = state.families.iter();
        all.map(|(&id, f)| (id, Arc::clone(&f.ctl))).collect()
    };
    let old = ctls(&db);
    assert!(old.iter().all(|(id, ctl)| db.inner.ctl_current(*id, ctl)));
    install(&db, &tmp.path().join("cp")).unwrap();
    assert!(!old.iter().any(|(id, ctl)| db.inner.ctl_current(*id, ctl)));
    let new = ctls(&db);
    assert_eq!(new.len() + 1, old.len());
    assert!(new.iter().all(|(id, ctl)| db.inner.ctl_current(*id, ctl)));
}

// Flush file likh chuka ho par manifest mein na joda ho: install beech mein ghusta to purane data ki table naye manifest mein
// jud jaati. `flush_gate` pakadna = flush beech mein. Intezaar yahan sirf galti pakadne ke liye hai: sahi code par install
// kitni bhi der mein gate chhoone se pehle poora nahi ho sakta.
#[test]
fn an_install_waits_for_a_running_flush() {
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 60);
    source.checkpoint(tmp.path().join("cp")).unwrap();
    let db = Arc::new(open(&tmp.path().join("db")));
    fill(&db, "old", 60);
    db.flush().unwrap();
    let old = rows(&db);
    let gate = db.inner.flush_gate.lock().unwrap();
    let (other, cp) = (Arc::clone(&db), tmp.path().join("cp"));
    let installer = std::thread::spawn(move || install(&other, &cp));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < end {
        assert!(!installer.is_finished(), "install flush ke beech ghus gaya");
        std::thread::yield_now();
    }
    assert_eq!(rows(&db), old);
    drop(gate);
    installer.join().unwrap().unwrap();
    assert_eq!(rows(&db), rows(&source));
}

// WAL mein ja chuka par MemTable mein abhi na pahuncha write (0061): install uske poore hone tak ruke, aur uske baad sirf
// naya data dikhe. 300 ms sirf galat code ko aage nikalne ka mauka hai; sahi code hook chhodne se pehle poora ho hi nahi sakta.
#[test]
fn an_install_waits_for_an_insert_that_is_still_on_its_way() {
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;
    let tmp = tempdir().unwrap();
    let source = open(&tmp.path().join("src"));
    fill(&source, "new", 60);
    source.checkpoint(tmp.path().join("cp")).unwrap();
    let db = Arc::new(open(&tmp.path().join("db")));
    let (reached_tx, reached) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(Some(gate));
    db.set_before_insert_hook(Arc::new(move || {
        let first = gate.lock().unwrap().take();
        if let Some(gate) = first {
            let _ = reached_tx.send(());
            let _ = gate.recv();
        }
    }));
    let writer = {
        let db = Arc::clone(&db);
        std::thread::spawn(move || {
            let mut batch = WriteBatch::new();
            batch.put(Bytes::from("a/late"), Bytes::from("old"));
            db.write_versions_deferred(batch, crate::Durability::Async)
                .unwrap();
        })
    };
    reached.recv_timeout(Duration::from_secs(30)).unwrap();
    let (tx, installed) = mpsc::channel();
    let installer = {
        let (db, cp) = (Arc::clone(&db), tmp.path().join("cp"));
        std::thread::spawn(move || {
            install(&db, &cp).unwrap();
            let _ = tx.send(());
        })
    };
    let early = installed.recv_timeout(Duration::from_millis(300));
    release.send(()).unwrap();
    writer.join().unwrap();
    installer.join().unwrap();
    assert!(early.is_err(), "install adhoore insert se aage nikal gaya");
    assert_eq!(rows(&db), rows(&source));
}
