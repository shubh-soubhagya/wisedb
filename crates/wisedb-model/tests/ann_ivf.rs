//! Day 64: IVF index database ke andar. Kasauti: usi snapshot ka brute force (`vector_search`), `nprobe` = saari lists par
//! bilkul barabar.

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
use wisedb_storage::{MvccDb, WorkMem};
use wisedb_txn::TxnManager;

const DIM: usize = 8;
const EMB: usize = 2;
// Kisi bhi index ki lists se zyada: brute force ke barabar jawab chahiye.
const ALL: usize = 1 << 20;

fn open(dir: &Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(3_600));
    db
}

fn ivf(nlist: usize) -> HnswSettings {
    HnswSettings {
        ivf: Some(IvfSettings {
            nlist: Some(nlist),
            nprobe: None,
        }),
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

fn ann(t: &ModelTxn, s: &TableSchema, q: &[f32], k: usize, nprobe: usize) -> Vec<Hit> {
    hits(&t.vector_search_ann(s, "emb", q, k, nprobe).unwrap())
}

fn exact(t: &ModelTxn, s: &TableSchema, q: &[f32], k: usize) -> Vec<Hit> {
    hits(&t.vector_search(s, "emb", q, k).unwrap())
}

fn queries() -> impl Iterator<Item = Vec<f32>> {
    // Aam, aur data se bahut badi / chhoti lambai wali.
    let scaled = |q: u64, by: f32| vector(1_000_000 + q).iter().map(|x| x * by).collect();
    (0..12).map(move |q| scaled(q, [1.0, 1.0, 1e4, 1e-4][q as usize % 4]))
}

fn assert_exact(t: &ModelTxn, s: &TableSchema, why: &str) {
    for q in queries() {
        assert_eq!(ann(t, s, &q, 10, ALL), exact(t, s, &q, 10), "{why}");
        // Kam lists par jawab chhoot sakta hai, par ginti aur distances sahi.
        let few = ann(t, s, &q, 10, 2);
        assert_eq!(few.len(), 10, "{why}");
        let all = exact(t, s, &q, 100_000);
        assert!(few.iter().all(|h| all.contains(h)), "{why}");
    }
}

fn index_id(s: &TableSchema) -> u32 {
    s.vector_cols[0].index_id
}

fn file(dir: &Path, s: &TableSchema) -> PathBuf {
    dir.join("ann").join(format!("{}.hnsw", index_id(s)))
}

fn ready(db: &Arc<ModelDb>, s: &TableSchema) {
    ann(&db.begin(), s, &far(0.0), 1, 1);
    db.wait_ann_indexed();
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < deadline, "intezaar khatam: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// Update, delete, NULL, dohraye vectors, apni uncommitted writes: index mein lage hue bhi, aur delta mein pade hue bhi.
#[test]
fn every_state_matches_brute_force() {
    for metric in [Metric::L2, Metric::Cosine, Metric::Dot] {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        let s = create(&db, metric, ivf(20));
        insert(&db, &s, 0..900);
        ready(&db, &s);
        assert_eq!(db.ivf_metrics(index_id(&s)).unwrap().nlist, 20);
        assert_exact(&db.begin(), &s, "build");
        let change = |t: &mut ModelTxn, from: i64| {
            for i in from..from + 60 {
                let r = match i % 4 {
                    0 => row(i, None),
                    1 => row(i, Some(vector(5))), // sab ek jaise
                    _ => row(i, Some(vector(i as u64 * 31))), // kahin aur chale gaye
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
            assert_exact(&db.begin(), &s, &format!("{metric:?}, delta {paused}"));
        }
        let mut t = db.begin();
        change(&mut t, 300);
        change(&mut t, 150); // jo delta mein bhi hain
        assert_exact(&t, &s, "apni writes");
        t.rollback();
        db.pause_ann_indexer(false);
        assert_exact(&db.begin(), &s, "rollback ke baad");
    }
}

// Query ke bilkul paas ki rows door chali gayi, par index mein (indexer ruka hai) abhi bhi purani jagah: `k` ki jagah wo
// na khaayein, warna unke theek baad wali rows chhoot jaatin.
#[test]
fn rows_that_moved_away_do_not_use_up_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, ivf(4));
    let line = |i: i64| far(i as f32 / 100.0);
    put(&db, &s, (0..400).map(|i| (i, line(i))));
    ready(&db, &s);
    db.pause_ann_indexer(true);
    put(&db, &s, (0..50).map(|i| (i, far(500.0 + i as f32))));
    let t = db.begin();
    let ids = |h: Vec<Hit>| h.into_iter().map(|h| h.0).collect::<Vec<_>>();
    assert_eq!(ids(ann(&t, &s, &far(0.0), 5, ALL)), [50, 51, 52, 53, 54]);
    // Ek hi list dekhne par bhi: 50.. wahi paas wali list mein hain.
    assert_eq!(ids(ann(&t, &s, &far(0.0), 5, 1)), [50, 51, 52, 53, 54]);
}

// Purana transaction: uske baad rows index mein badli / hati / judi. Thode badlav, itne ki yaad na rahein, aur poora naya
// index: teeno mein purana snapshot hi dikhe.
#[test]
fn an_old_transaction_sees_its_own_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, ivf(16));
    insert(&db, &s, 0..1_200);
    ready(&db, &s);
    let old = db.begin();
    let want: Vec<_> = queries().map(|q| exact(&old, &s, &q, 10)).collect();
    let check = |why: &str| {
        for (q, want) in queries().zip(&want) {
            assert_eq!(&ann(&old, &s, &q, 10, ALL), want, "{why}");
        }
        assert_exact(&old, &s, why);
        assert_exact(&db.begin(), &s, why);
    };
    put(&db, &s, (0..200).map(|i| (i, far(90.0))));
    let mut t = db.begin();
    delete(&mut t, &s, 200..400);
    t.commit().unwrap();
    insert(&db, &s, 5_000..5_100);
    db.wait_ann_indexed();
    check("thode badlav");
    for round in 0..10 {
        insert(&db, &s, 6_000 + round * 500..6_500 + round * 500);
    }
    db.wait_ann_indexed();
    check("bahut badlav");
    until("retrain", || {
        db.clean_ann(index_id(&s)).unwrap();
        !db.ivf_metrics(index_id(&s)).unwrap().needs_retrain
    });
    assert!(db.ann_stats().retrains >= 1);
    check("naya index");
}

// Filter ke saath: har raasta brute force ke barabar, chhota `nprobe` ho to bhi poore `k` (matching rows hon to).
#[test]
fn filtered_search_matches_brute_force() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, ivf(24));
    insert(&db, &s, 0..1_000);
    ready(&db, &s);
    db.pause_ann_indexer(true);
    let mut t = db.begin();
    delete(&mut t, &s, 0..40);
    t.commit().unwrap();
    put(&db, &s, (100..160).map(|i| (i, vector(i as u64 * 17))));
    let mut t = db.begin();
    t.upsert_row(&s, row(2_003, Some(vector(3)))).unwrap();
    let run = |filter: &Filter, q: &[f32], ef, strategy| -> Vec<Hit> {
        let opts = HybridOptions {
            ef,
            strategy,
            prefilter_threshold: 0,
        };
        let r = t.hybrid_search(&s, "emb", q, 10, filter, &opts).unwrap();
        assert_ne!(r.strategy, HybridStrategy::Auto);
        let id = |r: &[Datum]| match r[0] {
            Datum::Int(i) => i,
            _ => unreachable!(),
        };
        r.hits
            .iter()
            .map(|h| (id(&h.row), h.distance.to_bits()))
            .collect()
    };
    let few: Vec<Vec<Datum>> = (0..2_010)
        .step_by(150)
        .map(|i| vec![Datum::Int(i)])
        .collect();
    let few_ids: Vec<i64> = (0..2_010).step_by(150).collect();
    for q in queries() {
        let all = exact(&t, &s, &q, 5_000);
        let want = |keep: &dyn Fn(i64) -> bool| -> Vec<Hit> {
            let kept = all.iter().filter(|h| keep(h.0));
            kept.take(10).copied().collect()
        };
        let three = Filter::IndexEq {
            index: "by_n".into(),
            value: Datum::Int(3),
        };
        for strategy in [
            HybridStrategy::Auto,
            HybridStrategy::PreFilter,
            HybridStrategy::FilteredAnn,
            HybridStrategy::Acorn,
        ] {
            assert_eq!(run(&three, &q, ALL, strategy), want(&|i| i % 10 == 3));
            let list = Filter::PkIn(few.clone());
            let wanted = want(&|i| few_ids.contains(&i));
            assert_eq!(run(&list, &q, ALL, strategy), wanted);
            // Matching rows 10 se kam: chhota `nprobe` ho to bhi sab milni chahiye.
            assert_eq!(run(&list, &q, 1, strategy).len(), wanted.len());
            assert_eq!(run(&three, &q, 1, strategy).len(), 10);
        }
        // List banaye bina.
        let checked = |ef, share| {
            let opts = CheckedOptions {
                ef,
                share,
                partition: None,
            };
            let test = |r: &[Datum]| Ok::<_, ModelError>(r[1] == Datum::Int(3));
            t.checked_search(&s, "emb", &q, 10, &opts, test, &mut WorkMem::unlimited())
                .unwrap()
        };
        let got = checked(ALL, 0.01).expect("saari lists").hits;
        let got: Vec<u32> = got.iter().map(|h| h.distance.to_bits()).collect();
        let wanted = want(&|i| i % 10 == 3);
        assert_eq!(got, wanted.iter().map(|h| h.1).collect::<Vec<_>>());
        // Andaaza galat (lagbhag koi nahi chhantega): jawab poora, ya saaf inkaar.
        if let Some(r) = checked(1, 1.0) {
            assert_eq!(r.hits.len(), 10);
        }
        let opts = CheckedOptions {
            ef: ALL,
            share: 0.1,
            partition: Some(Datum::Int(3)),
        };
        let any = |_: &[Datum]| Ok::<_, ModelError>(true);
        let mut work = WorkMem::unlimited();
        assert!(t
            .checked_search(&s, "emb", &q, 10, &opts, any, &mut work)
            .unwrap()
            .is_none());
    }
}

