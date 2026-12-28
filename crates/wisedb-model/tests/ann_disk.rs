//! Day 65: DiskANN index database ke andar. Kasauti: usi snapshot ka brute force (`vector_search`).
//!
//! Beam poore data jitni ho to jawab bilkul barabar; chhoti beam par recall ooncha, distances asli, aur ginti poori.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wisedb_model::catalog::{decode_schema, encode_schema};
use wisedb_model::{
    CheckedOptions, ColType, ColumnDef, DataModel, Datum, Filter, HnswSettings, HybridOptions,
    HybridStrategy, IvfSettings, Metric, ModelDb, ModelError, ModelTxn, Quantization, TableSchema,
    VectorColDef, VectorHit,
};
use wisedb_storage::{MvccDb, StagedCheckpoint, WorkMem};
use wisedb_txn::TxnManager;

const DIM: usize = 8;
const EMB: usize = 2;
// Kisi bhi table se badi beam: brute force ke barabar jawab chahiye.
const ALL: usize = 1 << 20;

fn open(dir: &Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(3_600));
    db
}

fn disk() -> HnswSettings {
    HnswSettings {
        m: Some(16),
        disk_ann: true,
        ..HnswSettings::default()
    }
}

fn create(db: &Arc<ModelDb>, metric: Metric, settings: HnswSettings) -> TableSchema {
    let column = |name: &str, ty, nullable| ColumnDef {
        name: name.into(),
        ty,
        nullable,
    };
    let mut t = db.begin();
    t.create_table(TableSchema {
        durability: None,
        id: 0,
        name: "docs".into(),
        model: DataModel::Relational,
        columns: vec![
            column("id", ColType::Int, false),
            column("n", ColType::Int, false),
            column("emb", ColType::Vector { dim: DIM as u16 }, true),
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: EMB,
            dim: DIM as u16,
            metric,
            index_id: 0,
            hnsw: Some(settings),
        }],
        indexes: vec![],
        inverted: vec![],
        clustering_desc: vec![],
        conflict_mode: Default::default(),
        default_ttl_secs: None,
    })
    .unwrap();
    let s = t.create_index("docs", "by_n", "n").unwrap();
    t.commit().unwrap();
    s
}

// 40 guchhon mein bikhre vectors.
fn vector(seed: u64) -> Vec<f32> {
    let noise = |s: u64, d: usize| {
        let mut z = (s ^ (d as u64) << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / 16_777_216.0 - 0.5
    };
    (0..DIM)
        .map(|d| 4.0 * noise(7_000 + seed % 40, d) + noise(seed + 90_000, d))
        .collect()
}

fn far(x: f32) -> Vec<f32> {
    vec![x; DIM]
}

fn row(id: i64, v: Option<Vec<f32>>) -> Vec<Datum> {
    let v = v.map_or(Datum::Null, Datum::Vector);
    vec![Datum::Int(id), Datum::Int(id % 10), v]
}

fn put(db: &Arc<ModelDb>, s: &TableSchema, rows: impl IntoIterator<Item = (i64, Vec<f32>)>) {
    let mut t = db.begin();
    for (id, v) in rows {
        t.upsert_row(s, row(id, Some(v))).unwrap();
    }
    t.commit().unwrap();
}

fn insert(db: &Arc<ModelDb>, s: &TableSchema, ids: std::ops::Range<i64>) {
    put(db, s, ids.map(|i| (i, vector(i as u64))));
}

fn delete(t: &mut ModelTxn, s: &TableSchema, ids: impl IntoIterator<Item = i64>) {
    for i in ids {
        assert!(t.delete_row(s, &[Datum::Int(i)]).unwrap());
    }
}

type Hit = (i64, u32);

fn hits(hits: &[VectorHit]) -> Vec<Hit> {
    let id = |h: &VectorHit| match h.pk[0] {
        Datum::Int(i) => i,
        _ => unreachable!(),
    };
    hits.iter().map(|h| (id(h), h.distance.to_bits())).collect()
}

fn ann(t: &ModelTxn, s: &TableSchema, q: &[f32], k: usize, l: usize) -> Vec<Hit> {
    hits(&t.vector_search_ann(s, "emb", q, k, l).unwrap())
}

fn exact(t: &ModelTxn, s: &TableSchema, q: &[f32], k: usize) -> Vec<Hit> {
    hits(&t.vector_search(s, "emb", q, k).unwrap())
}

fn queries() -> impl Iterator<Item = Vec<f32>> {
    (0..12).map(|q| vector(1_000_000 + q))
}

// Poori beam = brute force; aam beam par ooncha recall, asli distances, poori ginti.
fn assert_good(t: &ModelTxn, s: &TableSchema, why: &str) {
    let mut found = 0;
    for q in queries() {
        let want = exact(t, s, &q, 10);
        assert_eq!(ann(t, s, &q, 10, ALL), want, "{why}");
        let got = ann(t, s, &q, 10, 100);
        assert_eq!(got.len(), 10, "{why}");
        let all = exact(t, s, &q, 100_000);
        assert!(got.iter().all(|h| all.contains(h)), "{why}");
        found += got.iter().filter(|h| want.contains(h)).count();
    }
    assert!(found >= 110, "{why}: 120 mein se {found}");
}

fn index_id(s: &TableSchema) -> u32 {
    s.vector_cols[0].index_id
}

fn checkpoint_file(dir: &Path, s: &TableSchema) -> PathBuf {
    dir.join("ann").join(format!("{}.hnsw", index_id(s)))
}

fn disk_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir.join("ann")) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries.map(|e| e.unwrap().path()).collect();
    out.retain(|p| p.extension().is_some_and(|e| e == "dann"));
    out
}

