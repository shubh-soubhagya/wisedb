//! Day 36: async HNSW indexing. Commit graph ko nahi chhoota; search graph + index log ke delta se sahi rehti hai.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Filter, HnswSettings, HybridOptions, HybridStrategy,
    Metric, ModelDb, TableSchema, VectorColDef, VectorHit,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const DIM: u16 = 8;

fn open(dir: &std::path::Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    ModelDb::new(mgr)
}

fn create(db: &Arc<ModelDb>) -> TableSchema {
    let mut t = db.begin();
    let s = t
        .create_table(TableSchema {
            durability: None,
            id: 0,
            name: "items".into(),
            model: DataModel::Relational,
            columns: vec![
                ColumnDef {
                    name: "id".into(),
                    ty: ColType::Int,
                    nullable: false,
                },
                ColumnDef {
                    name: "emb".into(),
                    ty: ColType::Vector { dim: DIM },
                    nullable: true,
                },
            ],
            primary_key: vec![0],
            partition_key: vec![],
            clustering_key: vec![],
            vector_cols: vec![VectorColDef {
                col: 1,
                dim: DIM,
                metric: Metric::L2,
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

fn insert(db: &Arc<ModelDb>, s: &TableSchema, ids: std::ops::Range<i64>) {
    let mut t = db.begin();
    for i in ids {
        t.upsert_row(s, vec![Datum::Int(i), Datum::Vector(vector(i as u64))])
            .unwrap();
    }
    t.commit().unwrap();
}

fn put(db: &Arc<ModelDb>, s: &TableSchema, id: i64, v: &[f32]) {
    let mut t = db.begin();
    t.upsert_row(s, vec![Datum::Int(id), Datum::Vector(v.to_vec())])
        .unwrap();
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

fn nearest(db: &Arc<ModelDb>, s: &TableSchema, q: &[f32], k: usize) -> Vec<i64> {
    ids(&db.begin().vector_search_ann(s, "emb", q, k, 64).unwrap())
}

fn far() -> Vec<f32> {
    vec![100.0; usize::from(DIM)]
}

// Graph bana kar indexer ko idle tak le jao.
fn warm(db: &Arc<ModelDb>, s: &TableSchema) {
    nearest(db, s, &far(), 1);
    db.wait_ann_indexed();
}

// Bug 2 ka regression: indexer ruka hua (graph peeche), phir bhi doosre session ko commit turant dikhe.
// Saath mein update aur delete bhi: graph ka purana haal galat nateeja na de.
#[test]
fn committed_vectors_are_searchable_before_the_graph_has_them() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    insert(&db, &s, 0..200);
    warm(&db, &s);
    let index_id = s.vector_cols[0].index_id;
    db.pause_ann_indexer(true);

    put(&db, &s, 1000, &far());
    assert_eq!(
        db.ann_len(index_id),
        Some(200),
        "commit ne graph ko nahi chhua"
    );
    assert_eq!(db.ann_stats().delta, 1);
    assert_eq!(nearest(&db, &s, &far(), 1), vec![1000]);

    // Purani row ko door le jao: naya vector delta se aaye.
    let other: Vec<f32> = vec![-100.0; usize::from(DIM)];
    put(&db, &s, 5, &other);
    assert_eq!(nearest(&db, &s, &other, 1), vec![5]);
    // Aur ab hata do: graph mein purana vector hai, par search mein nahi aana chahiye.
    let mut t = db.begin();
    assert!(t.delete_row(&s, &[Datum::Int(1000)]).unwrap());
    t.commit().unwrap();
    assert_ne!(nearest(&db, &s, &far(), 1), vec![1000]);

    // Indexer chalte hi graph barabar, delta zero, nateeje wahi.
    db.pause_ann_indexer(false);
    db.wait_ann_indexed();
    let st = db.ann_stats();
    assert_eq!((st.delta, st.lag_ms), (0, 0));
    assert_eq!(db.ann_len(index_id), Some(200));
    assert_eq!(nearest(&db, &s, &other, 1), vec![5]);
}

// Purana snapshot: uske baad ke commits (graph ya delta, dono raste se) nahi dikhte.
#[test]
fn an_older_snapshot_does_not_see_later_commits_from_the_delta() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    insert(&db, &s, 0..50);
    warm(&db, &s);
    db.pause_ann_indexer(true);
    let old = db.begin();
    put(&db, &s, 1000, &far());
    let hits = ids(&old.vector_search_ann(&s, "emb", &far(), 1, 64).unwrap());
    assert_ne!(hits, vec![1000]);
    assert_eq!(hits.len(), 1);
}

// Indexer band ho to bhi recall wahi (poora delta brute force se).
#[test]
fn recall_holds_when_everything_is_still_in_the_delta() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    warm(&db, &s); // khaali graph
    db.pause_ann_indexer(true);
    for chunk in 0..6 {
        insert(&db, &s, chunk * 100..(chunk + 1) * 100);
    }
    assert_eq!(db.ann_len(s.vector_cols[0].index_id), Some(0));
    let t = db.begin();
    for q in 0..10 {
        let q = vector(10_000 + q);
        let exact = ids(&t.vector_search(&s, "emb", &q, 10).unwrap());
        let ann = ids(&t.vector_search_ann(&s, "emb", &q, 10, 64).unwrap());
        assert_eq!(ann, exact, "delta brute force exact hai");
    }
}

// Hybrid: dono strategies delta ko dekhein aur filter bhi maanein.
#[test]
fn hybrid_search_reads_the_delta_and_applies_the_filter() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    insert(&db, &s, 0..100);
    warm(&db, &s);
    db.pause_ann_indexer(true);
    put(&db, &s, 1000, &far());
    put(&db, &s, 2000, &far());
    let filter = Filter::PkIn(vec![
        vec![Datum::Int(1)],
        vec![Datum::Int(2)],
        vec![Datum::Int(2000)],
    ]);
    for strategy in [HybridStrategy::FilteredAnn, HybridStrategy::PreFilter] {
        let opts = HybridOptions {
            strategy,
            ..HybridOptions::default()
        };
        let t = db.begin();
        let got = t
            .hybrid_search(&s, "emb", &far(), 1, &filter, &opts)
            .unwrap();
        assert_eq!(got.hits.len(), 1, "{strategy:?}");
        assert_eq!(got.hits[0].row[0], Datum::Int(2000), "{strategy:?}");
        // Filter ke bina dono door wale.
        let all = t
            .hybrid_search(&s, "emb", &far(), 2, &Filter::None, &opts)
            .unwrap();
        let got: HashSet<String> = all.hits.iter().map(|h| format!("{:?}", h.row[0])).collect();
        assert_eq!(got.len(), 2);
        assert!(
            got.contains("Int(1000)") && got.contains("Int(2000)"),
            "{got:?}"
        );
    }
}

// Indexer ke batch se badi transaction (ek hi commit_ts par kai batches): kuch chhoote nahi, delta bhi sahi.
#[test]
fn a_commit_larger_than_one_indexer_batch_is_applied_completely() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    warm(&db, &s);
    insert(&db, &s, 0..700);
    insert(&db, &s, 700..1_000);
    db.wait_ann_indexed();
    assert_eq!(db.ann_len(s.vector_cols[0].index_id), Some(1_000));
    assert_eq!(db.ann_stats().delta, 0);
    for i in [0, 255, 256, 699, 700, 999] {
        assert_eq!(nearest(&db, &s, &vector(i), 1), vec![i as i64]);
    }
}

// Log trim: lag chuki entries storage se hat jaati hain, aur uske baad bhi search / naya build sahi.
#[test]
fn applied_log_entries_are_trimmed() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    db.set_ann_trim_every(1);
    warm(&db, &s);
    let id = s.vector_cols[0].index_id;
    let log_entries = |db: &Arc<ModelDb>| {
        let prefix = wisedb_model::keys::ann_log_prefix(id);
        let end = wisedb_model::keys::prefix_end(&prefix).unwrap();
        db.begin().raw().scan(&prefix, &end).unwrap().count()
    };
    db.pause_ann_indexer(true);
    insert(&db, &s, 0..300);
    assert_eq!(log_entries(&db), 300);
    let old = db.begin(); // trim se pehle ka snapshot
    db.pause_ann_indexer(false);
    db.wait_ann_indexed();
    assert_eq!(log_entries(&db), 0);
    assert_eq!(
        ids(&old.vector_search_ann(&s, "emb", &vector(7), 1, 64).unwrap()),
        vec![7]
    );
    db.drop_ann_indexes();
    assert_eq!(nearest(&db, &s, &vector(7), 1), vec![7]);
}

