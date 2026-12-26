//! Day 61: HNSW graph ki checkpoint file. Restart, crash, kharab file, trim, cleanup: jawab har haal mein sahi.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, HnswSettings, Metric, ModelDb, TableSchema, VectorColDef,
    VectorHit,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const DIM: u16 = 8;

fn open(dir: &Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    // Background checkpoint tests ke beech na aaye: jahan chahiye wahan khud bulate hain.
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(3_600));
    db
}

fn create(db: &Arc<ModelDb>, name: &str, metric: Metric) -> TableSchema {
    let column = |name: &str, ty, nullable| ColumnDef {
        name: name.into(),
        ty,
        nullable,
    };
    let mut t = db.begin();
    let s = t
        .create_table(TableSchema {
            durability: None,
            id: 0,
            name: name.into(),
            model: DataModel::Relational,
            columns: vec![
                column("id", ColType::Int, false),
                column("emb", ColType::Vector { dim: DIM }, true),
            ],
            primary_key: vec![0],
            partition_key: vec![],
            clustering_key: vec![],
            vector_cols: vec![VectorColDef {
                col: 1,
                dim: DIM,
                metric,
                index_id: 0,
                hnsw: None,
            }],
            indexes: vec![],
            inverted: vec![],
            clustering_desc: vec![],
            conflict_mode: Default::default(),
            default_ttl_secs: None,
        })
        .unwrap();
    t.commit().unwrap();
    s
}

fn items(db: &Arc<ModelDb>) -> TableSchema {
    create(db, "items", Metric::L2)
}

// Deterministic "random" vector.
fn vector(seed: u64) -> Vec<f32> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
    (0..DIM)
        .map(|_| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((x >> 40) as f32 / 16_777_216.0) - 0.5
        })
        .collect()
}

// Sabse alag jagah: yahan wala vector dhoondna matlab wahi row.
fn far(x: f32) -> Vec<f32> {
    vec![x; usize::from(DIM)]
}

fn put(db: &Arc<ModelDb>, s: &TableSchema, id: i64, v: Vec<f32>) {
    let mut t = db.begin();
    t.upsert_row(s, vec![Datum::Int(id), Datum::Vector(v)])
        .unwrap();
    t.commit().unwrap();
}

fn insert(db: &Arc<ModelDb>, s: &TableSchema, ids: std::ops::Range<i64>) {
    let mut t = db.begin();
    for i in ids {
        t.upsert_row(s, vec![Datum::Int(i), Datum::Vector(vector(i as u64))])
            .unwrap();
    }
    t.commit().unwrap();
}

fn delete(db: &Arc<ModelDb>, s: &TableSchema, ids: impl IntoIterator<Item = i64>) {
    let mut t = db.begin();
    for i in ids {
        assert!(t.delete_row(s, &[Datum::Int(i)]).unwrap());
    }
    t.commit().unwrap();
}

fn ids(hits: &[VectorHit]) -> Vec<i64> {
    hits.iter()
        .map(|h| match h.pk[0] {
            Datum::Int(i) => i,
            _ => unreachable!(),
        })
        .collect()
}

fn search(db: &Arc<ModelDb>, s: &TableSchema, q: &[f32], k: usize) -> Vec<i64> {
    ids(&db.begin().vector_search_ann(s, "emb", q, k, 32).unwrap())
}

fn answers(db: &Arc<ModelDb>, s: &TableSchema) -> Vec<Vec<i64>> {
    (0..40)
        .map(|q| search(db, s, &vector(1_000_000 + q), 10))
        .collect()
}

fn recall(db: &Arc<ModelDb>, s: &TableSchema) -> f64 {
    let t = db.begin();
    let got = answers(db, s);
    let mut found = 0;
    for (q, got) in got.iter().enumerate() {
        let q = vector(1_000_000 + q as u64);
        let want: HashSet<i64> = ids(&t.vector_search(s, "emb", &q, 10).unwrap())
            .into_iter()
            .collect();
        found += got.iter().filter(|i| want.contains(i)).count();
    }
    found as f64 / (got.len() * 10) as f64
}

fn index_id(s: &TableSchema) -> u32 {
    s.vector_cols[0].index_id
}