// Expire ho chuki rows index mein rehti hain: unki wajah se jawab chhota na pade.
#[test]
fn expired_rows_do_not_shorten_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, ivf(10));
    let line = |i: i64| far(i as f32 / 100.0);
    let unix = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let mut t = db.begin_at_time(unix);
    for i in 0..300 {
        let ttl = (i < 100).then_some(10_000);
        t.insert_row_with_ttl(&s, row(i, Some(line(i))), ttl)
            .unwrap();
    }
    t.commit().unwrap();
    let now = db.begin_at_time(unix + 10);
    assert_eq!(ann(&now, &s, &far(0.0), 3, 1)[0].0, 0);
    let later = db.begin_at_time(unix + 20_000);
    for nprobe in [1, ALL] {
        let got = ann(&later, &s, &far(0.0), 5, nprobe);
        assert_eq!(got.len(), 5);
    }
    assert_eq!(
        ann(&later, &s, &far(0.0), 5, ALL),
        exact(&later, &s, &far(0.0), 5)
    );
}

#[test]
fn restart_loads_the_lists_and_replays_later_writes() {
    for metric in [Metric::L2, Metric::Cosine, Metric::Dot] {
        let dir = tempfile::tempdir().unwrap();
        let settings = HnswSettings {
            recall: Some(90),
            ..ivf(30)
        };
        let answers = |db: &Arc<ModelDb>, s: &TableSchema| -> Vec<Vec<Hit>> {
            let t = db.begin();
            queries().map(|q| ann(&t, s, &q, 10, 3)).collect()
        };
        let (s, before, tuned, metrics) = {
            let db = open(dir.path());
            let s = create(&db, metric, settings);
            insert(&db, &s, 0..1_500);
            ready(&db, &s);
            let mut t = db.begin();
            delete(&mut t, &s, 0..50);
            t.commit().unwrap();
            insert(&db, &s, 1_500..1_600);
            db.wait_ann_indexed();
            assert!(db.checkpoint_ann(index_id(&s)).unwrap());
            let tuned = db.begin().tuned_ef(&s, "emb", 10).unwrap();
            assert!(tuned.is_some());
            let metrics = db.ivf_metrics(index_id(&s)).unwrap();
            assert_eq!((metrics.vectors, metrics.dead), (1_550, 50));
            (s.clone(), answers(&db, &s), tuned, metrics)
        };
        let raw = std::fs::read(file(dir.path(), &s)).unwrap();
        assert_eq!(raw[8], 4, "format version");
        let db = open(dir.path());
        assert_eq!(answers(&db, &s), before, "lists bilkul wahi");
        assert_eq!(
            (db.ann_stats().loads, db.ann_stats().rejected_files),
            (1, 0)
        );
        assert_eq!(db.ivf_metrics(index_id(&s)).unwrap(), metrics);
        assert_eq!(db.begin().tuned_ef(&s, "emb", 10).unwrap(), tuned);
        // Checkpoint ke baad ke badlav log se.
        insert(&db, &s, 3_000..3_200);
        put(&db, &s, [(100, far(50.0))]);
        let mut t = db.begin();
        delete(&mut t, &s, [200]);
        t.commit().unwrap();
        drop(db);
        let db = open(dir.path());
        assert_exact(&db.begin(), &s, "restart");
        db.wait_ann_indexed();
        assert_eq!(db.ann_stats().loads, 1);
        assert_eq!(db.ann_len(index_id(&s)), Some(1_550 + 200 - 1));
        assert_exact(&db.begin(), &s, "log lagne ke baad");
    }
}