fn ready(db: &Arc<ModelDb>, s: &TableSchema) {
    ann(&db.begin(), s, &far(0.0), 1, 1);
    db.wait_ann_indexed();
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ok() {
        assert!(Instant::now() < deadline, "intezaar khatam: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// Update, delete, NULL, dohraye vectors, apni writes: disk par, RAM wale naye graph mein, aur delta mein pade hue bhi.
#[test]
fn every_state_answers_from_its_snapshot() {
    for metric in [Metric::L2, Metric::Cosine, Metric::Dot] {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        let s = create(&db, metric, disk());
        insert(&db, &s, 0..1_500);
        ready(&db, &s);
        let m = db.disk_ann_metrics(index_id(&s)).unwrap();
        assert_eq!((m.on_disk, m.fresh, m.dead), (1_500, 0, 0));
        assert_eq!(disk_files(dir.path()).len(), 1);
        assert_good(&db.begin(), &s, "build");
        let change = |t: &mut ModelTxn, from: i64| {
            for i in from..from + 60 {
                let r = match i % 4 {
                    0 => row(i, None),
                    1 => row(i, Some(vector(5))),
                    _ => row(i, Some(vector(i as u64 * 31))),
                };
                t.upsert_row(&s, r).unwrap();
            }
            delete(t, &s, from + 60..from + 90);
            t.upsert_row(&s, row(from, Some(vector(from as u64 + 3))))
                .unwrap();
        };
        for (paused, from) in [(false, 0), (true, 100), (true, 200)] {
            db.pause_ann_indexer(paused);
            let mut t = db.begin();
            change(&mut t, from);
            t.commit().unwrap();
            db.wait_ann_indexed();
            assert_eq!(db.ann_stats().delta > 0, paused);
            assert_good(&db.begin(), &s, &format!("{metric:?}, delta {paused}"));
        }
        let mut t = db.begin();
        change(&mut t, 300);
        change(&mut t, 150); // jo delta mein bhi hain
        assert_good(&t, &s, "apni writes");
        t.rollback();
        db.pause_ann_indexer(false);
        db.wait_ann_indexed();
        assert_good(&db.begin(), &s, "rollback ke baad");
        let m = db.disk_ann_metrics(index_id(&s)).unwrap();
        assert!(m.dead >= 270 && m.fresh >= 90, "{m:?}");
    }
}

// Purana transaction: uske baad rows badli, aur phir poori file hi nayi bani.
#[test]
fn an_old_transaction_sees_its_own_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, disk());
    insert(&db, &s, 0..1_200);
    ready(&db, &s);
    let old = db.begin();
    let want: Vec<_> = queries().map(|q| exact(&old, &s, &q, 10)).collect();
    // Query ke bilkul paas wali rows door chali gayi: purane snapshot ko wo wahin dikhein.
    put(&db, &s, (0..200).map(|i| (i, far(90.0))));
    let mut t = db.begin();
    delete(&mut t, &s, 200..400);
    t.commit().unwrap();
    insert(&db, &s, 5_000..5_100);
    db.wait_ann_indexed();
    let check = |why: &str| {
        for (q, want) in queries().zip(&want) {
            assert_eq!(&ann(&old, &s, &q, 10, ALL), want, "{why}");
        }
        assert_good(&old, &s, why);
        assert_good(&db.begin(), &s, why);
    };
    check("badlav ke baad");
    // 20% se zyada hate hue: safai yahan, ya upkeep thread pehle hi kar chuka (tab `false`).
    db.clean_ann(index_id(&s)).unwrap();
    check("nayi file ke baad");
    let m = db.disk_ann_metrics(index_id(&s)).unwrap();
    assert_eq!((m.on_disk, m.dead, m.fresh), (1_100, 0, 0));
}

#[test]
fn filtered_search_matches_brute_force() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, disk());
    insert(&db, &s, 0..1_500);
    ready(&db, &s);
    db.pause_ann_indexer(true);
    let mut t = db.begin();
    delete(&mut t, &s, 0..40);
    t.commit().unwrap();
    let mut t = db.begin();
    t.upsert_row(&s, row(2_003, Some(vector(3)))).unwrap();
    let run = |filter: &Filter, q: &[f32], ef| -> Vec<Hit> {
        let opts = HybridOptions {
            ef,
            strategy: HybridStrategy::FilteredAnn,
            prefilter_threshold: 0,
        };
        let r = t.hybrid_search(&s, "emb", q, 10, filter, &opts).unwrap();
        let id = |r: &[Datum]| match r[0] {
            Datum::Int(i) => i,
            _ => unreachable!(),
        };
        let hits = r.hits.iter();
        hits.map(|h| (id(&h.row), h.distance.to_bits())).collect()
    };
    let few_ids: Vec<i64> = (0..2_010).step_by(150).collect();
    let few = Filter::PkIn(few_ids.iter().map(|&i| vec![Datum::Int(i)]).collect());
    let three = Filter::IndexEq {
        index: "by_n".into(),
        value: Datum::Int(3),
    };
    let half = Filter::PkIn((0..1_500).step_by(2).map(|i| vec![Datum::Int(i)]).collect());
    for q in queries() {
        let all = exact(&t, &s, &q, 5_000);
        let want = |keep: &dyn Fn(i64) -> bool| -> Vec<Hit> {
            let kept = all.iter().filter(|h| keep(h.0));
            kept.take(10).copied().collect()
        };
        let wanted = want(&|i| i % 10 == 3);
        assert_eq!(run(&three, &q, ALL), wanted);
        assert_eq!(run(&three, &q, 1).len(), 10);
        assert_eq!(run(&few, &q, 1), want(&|i| few_ids.contains(&i)));
        let got = run(&half, &q, 100);
        let best = want(&|i| i % 2 == 0 && i < 1_500);
        assert!(got.iter().filter(|h| best.contains(h)).count() >= 8);
        // List banaye bina: jawab poora, ya saaf inkaar.
        for share in [0.1, 1.0] {
            let opts = CheckedOptions {
                ef: 20,
                share,
                partition: None,
            };
            let test = |r: &[Datum]| Ok::<_, ModelError>(r[1] == Datum::Int(3));
            let mut work = WorkMem::unlimited();
            let r = t.checked_search(&s, "emb", &q, 10, &opts, test, &mut work);
            if let Some(r) = r.unwrap() {
                assert_eq!(r.hits.len(), 10);
                assert!(r.hits.iter().all(|h| h.row[1] == Datum::Int(3)));
            }
        }
    }
}