// Jis index ka graph kabhi nahi bana (ya table hat gayi) uska log bhi badhta nahi rehta.
#[test]
fn log_of_an_index_without_a_graph_is_trimmed() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    db.set_ann_trim_every(50);
    let prefix = wisedb_model::keys::ann_log_prefix(s.vector_cols[0].index_id);
    let end = wisedb_model::keys::prefix_end(&prefix).unwrap();
    insert(&db, &s, 0..120);
    db.wait_ann_indexed();
    assert_eq!(db.begin().raw().scan(&prefix, &end).unwrap().count(), 0);
    assert!(db.ann_len(s.vector_cols[0].index_id).is_none());
    assert_eq!(nearest(&db, &s, &vector(3), 1), vec![3]);
}

// Crash/restart jab graph peeche ho: naya graph storage se + naye commits log se.
#[test]
fn restart_with_an_unapplied_log_gives_correct_results() {
    let dir = tempfile::tempdir().unwrap();
    let s = {
        let db = open(dir.path());
        let s = create(&db);
        insert(&db, &s, 0..100);
        warm(&db, &s);
        db.pause_ann_indexer(true);
        put(&db, &s, 1000, &far());
        let mut t = db.begin();
        t.delete_row(&s, &[Datum::Int(3)]).unwrap();
        t.commit().unwrap();
        s
    }; // indexer ne ye do commits kabhi nahi lagaye
    let db = open(dir.path());
    assert_eq!(nearest(&db, &s, &far(), 1), vec![1000]);
    assert_ne!(nearest(&db, &s, &vector(3), 1), vec![3]);
    assert_eq!(db.ann_len(s.vector_cols[0].index_id), Some(100));
}