// Checkpoint ke beech crash: purani file + poora log.
#[test]
fn a_crash_during_a_checkpoint_loses_nothing() {
    for step in ["graph", "written"] {
        let dir = tempfile::tempdir().unwrap();
        let s = {
            let db = open(dir.path());
            db.set_ann_trim_every(1);
            let s = create(&db, Metric::L2, ivf(8));
            insert(&db, &s, 0..300);
            ready(&db, &s);
            assert!(db.checkpoint_ann(index_id(&s)).unwrap());
            put(&db, &s, [(1_000, far(9.0))]);
            db.wait_ann_indexed();
            db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
                if at == step {
                    Err(std::io::Error::other("crash"))
                } else {
                    Ok(())
                }
            })));
            db.checkpoint_ann(index_id(&s)).unwrap_err();
            put(&db, &s, [(1_001, far(-9.0))]);
            db.wait_ann_indexed();
            s
        };
        let db = open(dir.path());
        assert_exact(&db.begin(), &s, step);
        db.wait_ann_indexed();
        assert_eq!(db.ann_stats().loads, 1, "{step}");
        assert_eq!(db.ann_len(index_id(&s)), Some(302));
    }
}

// Checkpoint ke vectors likhte waqt lists badhti rahein: file phir bhi apne ts ki poori tasveer hai.
#[test]
fn a_checkpoint_is_consistent_while_rows_keep_coming() {
    let dir = tempfile::tempdir().unwrap();
    let s = {
        let db = open(dir.path());
        let s = create(&db, Metric::Cosine, ivf(8));
        insert(&db, &s, 0..600);
        ready(&db, &s);
        let (weak, schema) = (Arc::downgrade(&db), s.clone());
        db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
            if at == "graph" {
                let db = weak.upgrade().unwrap();
                insert(&db, &schema, 600..900);
                let mut t = db.begin();
                delete(&mut t, &schema, 0..30);
                t.commit().unwrap();
                db.wait_ann_indexed();
            }
            Ok(())
        })));
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        s
    };
    let db = open(dir.path());
    assert_exact(&db.begin(), &s, "restart");
    db.wait_ann_indexed();
    assert_eq!(db.ann_stats().loads, 1);
    assert_eq!(db.ann_len(index_id(&s)), Some(870));
}