// Expire ho chuki rows disk par rehti hain: unki wajah se jawab chhota na pade.
#[test]
fn expired_rows_do_not_shorten_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, disk());
    let unix = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let mut t = db.begin_at_time(unix);
    for i in 0..1_200 {
        let ttl = (i < 300).then_some(10_000);
        let v = far(i as f32 / 100.0);
        t.insert_row_with_ttl(&s, row(i, Some(v)), ttl).unwrap();
    }
    t.commit().unwrap();
    let now = db.begin_at_time(unix + 10);
    assert_eq!(ann(&now, &s, &far(0.0), 3, 20)[0].0, 0);
    let later = db.begin_at_time(unix + 20_000);
    let want = exact(&later, &s, &far(0.0), 5);
    for l in [1, 20, ALL] {
        assert_eq!(ann(&later, &s, &far(0.0), 5, l), want, "l {l}");
    }
}

#[test]
fn restart_loads_the_files_and_replays_later_writes() {
    let dir = tempfile::tempdir().unwrap();
    let answers = |db: &Arc<ModelDb>, s: &TableSchema| -> Vec<Vec<Hit>> {
        let t = db.begin();
        queries().map(|q| ann(&t, s, &q, 10, 30)).collect()
    };
    let (s, before, metrics) = {
        let db = open(dir.path());
        let s = create(&db, Metric::Cosine, disk());
        insert(&db, &s, 0..1_500);
        ready(&db, &s);
        let mut t = db.begin();
        delete(&mut t, &s, 0..50);
        t.commit().unwrap();
        insert(&db, &s, 1_500..1_600);
        put(&db, &s, [(1_550, vector(9))]); // naye graph mein bhi ek tombstone
        db.wait_ann_indexed();
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        let metrics = db.disk_ann_metrics(index_id(&s)).unwrap();
        assert_eq!(
            (metrics.on_disk, metrics.dead, metrics.fresh),
            (1_500, 50, 101)
        );
        (s.clone(), answers(&db, &s), metrics)
    };
    let raw = std::fs::read(checkpoint_file(dir.path(), &s)).unwrap();
    assert_eq!(raw[8], 5, "format version");
    let db = open(dir.path());
    assert_eq!(answers(&db, &s), before);
    let st = db.ann_stats();
    assert_eq!((st.loads, st.rejected_files), (1, 0));
    assert_eq!(db.disk_ann_metrics(index_id(&s)).unwrap(), metrics);
    // Checkpoint ke baad ke badlav log se.
    insert(&db, &s, 3_000..3_200);
    put(&db, &s, [(100, far(50.0))]);
    let mut t = db.begin();
    delete(&mut t, &s, [200, 1_510]);
    t.commit().unwrap();
    drop(db);
    let db = open(dir.path());
    assert_good(&db.begin(), &s, "restart");
    db.wait_ann_indexed();
    assert_eq!(db.ann_stats().loads, 1);
    assert_eq!(db.ann_len(index_id(&s)), Some(1_550 + 200 - 2));
    assert_good(&db.begin(), &s, "log lagne ke baad");
}