fn file(dir: &Path, s: &TableSchema) -> PathBuf {
    dir.join("ann").join(format!("{}.hnsw", index_id(s)))
}

fn log_entries(db: &Arc<ModelDb>, s: &TableSchema) -> usize {
    let prefix = wisedb_model::keys::ann_log_prefix(index_id(s));
    let end = wisedb_model::keys::prefix_end(&prefix).unwrap();
    db.begin().raw().scan(&prefix, &end).unwrap().count()
}

// Graph banao, indexer idle, checkpoint.
fn checkpoint(db: &Arc<ModelDb>, s: &TableSchema) {
    search(db, s, &far(0.0), 1);
    db.wait_ann_indexed();
    assert!(db.checkpoint_ann(index_id(s)).unwrap());
}

// Condition poori hone tak dekho (sleep par tika assert nahi).
fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < deadline, "intezaar khatam: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restart_loads_the_same_graph_and_replays_later_writes() {
    for metric in [Metric::L2, Metric::Cosine] {
        let dir = tempfile::tempdir().unwrap();
        let (s, before, before_recall, tuned) = {
            let db = open(dir.path());
            create(&db, "items", metric);
            let mut t = db.begin();
            let settings = HnswSettings {
                m: Some(12),
                ef: None,
                recall: Some(80),
                ..HnswSettings::default()
            };
            let s = t.enable_ann("items", "emb", settings).unwrap();
            t.commit().unwrap();
            insert(&db, &s, 0..1_500);
            search(&db, &s, &far(0.0), 1);
            delete(&db, &s, 0..50); // file mein deleted nodes bhi
            checkpoint(&db, &s);
            let tuned = db.begin().tuned_ef(&s, "emb", 10).unwrap();
            assert!(tuned.is_some());
            (s.clone(), answers(&db, &s), recall(&db, &s), tuned)
        };
        let db = open(dir.path());
        assert_eq!(answers(&db, &s), before, "graph bilkul wahi hai");
        assert_eq!(recall(&db, &s), before_recall);
        let st = db.ann_stats();
        assert_eq!((st.loads, st.rejected_files), (1, 0));
        assert_eq!(db.ann_len(index_id(&s)), Some(1_450));
        assert_eq!(db.begin().tuned_ef(&s, "emb", 10).unwrap(), tuned);

        // Checkpoint ke baad ke badlav: naya, badla hua, hataya hua. Phir bina checkpoint ke restart.
        insert(&db, &s, 5_000..5_300);
        put(&db, &s, 100, far(50.0));
        delete(&db, &s, [200]);
        drop(db);
        let db = open(dir.path());
        assert_eq!(db.ann_len(index_id(&s)), None);
        let t = db.begin();
        assert_eq!(
            search(&db, &s, &vector(5_007), 1),
            ids(&t.vector_search(&s, "emb", &vector(5_007), 1).unwrap())
        );
        db.wait_ann_indexed();
        assert_eq!(db.ann_stats().loads, 1);
        assert_eq!(db.ann_len(index_id(&s)), Some(1_450 + 300 - 1));
        assert!(!search(&db, &s, &vector(200), 5).contains(&200));
        assert!(search(&db, &s, &far(50.0), 1_749).contains(&100));
        assert!(recall(&db, &s) >= before_recall - 0.03);
    }
}