// Kharab, kati, doosre version, doosri `nlist`, ya HNSW ki file: storage se dobara build, jawab sahi. HNSW ki apni file ka
// format (version 1) IVF aane se nahi badla.
#[test]
fn unusable_files_fall_back_to_a_full_build() {
    let dir = tempfile::tempdir().unwrap();
    let saved = |settings: HnswSettings| {
        let db = open(dir.path());
        let mut t = db.begin();
        let s = match t.get_table("docs").unwrap() {
            Some(_) => {
                let s = t.enable_ann("docs", "emb", settings).unwrap();
                t.commit().unwrap();
                s
            }
            None => {
                t.rollback();
                let s = create(&db, Metric::L2, settings);
                insert(&db, &s, 0..200);
                s
            }
        };
        ready(&db, &s);
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        (std::fs::read(file(dir.path(), &s)).unwrap(), s)
    };
    let (graph, hnsw) = saved(HnswSettings::default());
    assert_eq!(graph[8], 1);
    let (other, _) = saved(ivf(9));
    let (good, s) = saved(ivf(8));
    let check = |s: &TableSchema, bytes: &[u8], why: &str| {
        std::fs::write(file(dir.path(), s), bytes).unwrap();
        let db = open(dir.path());
        let q = vector(77);
        assert_eq!(
            ann(&db.begin(), s, &q, 5, ALL),
            exact(&db.begin(), s, &q, 5),
            "{why}"
        );
        let st = db.ann_stats();
        assert_eq!((st.loads, st.rejected_files), (0, 1), "{why}");
    };
    for at in (0..good.len()).step_by(good.len() / 40) {
        let mut b = good.clone();
        b[at] ^= 0x10;
        check(&s, &b, &format!("byte {at}"));
    }
    for version in [1, 2, 3, 5, 6] {
        let mut b = good.clone();
        b[8] = version;
        check(&s, &b, &format!("version {version}"));
    }
    for len in [0, 60, good.len() / 2, good.len() - 1] {
        check(&s, &good[..len], &format!("{len} bytes"));
    }
    check(&s, &other, "doosri nlist");
    check(&s, &graph, "HNSW ki file");
    let (_, back) = saved(HnswSettings::default());
    assert_eq!(back, hnsw);
    check(&back, &good, "HNSW index ke liye IVF ki file");
}

