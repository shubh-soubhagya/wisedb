//! ANN integration: HNSW + transactions + storage. Rebuild, rollback, snapshot, concurrency, 100k checkpoint (ignored).

use std::collections::HashSet;
use std::sync::Arc;

use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Metric, ModelDb, TableSchema, VectorColDef, VectorHit,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const DIM: u16 = 8;

fn open(dir: &std::path::Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    ModelDb::new(mgr)
}

fn schema(dim: u16) -> TableSchema {
    TableSchema {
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
                ty: ColType::Vector { dim },
                nullable: true,
            },
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: 1,
            dim,
            metric: Metric::L2,
            index_id: 0,
            hnsw: None,
        }],
        indexes: vec![],
        inverted: vec![],
        clustering_desc: vec![],
        conflict_mode: Default::default(),
        default_ttl_secs: None,
    }
}

struct Lcg(u64);
impl Lcg {
    fn vec(&mut self, dim: usize) -> Vec<f32> {
        (0..dim)
            .map(|_| {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((self.0 >> 40) as f32 / 16_777_216.0) - 0.5
            })
            .collect()
    }
}

fn row(id: i64, v: &[f32]) -> Vec<Datum> {
    vec![Datum::Int(id), Datum::Vector(v.to_vec())]
}

fn ids(hits: &[VectorHit]) -> Vec<i64> {
    hits.iter()
        .map(|h| match h.pk[0] {
            Datum::Int(i) => i,
            _ => unreachable!(),
        })
        .collect()
}

fn fill(db: &Arc<ModelDb>, n: i64, seed: u64) -> (TableSchema, Vec<Vec<f32>>) {
    let mut tx = db.begin();
    let s = tx.create_table(schema(DIM)).unwrap();
    tx.commit().unwrap();
    let mut rng = Lcg(seed);
    let mut vs = Vec::new();
    for chunk in (0..n).collect::<Vec<_>>().chunks(500) {
        let mut tx = db.begin();
        for &i in chunk {
            let v = rng.vec(usize::from(DIM));
            tx.insert_row(&s, row(i, &v)).unwrap();
            vs.push(v);
        }
        tx.commit().unwrap();
    }
    (s, vs)
}

#[test]
fn ann_matches_exact_and_rebuilds_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = Lcg(99);
    let q = rng.vec(usize::from(DIM));
    let want = {
        let db = open(dir.path());
        let (s, _) = fill(&db, 800, 7);
        let tx = db.begin();
        let exact = tx.vector_search(&s, "emb", &q, 10).unwrap();
        let ann = tx.vector_search_ann(&s, "emb", &q, 10, 128).unwrap();
        let (e, a): (HashSet<_>, HashSet<_>) = (
            ids(&exact).into_iter().collect(),
            ids(&ann).into_iter().collect(),
        );
        assert!(e.intersection(&a).count() >= 9, "recall {e:?} vs {a:?}");
        exact
    };
    // Restart: naya ModelDb, graph khaali; pehli search storage se rebuild karti hai.
    let db = open(dir.path());
    let s = {
        let tx = db.begin();
        tx.get_table("items").unwrap().unwrap()
    };
    assert!(db.ann_len(s.vector_cols[0].index_id).is_none());
    let tx = db.begin();
    let ann = tx.vector_search_ann(&s, "emb", &q, 10, 128).unwrap();
    assert_eq!(db.ann_len(s.vector_cols[0].index_id), Some(800));
    let hit = ids(&ann)
        .into_iter()
        .filter(|i| ids(&want).contains(i))
        .count();
    assert!(hit >= 9, "rebuild ke baad recall {hit}/10");
}