// Crash checkpoint ke beech: purani file + poora log. Bachi `.tmp` ka koi asar nahi, aur khulte hi saaf.
#[test]
fn crash_during_a_checkpoint_keeps_the_old_file_and_the_log() {
    for step in ["graph", "written"] {
        let dir = tempfile::tempdir().unwrap();
        let s = {
            let db = open(dir.path());
            db.set_ann_trim_every(1);
            let s = items(&db);
            insert(&db, &s, 0..300);
            checkpoint(&db, &s);
            put(&db, &s, 1_000, far(9.0));
            delete(&db, &s, [7]);
            db.wait_ann_indexed();
            db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
                if at == step {
                    Err(std::io::Error::other("crash"))
                } else {
                    Ok(())
                }
            })));
            db.checkpoint_ann(index_id(&s)).unwrap_err();
            // Fail hue checkpoint ke baad ke commits: trim ab bhi purani file ke ts par ruka rahe.
            put(&db, &s, 1_001, far(-9.0));
            db.wait_ann_indexed();
            assert_eq!(log_entries(&db, &s), 3, "{step}");
            s
        };
        let tmp_files = || {
            std::fs::read_dir(dir.path().join("ann"))
                .unwrap()
                .filter(|e| {
                    let name = e.as_ref().unwrap().file_name();
                    name.to_string_lossy().ends_with(".tmp")
                })
                .count()
        };
        assert_eq!(tmp_files(), 1, "crash ki nakal ne tmp chhodi");
        let db = open(dir.path());
        assert_eq!(tmp_files(), 0);
        assert_eq!(search(&db, &s, &far(9.0), 1), vec![1_000]);
        assert_eq!(search(&db, &s, &far(-9.0), 1), vec![1_001]);
        assert!(!search(&db, &s, &vector(7), 5).contains(&7));
        db.wait_ann_indexed();
        assert_eq!(db.ann_len(index_id(&s)), Some(301));
        assert_eq!(db.ann_stats().loads, 1, "{step}");
    }
}

// File ka koi bhi hissa kharab, kata hua, ya doosre version ka: poora build, jawab sahi, aur phir nayi file kaam ki.
#[test]
fn a_damaged_file_falls_back_to_a_full_build() {
    let dir = tempfile::tempdir().unwrap();
    let (s, want) = {
        let db = open(dir.path());
        let s = items(&db);
        insert(&db, &s, 0..200);
        checkpoint(&db, &s);
        put(&db, &s, 1_000, far(9.0));
        (s.clone(), answers(&db, &s))
    };
    let path = file(dir.path(), &s);
    let good = std::fs::read(&path).unwrap();
    let check = |bytes: &[u8], why: &str| {
        std::fs::write(&path, bytes).unwrap();
        let db = open(dir.path());
        assert_eq!(search(&db, &s, &far(9.0), 1), vec![1_000], "{why}");
        db.wait_ann_indexed();
        assert_eq!(db.ann_len(index_id(&s)), Some(201), "{why}");
        let st = db.ann_stats();
        assert_eq!((st.loads, st.rejected_files), (0, 1), "{why}");
    };
    // Header, meta, aur aage har section mein kahin na kahin ek bit.
    for at in (0..good.len()).step_by(good.len() / 25) {
        let mut b = good.clone();
        b[at] ^= 0x10;
        check(&b, &format!("byte {at}"));
    }
    let mut version = good.clone();
    version[8] += 1;
    check(&version, "anjaana version");
    for len in [0, 5, 60, good.len() / 2, good.len() - 1] {
        check(&good[..len], &format!("{len} bytes par kata"));
    }
    let mut long = good.clone();
    long.push(0);
    check(&long, "ant mein faaltu byte");

    // Nayi checkpoint kharab file ko badal deti hai.
    {
        let db = open(dir.path());
        checkpoint(&db, &s);
    }
    let db = open(dir.path());
    assert_eq!(answers(&db, &s).len(), want.len());
    assert_eq!(
        (db.ann_stats().loads, db.ann_stats().rejected_files),
        (1, 0)
    );
}

// Doosre index / metric / params ki (crc se sahi) file: kabhi use nahi hoti.
#[test]
fn a_file_of_another_index_or_other_params_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = {
        let db = open(dir.path());
        let a = items(&db);
        let b = create(&db, "other", Metric::Cosine);
        insert(&db, &a, 0..100);
        insert(&db, &b, 100..200);
        checkpoint(&db, &a);
        checkpoint(&db, &b);
        (a, b)
    };
    let saved = std::fs::read(file(dir.path(), &a)).unwrap();
    std::fs::copy(file(dir.path(), &b), file(dir.path(), &a)).unwrap();
    let a = {
        let db = open(dir.path());
        assert_eq!(search(&db, &a, &vector(5), 1), vec![5]);
        assert_eq!(db.ann_stats().rejected_files, 1);
        // Ab `M` badlo: purani file commit ke saath hatni chahiye.
        checkpoint(&db, &a);
        let mut t = db.begin();
        let settings = HnswSettings {
            m: Some(8),
            ..Default::default()
        };
        let a = t.enable_ann("items", "emb", settings).unwrap();
        assert!(file(dir.path(), &a).exists(), "commit se pehle nahi");
        t.commit().unwrap();
        assert!(!file(dir.path(), &a).exists());
        a
    };
    // Kisi wajah se purani file bachi rah gayi ho.
    std::fs::write(file(dir.path(), &a), saved).unwrap();
    let db = open(dir.path());
    assert_eq!(search(&db, &a, &vector(5), 1), vec![5]);
    assert_eq!(db.ann_stats().rejected_files, 1);
}