// Naye vectors bahut ho jaayein to merge; purani file agle checkpoint tak rehti hai, phir hatti hai. Table hate to sab.
#[test]
fn a_merge_moves_new_rows_to_disk_and_old_files_go_away() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, disk());
    let id = index_id(&s);
    ready(&db, &s); // khaali table par index
    insert(&db, &s, 0..300);
    db.wait_ann_indexed();
    assert!(!db.checkpoint_ann(id).is_err());
    assert!(
        disk_files(dir.path()).is_empty(),
        "itna chhota index RAM mein hi"
    );
    assert_good(&db.begin(), &s, "RAM mein hi");
    insert(&db, &s, 300..2_100);
    db.wait_ann_indexed();
    until("pehla merge", || {
        db.clean_ann(id).unwrap();
        db.disk_ann_metrics(id).unwrap().on_disk > 0
    });
    assert_eq!(db.disk_ann_metrics(id).unwrap().fresh, 0);
    assert!(db.checkpoint_ann(id).unwrap());
    let first = disk_files(dir.path());
    assert_eq!(first.len(), 1);
    insert(&db, &s, 2_100..4_200);
    db.wait_ann_indexed();
    until("dusra merge", || {
        db.clean_ann(id).unwrap();
        db.disk_ann_metrics(id).unwrap().on_disk == 4_200
    });
    assert!(db.ann_stats().retrains >= 2);
    assert_eq!(
        disk_files(dir.path()).len(),
        2,
        "crash ho to purani hi kaam aayegi"
    );
    assert!(db.checkpoint_ann(id).unwrap());
    let second = disk_files(dir.path());
    assert!(second.len() == 1 && second != first);
    assert_good(&db.begin(), &s, "merge");
    let mut t = db.begin();
    t.drop_table("docs").unwrap();
    t.commit().unwrap();
    assert!(disk_files(dir.path()).is_empty());
}