// Retrain ke dauran likhna aur padhna chalta rahe: har jawab apne snapshot ka brute force, aur baad mein kuch gayab nahi.
#[test]
fn searches_and_writes_during_a_retrain_stay_correct() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(
        &db,
        Metric::L2,
        HnswSettings {
            recall: Some(90),
            ivf: Some(IvfSettings::default()),
            ..HnswSettings::default()
        },
    );
    insert(&db, &s, 0..1_500);
    ready(&db, &s);
    let first = db.ivf_metrics(index_id(&s)).unwrap();
    insert(&db, &s, 1_500..3_100);
    let (weak, schema) = (Arc::downgrade(&db), s.clone());
    // Naya index ban chuka, swap baaki: theek yahan ke badlav bhi naye index mein pahunche. Neeche ki writes chalti rehti hain,
    // to dheemi machine par retrain ek se zyada baar ho sakta hai: har baar apni alag rows, taaki har delete sach mein ho.
    let round = AtomicUsize::new(0);
    db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
        if at == "rebuilt" {
            // Test khatam, db band ho raha hai: ab koi badlav nahi.
            let Some(db) = weak.upgrade() else {
                return Ok(());
            };
            let from = 80 * round.fetch_add(1, Ordering::Relaxed) as i64;
            let new = (from..from + 40).map(|i| (i, vector(i as u64 + 777)));
            put(&db, &schema, new);
            insert(&db, &schema, 9_000 + from..9_040 + from);
            let mut t = db.begin();
            delete(&mut t, &schema, from + 40..from + 80);
            t.commit().unwrap();
        }
        Ok(())
    })));
    // Koi bhi thread panic ho to baaki ruk jaayein, warna fail hone ki jagah test atak jaata.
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
                    assert_eq!(ann(&t, s, &q, 10, ALL), exact(&t, s, &q, 10));
                    assert_eq!(ann(&t, s, &q, 10, 2).len(), 10);
                    n += 3;
                    searched.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        let (db, s, stop) = (&db, &s, &stop);
        scope.spawn(move || {
            let mut i = 20_000;
            while !stop.load(Ordering::Relaxed) {
                insert(db, s, i..i + 5);
                i += 5;
            }
        });
        until("retrain", || {
            db.clean_ann(index_id(s)).unwrap();
            db.ann_stats().retrains >= 1
        });
        let seen = searched.load(Ordering::Relaxed);
        until("swap ke baad ki search", || {
            searched.load(Ordering::Relaxed) > seen + 5
        });
    });
    db.wait_ann_indexed();
    assert_exact(&db.begin(), &s, "retrain ke baad");
    let now = db.ivf_metrics(index_id(&s)).unwrap();
    assert!(now.nlist > first.nlist, "nayi ginti se nayi lists");
    assert_eq!(db.ann_len(index_id(&s)), {
        let rows = db.begin().count_rows(&s).unwrap();
        Some(rows)
    });
    assert!(db.begin().tuned_ef(&s, "emb", 10).unwrap().is_some());
}