// Table hatna: file bhi. Commit ke turant baad crash hua ho (file bachi) to khulte waqt saaf.
#[test]
fn dropping_a_table_removes_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let (gone, kept) = (items(&db), create(&db, "kept", Metric::L2));
    for s in [&gone, &kept] {
        insert(&db, s, 0..50);
        checkpoint(&db, s);
    }
    let path = file(dir.path(), &gone);
    let saved = std::fs::read(&path).unwrap();
    // Rollback par kuch nahi hatta.
    let mut t = db.begin();
    t.drop_table("items").unwrap();
    t.rollback();
    assert!(path.exists());
    let mut t = db.begin();
    t.drop_table("items").unwrap();
    t.commit().unwrap();
    assert!(!path.exists());
    assert_eq!(db.ann_len(index_id(&gone)), None);
    drop(db);
    std::fs::write(&path, saved).unwrap();
    let _db = open(dir.path());
    assert!(!path.exists(), "anaath file saaf");
    assert!(file(dir.path(), &kept).exists());
}

// Table hatne ke waqt checkpoint chal raha ho: uski file baad mein wapas na aa jaaye.
#[test]
fn a_checkpoint_in_flight_does_not_bring_back_a_dropped_index() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = items(&db);
    insert(&db, &s, 0..50);
    search(&db, &s, &far(0.0), 1);
    db.wait_ann_indexed();
    let weak = Arc::downgrade(&db);
    db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
        if at == "written" {
            let mut t = weak.upgrade().unwrap().begin();
            t.drop_table("items").unwrap();
            t.commit().unwrap();
        }
        Ok(())
    })));
    assert!(!db.checkpoint_ann(index_id(&s)).unwrap());
    assert!(!file(dir.path(), &s).exists());
}

// Snapshot install (restore) ke baad purane data ki file, chahe wo disk par bach gayi ho, use nahi hoti.
#[test]
fn restore_never_reuses_a_file_of_the_old_data() {
    let dir = tempfile::tempdir().unwrap();
    let (s, saved) = {
        let db = open(dir.path());
        let s = items(&db);
        insert(&db, &s, 0..100);
        checkpoint(&db, &s);
        let saved = std::fs::read(file(dir.path(), &s)).unwrap();
        // Doosra data, wahi index id: 0..100 ki jagah 500..600.
        let (entries, _) = {
            let src_dir = tempfile::tempdir().unwrap();
            let src = open(src_dir.path());
            let s2 = items(&src);
            assert_eq!(index_id(&s2), index_id(&s));
            insert(&src, &s2, 500..600);
            src.dump_data(b"none").unwrap()
        };
        db.restore_data(&entries, &[]).unwrap();
        assert!(!file(dir.path(), &s).exists());
        (s, saved)
    };
    // Crash restore ke commit aur file hatane ke beech.
    std::fs::write(file(dir.path(), &s), saved).unwrap();
    let db = open(dir.path());
    for i in [500, 550, 599] {
        assert_eq!(search(&db, &s, &vector(i), 1), vec![i as i64]);
    }
    assert_eq!(db.ann_len(index_id(&s)), Some(100));
    assert_eq!(db.ann_stats().rejected_files, 1);
    // Restore ke baad ka checkpoint kaam karta hai.
    checkpoint(&db, &s);
    drop(db);
    let db = open(dir.path());
    assert_eq!(search(&db, &s, &vector(550), 1), vec![550]);
    assert_eq!(db.ann_stats().loads, 1);
}