// Merge ke baad checkpoint se pehle band / crash: purani checkpoint + uski file + log. Bekaar files khulte waqt saaf.
#[test]
fn closing_before_a_checkpoint_keeps_the_old_file_usable() {
    let dir = tempfile::tempdir().unwrap();
    let (s, saved) = {
        let db = open(dir.path());
        let s = create(&db, Metric::L2, disk());
        insert(&db, &s, 0..1_500);
        ready(&db, &s);
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        let saved = disk_files(dir.path());
        let mut t = db.begin();
        delete(&mut t, &s, 0..400);
        t.commit().unwrap();
        db.wait_ann_indexed();
        until("nayi file", || {
            db.clean_ann(index_id(&s)).unwrap();
            db.disk_ann_metrics(index_id(&s)).unwrap().on_disk == 1_100
        });
        (s, saved)
    };
    assert_eq!(
        disk_files(dir.path()),
        saved,
        "nayi file ka zikr kahin nahi tha"
    );
    // Crash mein drop nahi chalta: bekaar file padi rehti.
    let stray = dir
        .path()
        .join("ann")
        .join(format!("{}.1.dann", index_id(&s)));
    std::fs::write(&stray, b"adhoora").unwrap();
    let db = open(dir.path());
    assert!(!stray.exists());
    assert_good(&db.begin(), &s, "restart");
    assert_eq!(db.ann_stats().loads, 1);
    db.wait_ann_indexed();
    assert_eq!(db.ann_len(index_id(&s)), Some(1_100));
}

// Checkpoint ke beech crash: purani file + poora log.
#[test]
fn a_crash_during_a_checkpoint_loses_nothing() {
    for step in ["graph", "written"] {
        let dir = tempfile::tempdir().unwrap();
        let s = {
            let db = open(dir.path());
            db.set_ann_trim_every(1);
            let s = create(&db, Metric::L2, disk());
            insert(&db, &s, 0..1_100);
            ready(&db, &s);
            assert!(db.checkpoint_ann(index_id(&s)).unwrap());
            put(&db, &s, [(5_000, far(9.0))]);
            db.wait_ann_indexed();
            db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
                if at == step {
                    Err(std::io::Error::other("crash"))
                } else {
                    Ok(())
                }
            })));
            db.checkpoint_ann(index_id(&s)).unwrap_err();
            put(&db, &s, [(5_001, far(-9.0))]);
            db.wait_ann_indexed();
            s
        };
        let db = open(dir.path());
        assert_good(&db.begin(), &s, step);
        db.wait_ann_indexed();
        assert_eq!(db.ann_stats().loads, 1, "{step}");
        assert_eq!(db.ann_len(index_id(&s)), Some(1_102));
    }
}

