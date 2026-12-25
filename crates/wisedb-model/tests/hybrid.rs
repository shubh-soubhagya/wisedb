//! Hybrid query (filter + vector): dono strategies, ek snapshot par, naive filtered brute-force se compare.

use std::collections::HashSet;
use std::sync::Arc;

use wisedb_model::vector::distance;
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Filter, HybridOptions, HybridStrategy, Metric, ModelDb,
    TableSchema, VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const D: usize = 16;

fn open(dir: &std::path::Path) -> Arc<ModelDb> {
    ModelDb::new(TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap())
}

fn docs_schema() -> TableSchema {
    TableSchema {
        durability: None,
        id: 0,
        name: "docs".into(),
        model: DataModel::Relational,
        columns: vec![
            ColumnDef {
                name: "id".into(),
                ty: ColType::Int,
                nullable: false,
            },
            ColumnDef {
                name: "category".into(),
                ty: ColType::Text,
                nullable: false,
            },
            ColumnDef {
                name: "emb".into(),
                ty: ColType::Vector { dim: D as u16 },
                nullable: true,
            },
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: 2,
            dim: D as u16,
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
    fn vec(&mut self) -> Vec<f32> {
        (0..D)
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

fn t(s: &str) -> Datum {
    Datum::Text(s.into())
}

fn row(id: i64, cat: &str, v: &[f32]) -> Vec<Datum> {
    vec![Datum::Int(id), t(cat), Datum::Vector(v.to_vec())]
}

// Category: 1% rare, 9% mid, 40% big, 50% huge.
fn category(i: i64) -> &'static str {
    match i % 100 {
        0 => "rare",
        1..=9 => "mid",
        10..=49 => "big",
        _ => "huge",
    }
}

fn setup(n: i64) -> (tempfile::TempDir, Arc<ModelDb>, TableSchema) {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let mut tx = db.begin();
    tx.create_table(docs_schema()).unwrap();
    let s = tx.create_index("docs", "by_cat", "category").unwrap();
    tx.commit().unwrap();
    let mut rng = Lcg(5);
    let all: Vec<i64> = (0..n).collect();
    for chunk in all.chunks(500) {
        let mut tx = db.begin();
        for &i in chunk {
            tx.insert_row(&s, row(i, category(i), &rng.vec())).unwrap();
        }
        tx.commit().unwrap();
    }
    (dir, db, s)
}

fn eq(cat: &str) -> Filter {
    Filter::IndexEq {
        index: "by_cat".into(),
        value: t(cat),
    }
}

fn ids(r: &wisedb_model::HybridResult) -> Vec<i64> {
    r.hits
        .iter()
        .map(|h| match h.row[0] {
            Datum::Int(i) => i,
            _ => unreachable!(),
        })
        .collect()
}

// Seedha brute-force: rows scan, filter, distance, sort, top-k.
fn naive(
    tx: &wisedb_model::ModelTxn,
    s: &TableSchema,
    q: &[f32],
    k: usize,
    cat: Option<&str>,
) -> Vec<i64> {
    let mut v: Vec<(f32, i64)> = tx
        .scan_rows(s, None)
        .unwrap()
        .into_iter()
        .filter(|r| cat.is_none_or(|c| r[1] == t(c)))
        .filter_map(|r| match (&r[0], &r[2]) {
            (Datum::Int(i), Datum::Vector(e)) => Some((distance(Metric::L2, q, e), *i)),
            _ => None,
        })
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    v.truncate(k);
    v.into_iter().map(|(_, i)| i).collect()
}

fn opts(strategy: HybridStrategy, ef: usize) -> HybridOptions {
    HybridOptions {
        ef,
        prefilter_threshold: 100,
        strategy,
    }
}

#[test]
fn prefilter_is_exact_and_needs_no_graph() {
    let (_d, db, s) = setup(3000);
    let tx = db.begin();
    let q = Lcg(99).vec();
    for cat in ["rare", "mid", "big", "huge"] {
        let r = tx
            .hybrid_search(
                &s,
                "emb",
                &q,
                10,
                &eq(cat),
                &opts(HybridStrategy::PreFilter, 64),
            )
            .unwrap();
        assert_eq!(r.strategy, HybridStrategy::PreFilter);
        assert_eq!(ids(&r), naive(&tx, &s, &q, 10, Some(cat)), "{cat}");
        assert!(r.hits.iter().all(|h| h.row[1] == t(cat)));
    }
    // Pre-filter ne graph banaya hi nahi.
    assert!(db.ann_len(s.vector_cols[0].index_id).is_none());
}

#[test]
fn filtered_ann_respects_filter_and_has_high_recall_across_selectivity() {
    let (_d, db, s) = setup(3000);
    let tx = db.begin();
    let mut rng = Lcg(123);
    for cat in ["rare", "mid", "big", "huge"] {
        let (mut hit, mut total) = (0, 0);
        for _ in 0..10 {
            let q = rng.vec();
            let r = tx
                .hybrid_search(
                    &s,
                    "emb",
                    &q,
                    10,
                    &eq(cat),
                    &opts(HybridStrategy::FilteredAnn, 128),
                )
                .unwrap();
            assert_eq!(r.strategy, HybridStrategy::FilteredAnn);
            assert!(
                r.hits.iter().all(|h| h.row[1] == t(cat)),
                "filter toota {cat}"
            );
            let want: HashSet<i64> = naive(&tx, &s, &q, 10, Some(cat)).into_iter().collect();
            assert_eq!(r.hits.len(), want.len().min(10));
            hit += ids(&r).iter().filter(|i| want.contains(i)).count();
            total += want.len();
        }
        let recall = hit as f64 / total as f64;
        println!("{cat}: recall {recall:.3}");
        assert!(recall >= 0.9, "{cat}: recall {recall}");
    }
}

#[test]
fn ef_doubles_until_k_results_are_found() {
    let (_d, db, s) = setup(3000);
    let tx = db.begin();
    let q = Lcg(7).vec();
    // ef=1 se shuru, filter 1% (30 rows): phir bhi k=10 milne chahiye.
    let r = tx
        .hybrid_search(
            &s,
            "emb",
            &q,
            10,
            &eq("rare"),
            &opts(HybridStrategy::FilteredAnn, 1),
        )
        .unwrap();
    assert_eq!(r.hits.len(), 10);
    // k matching se bada: sirf matching hi.
    let r = tx
        .hybrid_search(
            &s,
            "emb",
            &q,
            100,
            &eq("rare"),
            &opts(HybridStrategy::FilteredAnn, 8),
        )
        .unwrap();
    assert_eq!(r.hits.len(), 30);
}

#[test]
fn auto_picks_strategy_by_matching_count() {
    let (_d, db, s) = setup(3000);
    let tx = db.begin();
    let q = Lcg(1).vec();
    let o = HybridOptions {
        ef: 64,
        prefilter_threshold: 100,
        strategy: HybridStrategy::Auto,
    };
    let rare = tx.hybrid_search(&s, "emb", &q, 5, &eq("rare"), &o).unwrap(); // 30 <= 100
    assert_eq!(
        (rare.strategy, rare.matched),
        (HybridStrategy::PreFilter, Some(30))
    );
    let big = tx.hybrid_search(&s, "emb", &q, 5, &eq("big"), &o).unwrap(); // 1200 > 100
    assert_eq!(
        (big.strategy, big.matched),
        (HybridStrategy::FilteredAnn, Some(1200))
    );
    let none = tx
        .hybrid_search(&s, "emb", &q, 5, &Filter::None, &o)
        .unwrap();
    assert_eq!(
        (none.strategy, none.matched),
        (HybridStrategy::FilteredAnn, None)
    );
}

#[test]
fn no_filter_and_pk_filter() {
    let (_d, db, s) = setup(1000);
    let tx = db.begin();
    let q = Lcg(3).vec();
    let o = opts(HybridStrategy::Auto, 128);
    let all = tx
        .hybrid_search(&s, "emb", &q, 10, &Filter::None, &o)
        .unwrap();
    let want: HashSet<i64> = naive(&tx, &s, &q, 10, None).into_iter().collect();
    assert!(ids(&all).iter().filter(|i| want.contains(i)).count() >= 9);
    // PkIn: duplicates, maujood nahi wale pk samet.
    let pks: Vec<Vec<Datum>> = [3, 3, 5, 7, 99_999]
        .iter()
        .map(|i| vec![Datum::Int(*i)])
        .collect();
    let r = tx
        .hybrid_search(&s, "emb", &q, 10, &Filter::PkIn(pks), &o)
        .unwrap();
    assert_eq!(r.matched, Some(4));
    let got: HashSet<i64> = ids(&r).into_iter().collect();
    assert_eq!(got, HashSet::from([3, 5, 7]));
}

#[test]
fn edge_cases_and_errors() {
    let (_d, db, s) = setup(500);
    let tx = db.begin();
    let q = Lcg(2).vec();
    let o = HybridOptions::default();
    assert!(tx
        .hybrid_search(&s, "emb", &q, 0, &eq("rare"), &o)
        .unwrap()
        .hits
        .is_empty());
    assert!(tx
        .hybrid_search(&s, "emb", &q, 5, &eq("nonexistent"), &o)
        .unwrap()
        .hits
        .is_empty());
    assert!(tx
        .hybrid_search(&s, "emb", &q, 5, &Filter::PkIn(vec![]), &o)
        .unwrap()
        .hits
        .is_empty());
    let bad_idx = Filter::IndexEq {
        index: "nope".into(),
        value: t("x"),
    };
    assert!(tx.hybrid_search(&s, "emb", &q, 5, &bad_idx, &o).is_err());
    let bad_val = Filter::IndexEq {
        index: "by_cat".into(),
        value: Datum::Int(1),
    };
    assert!(tx.hybrid_search(&s, "emb", &q, 5, &bad_val, &o).is_err());
    assert!(tx
        .hybrid_search(&s, "emb", &q[..3], 5, &Filter::None, &o)
        .is_err());
    assert!(tx
        .hybrid_search(&s, "category", &q, 5, &Filter::None, &o)
        .is_err());
}

#[test]
fn same_snapshot_own_writes_updates_rollback() {
    let (_d, db, s) = setup(1000);
    let q = vec![9.0f32; D]; // sabse door: koi existing row isse nazdeek nahi
    let o = |st| opts(st, 64);
    for st in [HybridStrategy::PreFilter, HybridStrategy::FilteredAnn] {
        // Graph bana lo (FilteredAnn ke liye) taaki commit-ke-baad apply bhi parkha jaye.
        db.begin()
            .hybrid_search(
                &s,
                "emb",
                &q,
                1,
                &eq("rare"),
                &o(HybridStrategy::FilteredAnn),
            )
            .unwrap();
        let id = if st == HybridStrategy::PreFilter {
            50_000
        } else {
            60_000
        };

        // Apni uncommitted insert filter + vector dono maanti hai: sabse upar.
        let mut tx = db.begin();
        tx.insert_row(&s, row(id, "rare", &q)).unwrap();
        assert_eq!(
            ids(&tx
                .hybrid_search(&s, "emb", &q, 1, &eq("rare"), &o(st))
                .unwrap()),
            vec![id]
        );
        // Filter na maane to nahi aati.
        assert_ne!(
            ids(&tx
                .hybrid_search(&s, "emb", &q, 1, &eq("huge"), &o(st))
                .unwrap()),
            vec![id]
        );
        tx.rollback();
        assert_ne!(
            ids(&db
                .begin()
                .hybrid_search(&s, "emb", &q, 1, &eq("rare"), &o(st))
                .unwrap()),
            vec![id]
        );

        // Snapshot: A shuru, B commit; A ko nahi dikhna.
        let a = db.begin();
        let mut b = db.begin();
        b.insert_row(&s, row(id, "rare", &q)).unwrap();
        b.commit().unwrap();
        assert_ne!(
            ids(&a
                .hybrid_search(&s, "emb", &q, 1, &eq("rare"), &o(st))
                .unwrap()),
            vec![id]
        );
        assert_eq!(
            ids(&db
                .begin()
                .hybrid_search(&s, "emb", &q, 1, &eq("rare"), &o(st))
                .unwrap()),
            vec![id]
        );

        // Category badlo: row "rare" se "huge" mein jaati hai (index sahi update hona chahiye).
        let mut c = db.begin();
        c.upsert_row(&s, row(id, "huge", &q)).unwrap();
        c.commit().unwrap();
        let tx = db.begin();
        assert_ne!(
            ids(&tx
                .hybrid_search(&s, "emb", &q, 1, &eq("rare"), &o(st))
                .unwrap()),
            vec![id]
        );
        assert_eq!(
            ids(&tx
                .hybrid_search(&s, "emb", &q, 1, &eq("huge"), &o(st))
                .unwrap()),
            vec![id]
        );

        // Delete.
        let mut d = db.begin();
        assert!(d.delete_row(&s, &[Datum::Int(id)]).unwrap());
        d.commit().unwrap();
        assert_ne!(
            ids(&db
                .begin()
                .hybrid_search(&s, "emb", &q, 1, &eq("huge"), &o(st))
                .unwrap()),
            vec![id]
        );
    }
}

/// Selectivity ke hisaab se latency: PreFilter vs FilteredAnn. `cargo test -p wisedb-model --release --test hybrid -- --ignored --nocapture`
#[test]
#[ignore]
fn latency_by_selectivity() {
    let (_d, db, s) = setup(30_000);
    let tx = db.begin();
    let q = Lcg(42).vec();
    tx.hybrid_search(&s, "emb", &q, 10, &Filter::None, &HybridOptions::default())
        .unwrap(); // graph build
    for cat in ["rare", "mid", "big", "huge"] {
        for st in [HybridStrategy::PreFilter, HybridStrategy::FilteredAnn] {
            let mut hit = 0;
            for i in 0..20 {
                let q = Lcg(1000 + i).vec();
                let r = tx
                    .hybrid_search(&s, "emb", &q, 10, &eq(cat), &opts(st, 64))
                    .unwrap();
                let want: HashSet<i64> = naive(&tx, &s, &q, 10, Some(cat)).into_iter().collect();
                hit += ids(&r).iter().filter(|i| want.contains(i)).count();
            }
            // Recall upar (naive ke saath); latency alag loop mein, naive ke bina.
            let t1 = std::time::Instant::now();
            for i in 0..50 {
                let q = Lcg(5000 + i).vec();
                tx.hybrid_search(&s, "emb", &q, 10, &eq(cat), &opts(st, 64))
                    .unwrap();
            }
            println!(
                "{cat:5} {st:?}: recall {:.3}, avg {:?}",
                hit as f64 / 200.0,
                t1.elapsed() / 50
            );
        }
    }
}