// Trim kabhi checkpoint se aage nahi jaata: graph khula ho ya (restart ke baad) abhi load hi na hua ho.
#[test]
fn trim_never_passes_the_last_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let (s, old) = {
        let db = open(dir.path());
        db.set_ann_trim_every(1);
        let s = items(&db);
        insert(&db, &s, 0..100);
        checkpoint(&db, &s);
        assert_eq!(log_entries(&db, &s), 0, "file mein aa chuka log gaya");
        for i in 0..5 {
            put(&db, &s, 1_000 + i, far(10.0 + i as f32));
            db.wait_ann_indexed();
        }
        assert_eq!(log_entries(&db, &s), 5, "file ke baad wala log bacha");
        (s.clone(), std::fs::read(file(dir.path(), &s)).unwrap())
    };
    {
        // Restart, aur search se pehle aur commits.
        let db = open(dir.path());
        db.set_ann_trim_every(1);
        put(&db, &s, 2_000, far(-10.0));
        db.wait_ann_indexed();
        assert_eq!(db.ann_len(index_id(&s)), None);
        assert_eq!(log_entries(&db, &s), 6);
        for i in 0..5 {
            assert_eq!(search(&db, &s, &far(10.0 + i as f32), 1), vec![1_000 + i]);
        }
        assert_eq!(search(&db, &s, &far(-10.0), 1), vec![2_000]);
        assert_eq!(db.ann_stats().loads, 1);
        checkpoint(&db, &s);
        assert_eq!(log_entries(&db, &s), 0);
    }
    // Purani file wapas aa gayi (jaise rename disk par pakka nahi hua tha): uska log ja chuka, to use mat maano.
    std::fs::write(file(dir.path(), &s), old).unwrap();
    let db = open(dir.path());
    assert_eq!(search(&db, &s, &far(12.0), 1), vec![1_002]);
    assert_eq!(db.ann_stats().rejected_files, 1);
    db.wait_ann_indexed();
    assert_eq!(db.ann_len(index_id(&s)), Some(106));
}

// 30% delete: safai background mein, search chalti rahe, memory kam, recall pehle se kam nahi.
#[test]
fn cleanup_after_deletes_frees_memory_and_keeps_recall() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = items(&db);
    insert(&db, &s, 0..3_000);
    search(&db, &s, &far(0.0), 1);
    db.wait_ann_indexed();
    let id = index_id(&s);
    delete(&db, &s, 0..300);
    db.wait_ann_indexed();
    assert!(!db.clean_ann(id).unwrap(), "10% par zaroorat nahi");
    db.pause_ann_indexer(true);
    delete(&db, &s, 300..900);
    let (before_recall, before_bytes) = (recall(&db, &s), db.ann_memory_bytes());
    assert_eq!(db.ann_stats().cleanups, 0);
    db.pause_ann_indexer(false);
    // Upkeep thread khud dekhta hai ki 20% paar ho gaya.
    let mut puts = 0;
    until("cleanup", || {
        // Safai ke dauran commits aur searches (thode hi: har update ek naya deleted node chhodta hai).
        if puts < 30 {
            put(&db, &s, 50_000, far(7.0));
            puts += 1;
        }
        assert_eq!(search(&db, &s, &far(7.0), 1), vec![50_000]);
        db.ann_stats().cleanups == 1
    });
    db.wait_ann_indexed();
    assert_eq!(db.ann_len(id), Some(2_101));
    let after = db.ann_memory_bytes();
    assert!(
        after * 10 < before_bytes * 8,
        "{after} bytes, pehle {before_bytes}"
    );
    assert!(recall(&db, &s) >= before_recall - 0.01);
    assert!(!search(&db, &s, &vector(450), 10).contains(&450));
    // Saaf graph ki file bhi chalti hai.
    checkpoint(&db, &s);
    let want = answers(&db, &s);
    drop(db);
    let db = open(dir.path());
    assert_eq!(answers(&db, &s), want);
    assert_eq!(db.ann_stats().loads, 1);
}