// Band database ki files kharab / gayab: storage se dobara build, jawab sahi. Chalte database ke neeche node block kharab:
// jawab phir bhi sahi, aur file dobara banti hai.
#[test]
fn damaged_files_never_give_wrong_answers() {
    let dir = tempfile::tempdir().unwrap();
    let s = {
        let db = open(dir.path());
        let s = create(&db, Metric::L2, disk());
        insert(&db, &s, 0..1_100);
        ready(&db, &s);
        put(&db, &s, [(7_000, far(3.0))]);
        db.wait_ann_indexed();
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        s
    };
    let small = checkpoint_file(dir.path(), &s);
    let big = disk_files(dir.path()).remove(0);
    let (small_ok, big_ok) = (std::fs::read(&small).unwrap(), std::fs::read(&big).unwrap());
    // `small`, `big` ke ye bytes; `None` = file gayab. Lautata hai (loads, rejected).
    let run = |a: Option<&[u8]>, b: Option<&[u8]>, why: &str| {
        for f in disk_files(dir.path()) {
            std::fs::remove_file(f).unwrap();
        }
        for (path, bytes) in [(&small, a), (&big, b)] {
            let _ = std::fs::remove_file(path);
            if let Some(bytes) = bytes {
                std::fs::write(path, bytes).unwrap();
            }
        }
        let db = open(dir.path());
        assert_good(&db.begin(), &s, why);
        let st = db.ann_stats();
        (st.loads, st.rejected_files)
    };
    let flip = |bytes: &[u8], at: usize| {
        let mut b = bytes.to_vec();
        b[at] ^= 0x20;
        b
    };
    for at in (0..small_ok.len()).step_by(small_ok.len() / 12) {
        let got = run(
            Some(&flip(&small_ok, at)),
            Some(&big_ok),
            &format!("byte {at}"),
        );
        assert_eq!(got, (0, 1), "byte {at}");
    }
    let header = run(Some(&small_ok), Some(&flip(&big_ok, 40)), "disk header");
    let codes = run(
        Some(&small_ok),
        Some(&flip(&big_ok, big_ok.len() - 9)),
        "codes",
    );
    let cut = run(
        Some(&small_ok),
        Some(&big_ok[..big_ok.len() / 2]),
        "kati hui",
    );
    let gone = run(Some(&small_ok), None, "gayab");
    assert_eq!([header, codes, cut, gone], [(0, 1); 4]);
    // Ek node block kharab. Garam nodes khulte waqt padhe jaate hain; block unme ho to load hi rad, warna search pakdegi.
    let blocks = (big_ok.len() - 4096) / 4096 - 5;
    for b in [0, blocks / 2, blocks - 1] {
        let bad = flip(&big_ok, 4096 * (b + 1) + 10);
        run(Some(&small_ok), Some(&bad), &format!("block {b}"));
    }
    // Sab node blocks kharab ho chuke, par database chal raha hai: pehli search pakadti hai, upkeep nayi file banata hai.
    run(Some(&small_ok), Some(&big_ok), "theek");
    for (path, bytes) in [(&small, &small_ok), (&big, &big_ok)] {
        std::fs::write(path, bytes).unwrap();
    }
    let db = open(dir.path());
    ready(&db, &s);
    assert_eq!(db.ann_stats().loads, 1);
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::fs::OpenOptions::new().write(true).open(&big).unwrap();
        f.seek(SeekFrom::Start(4096)).unwrap();
        f.write_all(&vec![0x55; big_ok.len() - 4096]).unwrap();
    }
    assert_good(&db.begin(), &s, "chalte hue kharab");
    until("file dobara", || {
        db.clean_ann(index_id(&s)).unwrap();
        db.ann_stats().retrains >= 1
    });
    assert!(!db.disk_ann_metrics(index_id(&s)).unwrap().needs_merge);
    assert_good(&db.begin(), &s, "nayi file");
}