#[test]
fn rollback_snapshot_and_own_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let (s, _) = fill(&db, 300, 3);
    let far = vec![100.0f32; usize::from(DIM)]; // sabse door; query yahin rakhenge
                                                // Graph bana lo.
    db.begin()
        .vector_search_ann(&s, "emb", &far, 1, 64)
        .unwrap();
    let index_id = s.vector_cols[0].index_id;
    assert_eq!(db.ann_len(index_id), Some(300));

    // Apni uncommitted insert search mein dikhe; graph mein nahi.
    let mut tx = db.begin();
    tx.insert_row(&s, row(1000, &far)).unwrap();
    assert_eq!(
        ids(&tx.vector_search_ann(&s, "emb", &far, 1, 64).unwrap()),
        vec![1000]
    );
    assert_eq!(db.ann_len(index_id), Some(300));
    tx.rollback();
    assert_eq!(db.ann_len(index_id), Some(300));
    assert_ne!(
        ids(&db
            .begin()
            .vector_search_ann(&s, "emb", &far, 1, 64)
            .unwrap()),
        vec![1000]
    );

    // Snapshot: A shuru hota hai, B commit karta hai; A ko B ka row nahi dikhna.
    let a = db.begin();
    let mut b = db.begin();
    b.insert_row(&s, row(2000, &far)).unwrap();
    b.commit().unwrap();
    db.wait_ann_indexed(); // graph background mein banta hai
    assert_eq!(db.ann_len(index_id), Some(301));
    assert_ne!(
        ids(&a.vector_search_ann(&s, "emb", &far, 1, 64).unwrap()),
        vec![2000]
    );
    // Naya transaction dekhta hai.
    assert_eq!(
        ids(&db
            .begin()
            .vector_search_ann(&s, "emb", &far, 1, 64)
            .unwrap()),
        vec![2000]
    );

    // Own delete: apni hi transaction mein hataya hua nahi dikhna.
    let mut c = db.begin();
    assert!(c.delete_row(&s, &[Datum::Int(2000)]).unwrap());
    assert_ne!(
        ids(&c.vector_search_ann(&s, "emb", &far, 1, 64).unwrap()),
        vec![2000]
    );
    c.commit().unwrap();
    db.wait_ann_indexed();
    assert_ne!(
        ids(&db
            .begin()
            .vector_search_ann(&s, "emb", &far, 1, 64)
            .unwrap()),
        vec![2000]
    );
    assert_eq!(db.ann_len(index_id), Some(300));
}

#[test]
fn update_moves_vector_and_null_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let (s, vs) = fill(&db, 100, 11);
    let q = vs[5].clone();
    db.begin().vector_search_ann(&s, "emb", &q, 1, 64).unwrap();
    assert_eq!(
        ids(&db.begin().vector_search_ann(&s, "emb", &q, 1, 64).unwrap()),
        vec![5]
    );

    let mut tx = db.begin();
    tx.upsert_row(&s, row(5, &vec![50.0; usize::from(DIM)]))
        .unwrap();
    tx.upsert_row(&s, vec![Datum::Int(6), Datum::Null]).unwrap();
    tx.commit().unwrap();
    let tx = db.begin();
    let top: Vec<i64> = ids(&tx.vector_search_ann(&s, "emb", &q, 100, 200).unwrap());
    assert_ne!(top[0], 5);
    assert!(!top.contains(&6)); // null vector search se bahar
    assert!(top.contains(&5)); // door gaya, par hai
    assert_eq!(
        ids(&tx
            .vector_search_ann(&s, "emb", &vec![50.0; usize::from(DIM)], 1, 64)
            .unwrap()),
        vec![5]
    );
}

#[test]
fn bad_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let (s, _) = fill(&db, 10, 1);
    let tx = db.begin();
    assert!(tx.vector_search_ann(&s, "emb", &[0.0], 1, 8).is_err()); // dim
    assert!(tx.vector_search_ann(&s, "id", &[0.0], 1, 8).is_err()); // vector column nahi
    assert!(tx
        .vector_search_ann(&s, "emb", &[0.0; 8], 0, 8)
        .unwrap()
        .is_empty());
    assert_eq!(
        tx.vector_search_ann(&s, "emb", &[0.0; 8], 50, 8)
            .unwrap()
            .len(),
        10
    ); // k > n
}