// Naya graph banne ke beech ke commits: purana graph unhe dikhata rahe, log trim na ho, aur swap ke baad kuch na chhoote.
#[test]
fn writes_during_a_cleanup_reach_the_new_graph() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = items(&db);
    db.set_ann_trim_every(1);
    insert(&db, &s, 0..1_100);
    search(&db, &s, &far(0.0), 1);
    db.pause_ann_indexer(true);
    delete(&db, &s, 0..400);
    let (weak, s2) = (Arc::downgrade(&db), s.clone());
    db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
        if at == "rebuilt" {
            let db = weak.upgrade().unwrap();
            put(&db, &s2, 5_000, far(5.0));
            db.wait_ann_indexed();
            delete(&db, &s2, [1_000]);
            db.wait_ann_indexed();
            assert_eq!(search(&db, &s2, &far(5.0), 1), vec![5_000]);
        }
        Ok(())
    })));
    db.pause_ann_indexer(false);
    until("cleanup", || db.ann_stats().cleanups == 1);
    db.wait_ann_indexed();
    assert_eq!(db.ann_len(index_id(&s)), Some(700));
    assert_eq!(search(&db, &s, &far(5.0), 1), vec![5_000]);
    assert!(!search(&db, &s, &vector(1_000), 5).contains(&1_000));
}

// Background: kuch badlavon ke baad file apne aap; aur waqt poora hone par kam badlavon par bhi.
#[test]
fn checkpoints_happen_in_the_background() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = items(&db);
    insert(&db, &s, 0..100);
    search(&db, &s, &far(0.0), 1);
    db.wait_ann_indexed();
    assert_eq!(db.ann_stats().checkpoints, 0);
    db.set_ann_checkpoint(50, Duration::from_secs(3_600));
    insert(&db, &s, 100..200);
    until("ginti wala checkpoint", || {
        file(dir.path(), &s).exists() && db.ann_stats().checkpoints > 0
    });
    let done = db.ann_stats().checkpoints;
    db.set_ann_checkpoint(usize::MAX, Duration::from_millis(1));
    put(&db, &s, 1_000, far(3.0));
    until("waqt wala checkpoint", || db.ann_stats().checkpoints > done);
}

// Search, insert, delete, checkpoint aur cleanup sab saath; phir restart ke baad data poora.
#[test]
fn searches_writes_checkpoints_and_cleanups_together() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = items(&db);
    db.set_ann_trim_every(16);
    insert(&db, &s, 0..1_200);
    search(&db, &s, &far(0.0), 1);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for w in 0..4u64 {
            let (db, s, done) = (&db, &s, &done);
            scope.spawn(move || {
                let mut n = w;
                while !done.load(Ordering::Relaxed) {
                    n += 7;
                    assert_eq!(search(db, s, &vector(n), 5).len(), 5);
                }
            });
        }
        let keeper = scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                db.clean_ann(index_id(&s)).unwrap();
                db.checkpoint_ann(index_id(&s)).unwrap();
            }
        });
        let writers: Vec<_> = (0..4i64)
            .map(|w| {
                let (db, s) = (&db, &s);
                scope.spawn(move || {
                    for i in 0..100 {
                        let id = 10_000 + w * 1_000 + i;
                        put(db, s, id, vector(id as u64));
                        assert_eq!(search(db, s, &vector(id as u64), 1), vec![id]);
                        // Har writer apne 200 purane rows bhi hatata hai (kul 800: cleanup zaroor chale).
                        delete(db, s, [w * 200 + i * 2, w * 200 + i * 2 + 1]);
                    }
                })
            })
            .collect();
        let ok = writers.into_iter().all(|w| w.join().is_ok());
        // Assert se pehle `done`: warna fail hone par baaki threads chalte reh jaate.
        let deadline = Instant::now() + Duration::from_secs(60);
        while ok && db.ann_stats().cleanups == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        done.store(true, Ordering::Relaxed);
        assert!(ok && db.ann_stats().cleanups > 0);
        keeper.join().unwrap();
    });
    let check = |db: &Arc<ModelDb>| {
        search(db, &s, &far(0.0), 1);
        db.wait_ann_indexed();
        assert_eq!(db.ann_len(index_id(&s)), Some(400 + 400));
        assert!(recall(db, &s) > 0.9);
        for id in [10_000, 11_050, 13_099] {
            assert_eq!(search(db, &s, &vector(id as u64), 1), vec![id]);
        }
    };
    check(&db);
    drop(db);
    let db = open(dir.path());
    check(&db);
    assert_eq!(
        (db.ann_stats().loads, db.ann_stats().rejected_files),
        (1, 0)
    );
}
