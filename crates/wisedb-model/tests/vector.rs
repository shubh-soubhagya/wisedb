//! Vector tests: distance functions, brute-force search vs naive model, txn visibility, restart.

use std::sync::Arc;

use proptest::prelude::*;
use wisedb_model::vector::{decode_vector, distance, encode_vector};
use wisedb_model::{
    Catalog, ColType, ColumnDef, DataModel, Datum, Metric, ModelError, ModelStore, TableSchema,
    VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn open(dir: &std::path::Path) -> Arc<TxnManager> {
    TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap()
}

fn items(metric: Metric) -> TableSchema {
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
                ty: ColType::Vector { dim: 3 },
                nullable: true,
            },
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: 1,
            dim: 3,
            metric,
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

fn row(id: i64, v: Option<[f32; 3]>) -> Vec<Datum> {
    vec![
        Datum::Int(id),
        v.map_or(Datum::Null, |v| Datum::Vector(v.to_vec())),
    ]
}

fn ids(hits: &[wisedb_model::VectorHit]) -> Vec<i64> {
    hits.iter()
        .map(|h| match h.pk[0] {
            Datum::Int(i) => i,
            _ => unreachable!(),
        })
        .collect()
}

#[test]
fn distance_basics() {
    let a = [1.0, 0.0, 0.0];
    assert_eq!(distance(Metric::L2, &a, &a), 0.0);
    assert!((distance(Metric::L2, &a, &[0.0, 3.0, 4.0]) - 5.099_02).abs() < 1e-4);
    assert!(distance(Metric::Cosine, &a, &[2.0, 0.0, 0.0]).abs() < 1e-6); // same direction
    assert!((distance(Metric::Cosine, &a, &[0.0, 1.0, 0.0]) - 1.0).abs() < 1e-6); // orthogonal
    assert!((distance(Metric::Cosine, &a, &[-1.0, 0.0, 0.0]) - 2.0).abs() < 1e-6); // opposite
    assert_eq!(distance(Metric::Cosine, &a, &[0.0; 3]), 1.0); // zero vector
    assert_eq!(distance(Metric::Dot, &a, &[2.0, 5.0, 0.0]), -2.0);
    // Bade dot product = nazdeek.
    assert!(
        distance(Metric::Dot, &a, &[9.0, 0.0, 0.0]) < distance(Metric::Dot, &a, &[1.0, 0.0, 0.0])
    );
}

#[test]
fn vector_bytes_roundtrip_and_reject_bad_length() {
    let v = vec![1.5f32, -2.0, 0.0];
    assert_eq!(decode_vector(&encode_vector(&v), 3).unwrap(), v);
    assert!(decode_vector(&[0u8; 11], 3).is_err());
    assert!(decode_vector(&[0u8; 12], 2).is_err());
}

#[test]
fn search_order_ties_k_edges_and_nulls() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, items(Metric::L2)).unwrap();
    assert_ne!(s.vector_cols[0].index_id, 0);
    ModelStore::insert_row(&mut tx, &s, row(1, Some([0.0, 0.0, 0.0]))).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(2, Some([1.0, 0.0, 0.0]))).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(3, Some([0.0, 1.0, 0.0]))).unwrap(); // id 2 se tie
    ModelStore::insert_row(&mut tx, &s, row(4, Some([5.0, 5.0, 5.0]))).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(5, None)).unwrap(); // null skip
    tx.commit().unwrap();

    let tx = m.begin();
    let q = [0.0, 0.0, 0.0];
    assert_eq!(
        ids(&ModelStore::vector_search(&tx, &s, "emb", &q, 3).unwrap()),
        vec![1, 2, 3]
    ); // tie: pk order
    assert_eq!(
        ids(&ModelStore::vector_search(&tx, &s, "emb", &q, 100).unwrap()),
        vec![1, 2, 3, 4]
    );
    assert!(ModelStore::vector_search(&tx, &s, "emb", &q, 0)
        .unwrap()
        .is_empty());
    assert!(ModelStore::vector_search(&tx, &s, "emb", &[0.0; 2], 1).is_err()); // dim
    assert!(ModelStore::vector_search(&tx, &s, "emb", &[f32::NAN, 0.0, 0.0], 1).is_err());
    assert!(matches!(
        ModelStore::vector_search(&tx, &s, "id", &q, 1),
        Err(ModelError::NotFound(_))
    ));
}

#[test]
fn bad_vectors_are_rejected_on_write() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, items(Metric::Cosine)).unwrap();
    assert!(ModelStore::insert_row(&mut tx, &s, row(1, Some([f32::NAN, 0.0, 0.0]))).is_err());
    assert!(ModelStore::insert_row(&mut tx, &s, row(1, Some([f32::INFINITY, 0.0, 0.0]))).is_err());
    let wrong_dim = vec![Datum::Int(1), Datum::Vector(vec![1.0])];
    assert!(ModelStore::insert_row(&mut tx, &s, wrong_dim).is_err());
}