#[test]
fn concurrent_writers_and_searchers_keep_graph_consistent() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let (s, _) = fill(&db, 200, 21);
    db.begin()
        .vector_search_ann(&s, "emb", &[0.0; 8], 1, 32)
        .unwrap(); // graph bana lo

    let handles: Vec<_> = (0..4i64)
        .map(|t| {
            let (db, s) = (Arc::clone(&db), s.clone());
            std::thread::spawn(move || {
                let mut rng = Lcg(1000 + t as u64);
                for step in 0..40i64 {
                    let id = (t * 7 + step * 13) % 200; // thread aapas mein tak-raate hain
                    let mut tx = db.begin();
                    let v = rng.vec(usize::from(DIM));
                    let r = tx.upsert_row(&s, row(id, &v));
                    if r.is_ok() && tx.commit().is_err() {
                        continue; // conflict: theek hai
                    }
                    // Beech mein search chalti rahe (panic/error nahi).
                    db.begin().vector_search_ann(&s, "emb", &v, 5, 32).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    // Ab: graph = storage. Har row apne vector se dhundhne par khud mile (distance 0).
    let tx = db.begin();
    let rows = tx.scan_rows(&s, None).unwrap();
    assert_eq!(rows.len(), 200);
    let mut found = 0;
    for r in &rows {
        let Datum::Vector(v) = &r[1] else { panic!() };
        let top = tx.vector_search_ann(&s, "emb", v, 1, 64).unwrap();
        if top[0].distance == 0.0 {
            found += 1;
        }
    }
    assert!(found >= 195, "{found}/200 rows self-retrieve hui");
    assert_eq!(db.ann_len(s.vector_cols[0].index_id), Some(200));
}

// 100k x 128d: storage mein insert, graph storage se build, recall@10 (ANN vs exact) aur latency.
// `clustered`: 100 kendron ke aaspaas (asli embeddings jaisa). Warna uniform-random: HNSW ka sabse mushkil data.
fn checkpoint(clustered: bool, ef: usize, min_recall: f64) {
    const N: i64 = 100_000;
    let d: u16 = 128;
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let mut tx = db.begin();
    let s = tx.create_table(schema(d)).unwrap();
    tx.commit().unwrap();
    let mut rng = Lcg(2024);
    let centers: Vec<Vec<f32>> = (0..100).map(|_| rng.vec(usize::from(d))).collect();
    let gen = move |rng: &mut Lcg| -> Vec<f32> {
        if clustered {
            let pick = rng.vec(1)[0].abs() * 1e6;
            let c = &centers[pick as usize % 100];
            c.iter()
                .zip(rng.vec(usize::from(d)))
                .map(|(x, n)| x + n * 0.1)
                .collect()
        } else {
            rng.vec(usize::from(d))
        }
    };
    let t0 = std::time::Instant::now();
    let all: Vec<i64> = (0..N).collect();
    for chunk in all.chunks(1000) {
        let mut tx = db.begin();
        for &i in chunk {
            tx.insert_row(&s, row(i, &gen(&mut rng))).unwrap();
        }
        tx.commit().unwrap();
    }
    println!(
        "[{}] insert {N} rows (storage only): {:?}",
        if clustered { "clustered" } else { "uniform" },
        t0.elapsed()
    );

    let q0 = gen(&mut rng);
    let t0 = std::time::Instant::now();
    db.begin()
        .vector_search_ann(&s, "emb", &q0, 10, ef)
        .unwrap(); // graph yahin bante hai
    println!("HNSW build from storage (first search): {:?}", t0.elapsed());

    let tx = db.begin();
    let (mut hit, mut ann_time, mut exact_time) =
        (0usize, std::time::Duration::ZERO, std::time::Duration::ZERO);
    const QUERIES: u32 = 20;
    for _ in 0..QUERIES {
        let q = gen(&mut rng);
        let t = std::time::Instant::now();
        let ann = tx.vector_search_ann(&s, "emb", &q, 10, ef).unwrap();
        ann_time += t.elapsed();
        let t = std::time::Instant::now();
        let exact = tx.vector_search(&s, "emb", &q, 10).unwrap();
        exact_time += t.elapsed();
        let e: HashSet<i64> = ids(&exact).into_iter().collect();
        hit += ids(&ann).iter().filter(|i| e.contains(i)).count();
    }
    let recall = hit as f64 / f64::from(QUERIES * 10);
    println!(
        "recall@10 (ef={ef}) = {recall:.3}; ANN avg = {:?}; exact avg = {:?}",
        ann_time / QUERIES,
        exact_time / QUERIES
    );
    assert!(recall > min_recall, "recall {recall} <= {min_recall}");
}

/// Plan ka checkpoint, realistic (clustered) data par: recall@10 > 0.9 at ef=64.
/// `cargo test -p wisedb-model --release --test ann -- --ignored --nocapture checkpoint_100k_clustered`
#[test]
#[ignore]
fn checkpoint_100k_clustered() {
    checkpoint(true, 64, 0.9);
}

/// Worst case: uniform-random 128d (koi cluster nahi). Ye **naap ka record** hai, dawa nahi: Day 19 par naap hua
/// ef=512 par recall ~0.82 (ef=64 par ~0.3), search ~12 ms. Guard sirf badi giravat pakadne ke liye (0.7).
#[test]
#[ignore]
fn checkpoint_100k_uniform_worst_case() {
    checkpoint(false, 512, 0.7);
}
