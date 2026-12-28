//! Day 62: vector index quantization, DB ke andar: exact rerank, checkpoint, retrain, auto-tune.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Filter, HnswSettings, HybridOptions, HybridStrategy,
    Metric, ModelDb, Quantization, TableSchema, VectorColDef, VectorHit,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const DIM: u16 = 32;
const KINDS: [Quantization; 3] = [Quantization::Sq8, Quantization::Pq, Quantization::Binary];

fn open(dir: &Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(3_600));
    db
}

fn create(
    db: &Arc<ModelDb>,
    metric: Metric,
    quantization: Quantization,
    recall: Option<u8>,
) -> TableSchema {
    let column = |name: &str, ty| ColumnDef {
        name: name.into(),
        ty,
        nullable: false,
    };
    let mut t = db.begin();
    let s = t
        .create_table(TableSchema {
            durability: None,
            id: 0,
            name: "items".into(),
            model: DataModel::Relational,
            columns: vec![
                column("id", ColType::Int),
                column("emb", ColType::Vector { dim: DIM }),
            ],
            primary_key: vec![0],
            partition_key: vec![],
            clustering_key: vec![],
            vector_cols: vec![VectorColDef {
                col: 1,
                dim: DIM,
                metric,
                index_id: 0,
                hnsw: Some(HnswSettings {
                    m: Some(8), // debug build mein tez
                    quantization,
                    recall,
                    ..HnswSettings::default()
                }),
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

// 30 guchhon wala deterministic data. Splitmix64: LCG par kram wale seeds ke numbers id ke saath sarakte hain, yaani
// "wahi data" sach mein drift karta tha.
fn vector(seed: u64) -> Vec<f32> {
    let mut noise = [seed % 30 + 9_000, seed + 77].map(|s| {
        let mut x = s.wrapping_mul(0xD134_2543_DE82_EF95);
        move || {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let z = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (((z ^ (z >> 31)) >> 40) as f32 / 16_777_216.0) - 0.5
        }
    });
    (0..DIM)
        .map(|_| {
            let center = noise[0]();
            center + 0.4 * noise[1]() + 0.1
        })
        .collect()
}

// Doosri jagah ka data: codec ne aisa kabhi nahi dekha.
fn moved(seed: u64) -> Vec<f32> {
    let mut v = vector(seed);
    for (d, x) in v.iter_mut().enumerate() {
        *x = *x * 6.0 + if d % 3 == 0 { 8.0 } else { -2.0 };
    }
    v
}

// Nayi disha: `moved` cosine mein (unit length ke baad) purane range mein hi rehta hai, yaani wahan drift nahi.
fn turned(seed: u64) -> Vec<f32> {
    let mut v = vector(seed);
    v[0] += 4.0;
    v
}

fn insert(
    db: &Arc<ModelDb>,
    s: &TableSchema,
    ids: std::ops::Range<i64>,
    make: fn(u64) -> Vec<f32>,
) {
    for chunk in ids.collect::<Vec<_>>().chunks(500) {
        let mut t = db.begin();
        for &i in chunk {
            t.upsert_row(s, vec![Datum::Int(i), Datum::Vector(make(i as u64))])
                .unwrap();
        }
        t.commit().unwrap();
    }
}

fn hits(db: &Arc<ModelDb>, s: &TableSchema, q: &[f32], k: usize) -> Vec<VectorHit> {
    db.begin().vector_search_ann(s, "emb", q, k, 80).unwrap()
}

fn id(h: &VectorHit) -> i64 {
    match h.pk[0] {
        Datum::Int(i) => i,
        _ => unreachable!(),
    }
}

fn first(db: &Arc<ModelDb>, s: &TableSchema, q: &[f32]) -> i64 {
    id(&hits(db, s, q, 1)[0])
}

fn answers(db: &Arc<ModelDb>, s: &TableSchema) -> Vec<Vec<i64>> {
    (0..30)
        .map(|q| {
            hits(db, s, &vector(1_000_000 + q), 10)
                .iter()
                .map(id)
                .collect()
        })
        .collect()
}

// recall@10. Saath mein: har lautaya distance **asli** hai (exact search wala hi).
fn recall(db: &Arc<ModelDb>, s: &TableSchema, make: fn(u64) -> Vec<f32>, ef: usize) -> f64 {
    let t = db.begin();
    let mut found = 0;
    for q in 0..40 {
        let q = make(1_000_000 + q);
        let exact = t.vector_search(s, "emb", &q, 10).unwrap();
        let want: HashSet<(i64, u32)> = exact
            .iter()
            .map(|h| (id(h), h.distance.to_bits()))
            .collect();
        let worst = exact[9].distance;
        for h in t.vector_search_ann(s, "emb", &q, 10, ef).unwrap() {
            if want.contains(&(id(&h), h.distance.to_bits())) {
                found += 1;
            } else {
                assert!(h.distance >= worst, "distance asli nahi: {h:?}, {worst}");
            }
        }
    }
    found as f64 / 400.0
}

fn index_id(s: &TableSchema) -> u32 {
    s.vector_cols[0].index_id
}

fn file(dir: &Path, s: &TableSchema) -> PathBuf {
    dir.join("ann").join(format!("{}.hnsw", index_id(s)))
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < deadline, "intezaar khatam: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn answers_are_exact_distances_with_good_recall_and_less_memory() {
    let mut bytes = Vec::new();
    for metric in [Metric::L2, Metric::Cosine, Metric::Dot] {
        // Har metric x quantizer `hnsw_quant.rs` mein; yahan L2 par sab, baaki par ek.
        let kinds = [Quantization::None].into_iter().chain(KINDS);
        for kind in kinds.filter(|&k| metric == Metric::L2 || k == Quantization::Sq8) {
            let dir = tempfile::tempdir().unwrap();
            let db = open(dir.path());
            let s = create(&db, metric, kind, None);
            insert(&db, &s, 0..1_200, vector);
            let r = recall(&db, &s, vector, 80);
            println!("{metric:?} {kind:?}: recall {r:.3}");
            assert!(r > 0.9, "{metric:?} {kind:?}: {r}");
            db.wait_ann_indexed();
            bytes.push(db.ann_memory_bytes() / 1_200);

            // Graph mein na lage badlav: exact distance se judte hain. Naya, badla hua, apna uncommitted.
            db.pause_ann_indexer(true);
            insert(&db, &s, 5_000..5_001, moved);
            assert_eq!(first(&db, &s, &moved(5_000)), 5_000);
            let mut t = db.begin();
            t.upsert_row(&s, vec![Datum::Int(3), Datum::Vector(moved(9_999))])
                .unwrap();
            let own = t
                .vector_search_ann(&s, "emb", &moved(9_999), 1, 80)
                .unwrap();
            if metric != Metric::Dot {
                assert_eq!(id(&own[0]), 3, "{metric:?} {kind:?}");
            }
            drop(t);
            // Filter ke saath bhi: sirf maange hue pks, exact kram mein.
            let pks: Vec<Vec<Datum>> = (0..400).map(|i| vec![Datum::Int(i * 3)]).collect();
            let opts = HybridOptions {
                ef: 80,
                strategy: HybridStrategy::FilteredAnn,
                ..HybridOptions::default()
            };
            let t = db.begin();
            let run = |strategy| {
                let opts = HybridOptions { strategy, ..opts };
                t.hybrid_search(&s, "emb", &vector(1), 10, &Filter::PkIn(pks.clone()), &opts)
                    .unwrap()
                    .hits
            };
            let (ann, exact) = (
                run(HybridStrategy::FilteredAnn),
                run(HybridStrategy::PreFilter),
            );
            assert_eq!(ann.len(), 10);
            let same = ann.iter().filter(|h| exact.contains(h)).count();
            assert!(same >= 8, "{metric:?} {kind:?}: {same}");
        }
    }
    // 32d: f32 128 bytes; Sq8 32, Pq 8 (+ 32 KB centroids, yahan 27 per vector), Binary 16. L2 wali chaar.
    println!("bytes/vector [none, sq8, pq, binary] L2, phir sq8 cosine, dot: {bytes:?}");
    assert!(bytes[1] + 90 < bytes[0]);
    assert!(bytes[2] + 85 < bytes[0]);
    assert!(bytes[3] + 105 < bytes[0]);
}

#[test]
fn restart_loads_codes_and_replays_later_writes() {
    for metric in [Metric::L2, Metric::Cosine] {
        for kind in KINDS {
            if metric == Metric::Cosine && kind != Quantization::Sq8 {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let (s, before, bytes) = {
                let db = open(dir.path());
                let s = create(&db, metric, kind, None);
                insert(&db, &s, 0..1_500, vector);
                answers(&db, &s);
                insert(&db, &s, 1_500..1_600, vector); // codes jo training ke baad jude
                db.wait_ann_indexed();
                assert!(db.checkpoint_ann(index_id(&s)).unwrap());
                let out = (s.clone(), answers(&db, &s), db.ann_memory_bytes());
                insert(&db, &s, 7_000..7_010, moved); // checkpoint ke baad
                out
            };
            let raw = std::fs::read(file(dir.path(), &s)).unwrap();
            assert_eq!(raw[8], 2, "format version");
            let db = open(dir.path());
            db.pause_ann_indexer(true);
            assert_eq!(answers(&db, &s), before, "{kind:?}");
            assert_eq!(db.ann_memory_bytes(), bytes);
            assert_eq!(first(&db, &s, &moved(7_003)), 7_003);
            db.pause_ann_indexer(false);
            db.wait_ann_indexed();
            let st = db.ann_stats();
            assert_eq!((st.loads, st.rejected_files), (1, 0));
            assert_eq!(db.ann_len(index_id(&s)), Some(1_610));
        }
    }
}

// Dot: query data se bahut chhoti ho to use data ki aam lambai tak kheencha jaata hai. Wo lambai file mein nahi, codes se
// dobara nikalti hai: restart ke baad bhi wahi (achhe) jawab.
#[test]
fn tiny_dot_queries_work_before_and_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let ask = |db: &Arc<ModelDb>, s: &TableSchema| {
        let mut found = 0;
        for q in 0..30 {
            let q: Vec<f32> = vector(1_000_000 + q).iter().map(|x| x * 0.001).collect();
            let exact = db.begin().vector_search(s, "emb", &q, 10).unwrap();
            let got = hits(db, s, &q, 10);
            let want: HashSet<i64> = exact.iter().map(id).collect();
            found += got.iter().filter(|h| want.contains(&id(h))).count();
        }
        found
    };
    let s = {
        let db = open(dir.path());
        let s = create(&db, Metric::Dot, Quantization::Binary, None);
        insert(&db, &s, 0..1_500, vector);
        let found = ask(&db, &s);
        assert!(found >= 255, "{found} / 300");
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        s
    };
    let db = open(dir.path());
    let found = ask(&db, &s);
    assert_eq!(db.ann_stats().loads, 1);
    assert!(found >= 255, "restart ke baad {found} / 300");
}

// Purane binary ki (version 1, f32) file quantized index ke liye: mana, storage se dobara build, jawab sahi. Yahi
// kharab header, badla hua version aur beech se bigdi codes wali file par.
#[test]
fn files_of_another_format_are_rejected_and_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let make = |kind| {
        let db = open(dir.path());
        db.drop_ann_indexes();
        let mut t = db.begin();
        let settings = HnswSettings {
            quantization: kind,
            ..HnswSettings::default()
        };
        let s = t.enable_ann("items", "emb", settings).unwrap();
        t.commit().unwrap();
        answers(&db, &s);
        db.wait_ann_indexed();
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        let bytes = std::fs::read(file(dir.path(), &s)).unwrap();
        (s, bytes)
    };
    {
        let db = open(dir.path());
        let s = create(&db, Metric::L2, Quantization::None, None);
        insert(&db, &s, 0..1_200, vector);
    }
    let (plain_schema, plain) = make(Quantization::None);
    assert_eq!(plain[8], 1, "bina quantization file ka format wahi purana");
    let (s, coded) = make(Quantization::Sq8);
    assert!(coded.len() + 1_200 * 90 < plain.len(), "file mein f32 nahi");
    let patched = |at: usize, byte: u8| {
        let mut b = coded.clone();
        b[at] = byte;
        b
    };
    let bad = [
        ("version 1 ki file", plain.clone()),
        ("quantized file par version 1", patched(8, 1)),
        ("aage ka version", patched(8, 3)),
        ("bigda hua code", {
            let at = coded.len() - 200;
            patched(at, !coded[at])
        }),
        ("kati hui", coded[..coded.len() - 40].to_vec()),
    ];
    for (what, bytes) in bad {
        std::fs::write(file(dir.path(), &s), bytes).unwrap();
        let db = open(dir.path());
        assert_eq!(first(&db, &s, &vector(11)), 11, "{what}");
        let st = db.ann_stats();
        assert_eq!((st.loads, st.rejected_files), (0, 1), "{what}");
    }
    // Ulta: f32 wala index quantized file nahi maanta.
    std::fs::write(file(dir.path(), &s), &coded).unwrap();
    let db = open(dir.path());
    assert_eq!(first(&db, &plain_schema, &vector(11)), 11);
    assert_eq!(db.ann_stats().rejected_files, 1);
}

// Chhota index f32 par rehta hai; bada hote hi background mein codes ban jaate hain, beech ke commits samet.
#[test]
fn a_small_index_is_quantized_once_it_grows() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, Quantization::Sq8, Some(90));
    answers(&db, &s); // khaali table par graph
    insert(&db, &s, 0..500, vector);
    db.wait_ann_indexed();
    assert!(!db.clean_ann(index_id(&s)).unwrap());
    let per = |db: &Arc<ModelDb>| db.ann_memory_bytes() / db.ann_len(index_id(&s)).unwrap();
    let full = per(&db);
    // Chhote (f32) index ki file bhi version 2 hai aur load hoti hai.
    assert!(db.checkpoint_ann(index_id(&s)).unwrap());
    drop(db);
    let db = open(dir.path());
    assert_eq!(first(&db, &s, &vector(7)), 7);
    assert_eq!(db.ann_stats().loads, 1);

    let (weak, s2) = (Arc::downgrade(&db), s.clone());
    db.set_ann_checkpoint_hook(Some(Arc::new(move |at| {
        if at == "rebuilt" {
            // Naya graph ban chuka, swap baaki: ye badlav dono mein pahunchne chahiye.
            let db = weak.upgrade().unwrap();
            insert(&db, &s2, 9_000..9_050, moved);
            let mut t = db.begin();
            assert!(t.delete_row(&s2, &[Datum::Int(1)]).unwrap());
            t.commit().unwrap();
            assert_eq!(first(&db, &s2, &moved(9_001)), 9_001);
        }
        Ok(())
    })));
    insert(&db, &s, 500..1_500, vector);
    until("retrain", || db.ann_stats().retrains == 1);
    db.set_ann_checkpoint_hook(None);
    db.wait_ann_indexed();
    assert_eq!(db.ann_len(index_id(&s)), Some(1_549));
    assert!(per(&db) + 90 < full, "{} vs {full}", per(&db));
    assert_eq!(first(&db, &s, &moved(9_001)), 9_001);
    assert!(hits(&db, &s, &vector(1), 10).iter().all(|h| id(h) != 1));
    assert!(recall(&db, &s, vector, 80) > 0.9);
}

// Data badal jaaye to codec ke error se pata chale, graph dobara bane, aur recall wapas aaye.
#[test]
fn drift_retrains_the_codec() {
    std::thread::scope(|scope| {
        for kind in KINDS {
            scope.spawn(move || drift_retrains(kind));
        }
    });
}

fn drift_retrains(kind: Quantization) {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, kind, None);
    insert(&db, &s, 0..1_500, vector);
    answers(&db, &s);
    // Usi tarah ka data: retrain nahi.
    insert(&db, &s, 1_500..2_600, vector);
    db.wait_ann_indexed();
    assert!(!db.clean_ann(index_id(&s)).unwrap(), "{kind:?}");
    assert_eq!(db.ann_stats().retrains, 0, "{kind:?}: bina drift ke");
    db.set_ann_checkpoint_hook(Some(Arc::new(|at| {
        // Retrain rok kar pehle ka recall naapo.
        if at == "rebuilt" {
            Err(std::io::Error::other("abhi nahi"))
        } else {
            Ok(())
        }
    })));
    insert(&db, &s, 10_000..11_500, moved);
    db.wait_ann_indexed();
    assert!(
        db.clean_ann(index_id(&s)).is_err(),
        "{kind:?}: retrain chahiye tha"
    );
    let before = recall(&db, &s, moved, 80);
    // Drift ka hisaab file mein bhi: restart ke baad retrain phir bhi due hai. Hook laga hi rehta hai (checkpoint
    // par asar nahi): hatate hi background upkeep ka chalta retrain swap ho jaata.
    assert!(db.checkpoint_ann(index_id(&s)).unwrap());
    drop(db);
    let db = open(dir.path());
    db.pause_ann_indexer(true); // upkeep thread humse pehle retrain na kare
    first(&db, &s, &vector(1));
    assert_eq!(db.ann_stats().loads, 1);
    assert!(db.clean_ann(index_id(&s)).unwrap(), "{kind:?}");
    assert_eq!(db.ann_stats().retrains, 1);
    db.pause_ann_indexer(false);
    let after = recall(&db, &s, moved, 80);
    println!("{kind:?}: drift ke baad recall {before:.3}, retrain ke baad {after:.3}");
    assert!(
        after > 0.9 && after >= before,
        "{kind:?}: {before} -> {after}"
    );
    assert!(!db.clean_ann(index_id(&s)).unwrap(), "ek baar kaafi");
}

// Retrain chalte waqt searches aur writes: har likha hua vector turant mile, aur ant mein kuch na chhoote.
#[test]
fn retrain_under_concurrent_writes_and_searches() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::Cosine, Quantization::Sq8, None);
    insert(&db, &s, 0..1_100, vector);
    answers(&db, &s);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut n = 0;
            while !done.load(Ordering::Relaxed) {
                n += 1;
                assert_eq!(hits(&db, &s, &vector(n), 5).len(), 5);
                db.checkpoint_ann(index_id(&s)).unwrap();
            }
        });
        let writers: Vec<_> = (0..3i64)
            .map(|w| {
                let (db, s) = (&db, &s);
                scope.spawn(move || {
                    for i in 0..500 {
                        let id = 10_000 * (w + 1) + i;
                        insert(db, s, id..id + 1, turned);
                        assert_eq!(first(db, s, &turned(id as u64)), id);
                    }
                })
            })
            .collect();
        let ok = writers.into_iter().all(|w| w.join().is_ok());
        let deadline = Instant::now() + Duration::from_secs(60);
        while ok && db.ann_stats().retrains == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        done.store(true, Ordering::Relaxed);
        assert!(ok && db.ann_stats().retrains > 0);
        reader.join().unwrap();
    });
    let check = |db: &Arc<ModelDb>| {
        answers(db, &s);
        db.wait_ann_indexed();
        assert_eq!(db.ann_len(index_id(&s)), Some(2_600));
        assert!(recall(db, &s, turned, 80) > 0.9);
    };
    check(&db);
    drop(db);
    check(&open(dir.path()));
}