// Merge ke dauran likhna aur padhna chalta rahe: har jawab apne snapshot ka, aur baad mein kuch gayab nahi.
#[test]
fn searches_and_writes_during_a_merge_stay_correct() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, disk());
    insert(&db, &s, 0..1_500);
    ready(&db, &s);
    let (weak, schema) = (Arc::downgrade(&db), s.clone());
    // Nayi file ban chuki, swap baaki: theek yahan ke badlav bhi pahunche.
    db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
        if at == "rebuilt" {
            let db = weak.upgrade().unwrap();
            put(&db, &schema, (0..40).map(|i| (i, vector(i as u64 + 777))));
            insert(&db, &schema, 9_000..9_040);
            let mut t = db.begin();
            delete(&mut t, &schema, 40..80);
            t.commit().unwrap();
        }
        Ok(())
    })));
    // 20% se zyada hate: wahi "naya banao, barabari karo, badlo" raasta jo `fresh` bharne par chalta hai, bas sasta.
    let mut t = db.begin();
    delete(&mut t, &s, 80..480);
    t.commit().unwrap();
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let (stop, searched) = (AtomicBool::new(false), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        let _stop = Stop(&stop);
        for r in 0..3u64 {
            let (db, s, stop, searched) = (&db, &s, &stop, &searched);
            scope.spawn(move || {
                let _stop = Stop(stop);
                let mut n = r;
                while !stop.load(Ordering::Relaxed) {
                    let (t, q) = (db.begin(), vector(3_000_000 + n));
                    let got = ann(&t, s, &q, 10, 60);
                    let all = exact(&t, s, &q, 100_000);
                    assert_eq!(got.len(), 10);
                    assert!(got.iter().all(|h| all.contains(h)));
                    n += 3;
                    searched.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        let (db, s, stop) = (&db, &s, &stop);
        scope.spawn(move || {
            let mut i = 20_000;
            // Seema: debug build mein likhne wala indexer se tez ho to barabari kabhi na aaye.
            while i < 21_000 && !stop.load(Ordering::Relaxed) {
                insert(db, s, i..i + 5);
                i += 5;
            }
        });
        until("merge", || {
            db.clean_ann(index_id(s)).unwrap();
            db.ann_stats().cleanups >= 1
        });
        let seen = searched.load(Ordering::Relaxed);
        until("swap ke baad ki search", || {
            searched.load(Ordering::Relaxed) > seen + 5
        });
    });
    db.wait_ann_indexed();
    assert_good(&db.begin(), &s, "merge ke baad");
    let rows = db.begin().count_rows(&s).unwrap();
    assert_eq!(db.ann_len(index_id(&s)), Some(rows));
}

// Bemel settings saaf mana; schema ka naya version, aur purane version wale schema padhe jaate hain.
#[test]
fn settings_are_checked_and_the_schema_version_is_new() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, disk());
    let bytes = encode_schema(&s).unwrap();
    assert_eq!(bytes[0], 8);
    assert_eq!(decode_schema(&bytes.into()).unwrap(), s);
    // Day 64 ka schema: `disk_ann` field hai hi nahi, aur bytes ab bhi wahi.
    let mut old = s.clone();
    old.vector_cols[0].hnsw = Some(HnswSettings {
        ivf: Some(IvfSettings::default()),
        ..HnswSettings::default()
    });
    let bytes = encode_schema(&old).unwrap();
    assert_eq!(bytes[0], 7);
    assert!(!String::from_utf8_lossy(&bytes).contains("disk_ann"));
    assert_eq!(decode_schema(&bytes.into()).unwrap(), old);
    for bad in [
        HnswSettings {
            m: Some(1),
            ..disk()
        },
        HnswSettings {
            m: Some(513),
            ..disk()
        },
        HnswSettings {
            ef: Some(0),
            ..disk()
        },
        HnswSettings {
            recall: Some(90),
            ..disk()
        },
        HnswSettings {
            quantization: Quantization::Sq8,
            ..disk()
        },
        HnswSettings {
            partition: Some(1),
            ..disk()
        },
        HnswSettings {
            ivf: Some(IvfSettings::default()),
            ..disk()
        },
    ] {
        let mut t = db.begin();
        let e = t.enable_ann("docs", "emb", bad).unwrap_err();
        assert!(matches!(e, ModelError::InvalidSchema(_)), "{bad:?}: {e}");
    }
    // Kism badalna: HNSW -> disk -> HNSW, purani files saath jaati hain.
    insert(&db, &s, 0..1_100);
    ready(&db, &s);
    assert!(db.checkpoint_ann(index_id(&s)).unwrap());
    assert_eq!(disk_files(dir.path()).len(), 1);
    let mut t = db.begin();
    let s = t
        .enable_ann("docs", "emb", HnswSettings::default())
        .unwrap();
    t.commit().unwrap();
    assert!(disk_files(dir.path()).is_empty());
    ready(&db, &s);
    assert!(db.disk_ann_metrics(index_id(&s)).is_none());
}

// Raft snapshot (Day 68) sirf `.hnsw` files le jaata hai, `.dann` nahi: receiver ko index vectors se dobara banana hai, aur
// uske purane data ka index kabhi nahi dikhna chahiye.
#[test]
fn an_installed_checkpoint_rebuilds_the_disk_index() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (open(&tmp.path().join("a")), open(&tmp.path().join("b")));
    let s = create(&a, Metric::L2, disk());
    insert(&a, &s, 0..1_500);
    ready(&a, &s);
    // Receiver: wahi table aur index id, par doosra data.
    let old = create(&b, Metric::L2, disk());
    put(&b, &old, (5_000..6_800).map(|i| (i, vector(i as u64))));
    ready(&b, &old);

    let work = tmp.path().join("work");
    let ann_dir = work.join("ann");
    let cut = a.begin_checkpoint(&ann_dir).unwrap();
    cut.write_to(&work.join("db")).unwrap();
    let staged = StagedCheckpoint::open(&work.join("db")).unwrap();
    let prepared = b.prepare_checkpoint(staged).unwrap();
    b.install_checkpoint(prepared, &ann_dir).unwrap();

    ready(&b, &s);
    assert_good(&b.begin(), &s, "snapshot ke baad");
    let m = b.disk_ann_metrics(index_id(&s)).unwrap();
    assert_eq!((m.on_disk, m.fresh, m.dead), (1_500, 0, 0));
}