// Backpressure: backlog limit se upar ho to commit rukta hai (par safal hota hai) jab tak indexer kam na kare.
#[test]
fn commits_slow_down_when_the_indexer_falls_behind() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    warm(&db, &s);
    db.set_ann_max_delta(10);
    for i in 0..30 {
        put(&db, &s, i, &vector(i as u64));
    }
    db.wait_ann_indexed();
    // Ek badi transaction backlog ko limit se upar le jaati hai; uske turant baad ke commits ko rukna padta hai.
    for round in 0..20 {
        insert(
            &db,
            &s,
            1_000 + round * 2_000..1_000 + round * 2_000 + 2_000,
        );
        put(&db, &s, round, &vector(round as u64));
        if db.ann_stats().throttled > 0 {
            break;
        }
    }
    assert!(db.ann_stats().throttled > 0, "{:?}", db.ann_stats());
}

// 16 writers + 16 searchers saath: koi error nahi, aur aakhir mein graph storage ke barabar.
#[test]
fn concurrent_writers_and_searchers() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    db.set_ann_trim_every(64);
    insert(&db, &s, 0..200);
    warm(&db, &s);
    let done = Arc::new(AtomicBool::new(false));
    let searchers: Vec<_> = (0..16)
        .map(|w| {
            let (db, s, done) = (db.clone(), s.clone(), done.clone());
            std::thread::spawn(move || {
                let mut n = 0u64;
                while !done.load(Ordering::Relaxed) {
                    n += 1;
                    let hits = db
                        .begin()
                        .vector_search_ann(&s, "emb", &vector(n * 31 + w), 5, 32)
                        .unwrap();
                    assert_eq!(hits.len(), 5);
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        })
        .collect();
    let writers: Vec<_> = (0..16i64)
        .map(|w| {
            let (db, s) = (db.clone(), s.clone());
            std::thread::spawn(move || {
                for i in 0..40 {
                    let id = 1_000 + w * 100 + i;
                    put(&db, &s, id, &vector(id as u64));
                    // Apna commit turant dikhe.
                    assert_eq!(nearest(&db, &s, &vector(id as u64), 1), vec![id]);
                }
            })
        })
        .collect();
    for h in writers {
        h.join().unwrap();
    }
    done.store(true, Ordering::Relaxed);
    for h in searchers {
        h.join().unwrap();
    }
    db.wait_ann_indexed();
    assert_eq!(db.ann_len(s.vector_cols[0].index_id), Some(200 + 16 * 40));
    assert_eq!(db.ann_stats().delta, 0);
}

// Delta ka sabse paas wala row apni hi transaction mein hataya ho to agla sabse paas wala mile (khaali nahi).
#[test]
fn own_delete_of_a_delta_row_does_not_shrink_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    warm(&db, &s);
    db.pause_ann_indexer(true);
    put(&db, &s, 1000, &far());
    put(&db, &s, 2000, &vector(1));
    let mut t = db.begin();
    assert!(t.delete_row(&s, &[Datum::Int(1000)]).unwrap());
    assert_eq!(
        ids(&t.vector_search_ann(&s, "emb", &far(), 1, 64).unwrap()),
        vec![2000]
    );
}

// Recall target wala `ef` query ke `k` ke saath badhta hai.
#[test]
fn tuned_ef_grows_with_k() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db);
    insert(&db, &s, 0..100);
    let mut t = db.begin();
    let settings = HnswSettings {
        m: None,
        ef: None,
        recall: Some(1),
        ..HnswSettings::default()
    };
    let s = t.enable_ann("items", "emb", settings).unwrap();
    t.commit().unwrap();
    let t = db.begin();
    assert_eq!(t.tuned_ef(&s, "emb", 10).unwrap(), Some(10));
    assert_eq!(t.tuned_ef(&s, "emb", 40).unwrap(), Some(64));
    assert_eq!(t.tuned_ef(&s, "emb", 100).unwrap(), Some(100));
}

// Khaali table par bana index: pehle inserts ke baad indexer `ef` background mein chunta hai.
#[test]
fn indexer_tunes_ef_after_inserts() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    create(&db);
    let mut t = db.begin();
    let settings = HnswSettings {
        m: None,
        ef: None,
        recall: Some(1),
        ..HnswSettings::default()
    };
    let s = t.enable_ann("items", "emb", settings).unwrap();
    t.commit().unwrap();
    let t = db.begin();
    assert_eq!(t.tuned_ef(&s, "emb", 10).unwrap(), None); // khaali graph banta hai
    drop(t);
    insert(&db, &s, 0..100);
    db.wait_ann_indexed();
    db.wait_ann_tuned(s.vector_cols[0].index_id);
    let t = db.begin();
    assert_eq!(t.tuned_ef(&s, "emb", 10).unwrap(), Some(10));
}