// Khaali table par bana index pehle ek hi list rakhta hai; kaafi rows aate hi khud train hota hai.
#[test]
fn an_index_made_before_the_data_trains_itself() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(
        &db,
        Metric::L2,
        HnswSettings {
            ivf: Some(IvfSettings::default()),
            ..HnswSettings::default()
        },
    );
    ready(&db, &s);
    insert(&db, &s, 0..1_200);
    db.wait_ann_indexed();
    until("pehli training", || {
        db.clean_ann(index_id(&s)).unwrap();
        db.ivf_metrics(index_id(&s)).unwrap().nlist > 1
    });
    assert_exact(&db.begin(), &s, "training ke baad");
}

// Tombstones: index dobara bane bina, list by list hatte hain.
#[test]
fn compaction_drops_tombstones_without_a_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    db.pause_ann_indexer(false);
    let s = create(&db, Metric::Cosine, ivf(12));
    insert(&db, &s, 0..1_500);
    ready(&db, &s);
    let mut t = db.begin();
    delete(&mut t, &s, (0..1_500).step_by(3));
    t.commit().unwrap();
    db.wait_ann_indexed();
    until("compaction", || {
        db.clean_ann(index_id(&s)).unwrap();
        db.ivf_metrics(index_id(&s)).unwrap().dead == 0
    });
    let st = db.ann_stats();
    assert_eq!((st.cleanups, st.retrains), (1, 0));
    assert_exact(&db.begin(), &s, "compaction");
    assert!(!db.clean_ann(index_id(&s)).unwrap(), "ab kuch baaki nahi");
    // Nayi lists hi checkpoint hoti hain.
    assert!(db.checkpoint_ann(index_id(&s)).unwrap());
    drop(db);
    let db = open(dir.path());
    assert_exact(&db.begin(), &s, "restart");
    assert_eq!(db.ann_stats().loads, 1);
}