#[test]
fn update_delete_rollback_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let s;
    {
        let m = open(dir.path());
        let mut tx = m.begin();
        s = Catalog::create_table(&mut tx, items(Metric::L2)).unwrap();
        ModelStore::insert_row(&mut tx, &s, row(1, Some([0.0, 0.0, 0.0]))).unwrap();
        ModelStore::insert_row(&mut tx, &s, row(2, Some([1.0, 1.0, 1.0]))).unwrap();
        tx.commit().unwrap();

        let mut tx = m.begin();
        ModelStore::upsert_row(&mut tx, &s, row(1, Some([9.0, 9.0, 9.0]))).unwrap(); // door gaya
                                                                                     // Apni uncommitted likhi hui bhi search mein.
        assert_eq!(
            ids(&ModelStore::vector_search(&tx, &s, "emb", &[0.0; 3], 2).unwrap()),
            vec![2, 1]
        );
        tx.commit().unwrap();

        let mut tx = m.begin();
        ModelStore::upsert_row(&mut tx, &s, row(2, None)).unwrap(); // vector Null: search se bahar
        tx.commit().unwrap();

        let mut tx = m.begin();
        ModelStore::delete_row(&mut tx, &s, &[Datum::Int(1)]).unwrap();
        tx.rollback();
    }
    let m = open(dir.path());
    let tx = m.begin();
    let s = Catalog::get_table(&tx, "items").unwrap().unwrap();
    assert_eq!(
        ids(&ModelStore::vector_search(&tx, &s, "emb", &[0.0; 3], 5).unwrap()),
        vec![1]
    );
}

fn small() -> impl Strategy<Value = f32> {
    (-4i32..5).prop_map(|x| x as f32) // chhoti integers: ties aur exact arithmetic
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    // Search = naive "sab ka distance nikalo, (distance, pk) se sort, pehle k".
    #[test]
    fn search_matches_naive_sort(
        vecs in proptest::collection::vec(proptest::option::of([small(), small(), small()]), 0..25),
        q in [small(), small(), small()],
        k in 0usize..30,
        metric in prop_oneof![Just(Metric::L2), Just(Metric::Cosine), Just(Metric::Dot)],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let m = open(dir.path());
        let mut tx = m.begin();
        let s = Catalog::create_table(&mut tx, items(metric)).unwrap();
        for (i, v) in vecs.iter().enumerate() {
            ModelStore::insert_row(&mut tx, &s, row(i as i64, *v)).unwrap();
        }
        tx.commit().unwrap();
        let tx = m.begin();
        let got = ModelStore::vector_search(&tx, &s, "emb", &q, k).unwrap();

        let mut naive: Vec<(f32, i64)> = vecs.iter().enumerate()
            .filter_map(|(i, v)| v.map(|v| (distance(metric, &q, &v), i as i64))).collect();
        naive.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        naive.truncate(k);
        let want: Vec<i64> = naive.iter().map(|(_, i)| *i).collect();
        prop_assert_eq!(ids(&got), want);
        for (h, (d, _)) in got.iter().zip(&naive) { prop_assert_eq!(h.distance, *d); }
    }
}

/// Brute-force ki raftaar naapne ke liye (HNSW ki zaroorat samajhne ko): `cargo test -p wisedb-model --release --test vector -- --ignored --nocapture`.
#[test]
#[ignore]
fn brute_force_speed() {
    const DIM: u16 = 128;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut schema = items(Metric::Cosine);
    schema.columns[1].ty = ColType::Vector { dim: DIM };
    schema.vector_cols[0].dim = DIM;
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, schema).unwrap();
    tx.commit().unwrap();
    let mut seed = 12345u64;
    let mut rnd = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 40) as f32 / 16_777_216.0) - 0.5
    };
    for chunk in 0..10 {
        let mut tx = m.begin();
        for i in 0..1000 {
            let v: Vec<f32> = (0..DIM).map(|_| rnd()).collect();
            ModelStore::insert_row(
                &mut tx,
                &s,
                vec![Datum::Int(chunk * 1000 + i), Datum::Vector(v)],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let q: Vec<f32> = (0..DIM).map(|_| rnd()).collect();
    let tx = m.begin();
    let t0 = std::time::Instant::now();
    let hits = ModelStore::vector_search(&tx, &s, "emb", &q, 10).unwrap();
    println!("10k x {DIM}d brute-force top-10: {:?}", t0.elapsed());
    assert_eq!(hits.len(), 10);
}