// Codec badla to purana `ef` bekaar: turant dobara chuna jaata hai. Target 1%: f32 par sabse chhota beam (10), quantized
// par rerank ki gehraai (40) se neeche nahi.
#[test]
fn a_new_codec_is_tuned_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Metric::L2, Quantization::Sq8, Some(1));
    let ef = || db.begin().tuned_ef(&s, "emb", 10).unwrap();
    insert(&db, &s, 0..900, vector);
    first(&db, &s, &vector(1));
    until("f32 tune", || ef() == Some(10));
    insert(&db, &s, 900..1_050, vector);
    until("codec", || db.ann_stats().retrains == 1);
    until("naya tune", || ef() == Some(40));
}

// `ef` usi raaste (codes + rerank) par chuna jaaye jisse search chalti hai: chune `ef` par DB ka asli recall target par.
#[test]
fn tuned_ef_is_measured_through_codes_and_rerank() {
    for kind in KINDS {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        let s = create(&db, Metric::L2, kind, Some(90));
        insert(&db, &s, 0..2_000, vector);
        let ef = db.begin().tuned_ef(&s, "emb", 10).unwrap().unwrap();
        assert!((40..4_096).contains(&ef), "{kind:?}: {ef}");
        let r = recall(&db, &s, vector, ef);
        println!("{kind:?}: ef {ef}, recall {r:.3}");
        assert!(r > 0.85, "{kind:?}: ef {ef}, recall {r}");
        // Restart par wahi, bina dobara tune.
        db.wait_ann_indexed();
        assert!(db.checkpoint_ann(index_id(&s)).unwrap());
        drop(db);
        let db = open(dir.path());
        assert_eq!(db.begin().tuned_ef(&s, "emb", 10).unwrap(), Some(ef));
        assert_eq!(db.ann_stats().loads, 1);
    }
}