// Ek hi guchhe mein bharta data: flag ke saath sirf badi lists bantti hain, poora retrain nahi.
#[test]
fn local_split_replaces_a_retrain_when_lists_are_unbalanced() {
    for split in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        db.set_ann_local_split(split);
        let settings = HnswSettings {
            recall: Some(90),
            ..ivf(40)
        };
        let s = create(&db, Metric::L2, settings);
        insert(&db, &s, 0..3_000);
        ready(&db, &s);
        put(
            &db,
            &s,
            (0..1_100).map(|i| (50_000 + i, vector(i as u64 * 40))),
        );
        db.wait_ann_indexed();
        until("lists ki marammat", || {
            db.clean_ann(index_id(&s)).unwrap();
            !db.ivf_metrics(index_id(&s)).unwrap().needs_retrain
        });
        let st = db.ann_stats();
        assert_eq!((st.cleanups >= 1, st.retrains >= 1), (split, !split));
        assert_eq!(db.ivf_metrics(index_id(&s)).unwrap().nlist, 40);
        assert_exact(&db.begin(), &s, "marammat ke baad");
    }
}

#[test]
fn settings_are_checked_and_saved() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, ivf(5));
    // Bytes: version 7, aur IVF na ho to field hi nahi.
    let raw = encode_schema(&s).unwrap();
    assert_eq!(raw[0], 7);
    assert_eq!(decode_schema(&raw.into()).unwrap(), s);
    let mut plain = s.clone();
    plain.vector_cols[0].hnsw = Some(HnswSettings::default());
    let raw = encode_schema(&plain).unwrap();
    assert!(raw[0] < 7);
    assert!(!String::from_utf8_lossy(&raw).contains("ivf"));
    let some = |nlist, nprobe| IvfSettings { nlist, nprobe };
    let base = ivf(5);
    for (bad, why) in [
        (
            HnswSettings {
                partition: Some(1),
                ..base
            },
            "partition",
        ),
        (HnswSettings { m: Some(8), ..base }, "m"),
        (
            HnswSettings {
                ef: Some(8),
                ..base
            },
            "ef",
        ),
        (
            HnswSettings {
                quantization: Quantization::Sq8,
                ..base
            },
            "quantization",
        ),
        (
            HnswSettings {
                ivf: Some(some(Some(0), None)),
                ..base
            },
            "nlist 0",
        ),
        (
            HnswSettings {
                ivf: Some(some(None, Some(0))),
                ..base
            },
            "nprobe 0",
        ),
        (
            HnswSettings {
                ivf: Some(some(Some(usize::MAX), None)),
                ..base
            },
            "nlist bahut badi",
        ),
        (
            HnswSettings {
                recall: Some(90),
                ivf: Some(some(None, Some(3))),
                ..base
            },
            "recall aur nprobe saath",
        ),
    ] {
        let mut t = db.begin();
        let err = t.enable_ann("docs", "emb", bad);
        assert!(matches!(err, Err(ModelError::InvalidSchema(_))), "{why}");
    }
}

// Barabar doori par chhoti pk pehle, brute force ki tarah; node ids yahan pk ke ulte kram mein bante hain.
#[test]
fn equal_distances_are_ordered_by_key_not_by_insert_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, ivf(4));
    insert(&db, &s, 100..400);
    ready(&db, &s);
    for i in (0..30).rev() {
        put(&db, &s, [(i, far(20.0))]);
    }
    db.wait_ann_indexed();
    assert_eq!(db.ann_stats().delta, 0);
    let t = db.begin();
    let got = ann(&t, &s, &far(20.0), 5, ALL);
    assert_eq!(got.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
    assert_eq!(got, exact(&t, &s, &far(20.0), 5));
}
