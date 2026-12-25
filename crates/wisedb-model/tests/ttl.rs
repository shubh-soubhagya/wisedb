//! Day 51: TTL model layer par. Ghadi nakli hai (sleep nahi): expired row har raaste se gayab honi chahiye.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Filter, HybridOptions, Metric, ModelDb, Probe,
    TableSchema, VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    db: Arc<ModelDb>,
    clock: Arc<AtomicU64>,
}

impl Env {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let db =
            ModelDb::new(TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap());
        let clock = Arc::new(AtomicU64::new(1000));
        let c = Arc::clone(&clock);
        db.manager()
            .engine()
            .set_clock(Arc::new(move || c.load(Ordering::SeqCst)));
        Self {
            _dir: dir,
            db,
            clock,
        }
    }

    fn at(&self, secs: u64) {
        self.clock.store(secs, Ordering::SeqCst);
    }
}

fn col(name: &str, ty: ColType) -> ColumnDef {
    ColumnDef {
        name: name.into(),
        ty,
        // Key columns (`id`, `p`) null nahi ho sakte.
        nullable: !matches!(name, "id" | "p"),
    }
}

fn schema(name: &str, model: DataModel, columns: Vec<ColumnDef>) -> TableSchema {
    TableSchema {
        durability: None,
        id: 0,
        name: name.into(),
        model,
        columns,
        primary_key: if model == DataModel::Relational {
            vec![0]
        } else {
            vec![]
        },
        partition_key: if model == DataModel::WideColumn {
            vec![0]
        } else {
            vec![]
        },
        clustering_key: vec![],
        vector_cols: vec![],
        indexes: vec![],
        inverted: vec![],
        clustering_desc: vec![],
        conflict_mode: Default::default(),
        default_ttl_secs: None,
    }
}

fn items(default_ttl: Option<u64>) -> TableSchema {
    let mut s = schema(
        "items",
        DataModel::Relational,
        vec![
            col("id", ColType::Int),
            col("tag", ColType::Text),
            col("meta", ColType::Json),
            col("emb", ColType::Vector { dim: 2 }),
        ],
    );
    s.vector_cols = vec![VectorColDef {
        col: 3,
        dim: 2,
        metric: Metric::L2,
        index_id: 0,
        hnsw: None,
    }];
    s.default_ttl_secs = default_ttl;
    s
}

fn row(id: i64, tag: &str) -> Vec<Datum> {
    vec![
        Datum::Int(id),
        Datum::Text(tag.into()),
        Datum::Json(json!({ "k": tag })),
        Datum::Vector(vec![id as f32, 0.0]),
    ]
}

// Table + secondary (`by_tag`), unique-jaisa nahi; inverted (`meta`) aur HNSW (`emb`) index.
fn setup(env: &Env, default_ttl: Option<u64>) -> TableSchema {
    let mut tx = env.db.begin();
    tx.create_table(items(default_ttl)).unwrap();
    tx.create_index("items", "by_tag", "tag").unwrap();
    tx.create_inverted_index("items", Some("meta"), None)
        .unwrap();
    let s = tx.enable_ann("items", "emb", Default::default()).unwrap();
    tx.commit().unwrap();
    s
}

fn id_of(row: &[Datum]) -> i64 {
    match row[0] {
        Datum::Int(i) => i,
        _ => unreachable!(),
    }
}

// Har raaste se dikhne wale ids: scan, index, vector (exact + ANN), hybrid.
fn every_path(tx: &wisedb_model::ModelTxn, s: &TableSchema, tag: &str) -> Vec<Vec<i64>> {
    let q = [0.0f32, 0.0];
    let scan = tx.scan_rows(s, None).unwrap();
    let index = tx
        .find_by_index(s, "by_tag", &Datum::Text(tag.into()))
        .unwrap();
    let pk = |p: &[Datum]| id_of(p);
    let exact = tx.vector_search(s, "emb", &q, 10).unwrap();
    let ann = tx.vector_search_ann(s, "emb", &q, 10, 16).unwrap();
    let hybrid = tx
        .hybrid_search(s, "emb", &q, 10, &Filter::None, &HybridOptions::default())
        .unwrap();
    vec![
        scan.iter().map(|r| id_of(r)).collect(),
        index.iter().map(|r| id_of(r)).collect(),
        exact.iter().map(|h| pk(&h.pk)).collect(),
        ann.iter().map(|h| pk(&h.pk)).collect(),
        hybrid.hits.iter().map(|h| id_of(&h.row)).collect(),
    ]
}

#[test]
fn expired_row_disappears_from_every_read_path_but_old_snapshot_keeps_it() {
    let env = Env::new();
    let s = setup(&env, None);
    let mut tx = env.db.begin();
    tx.insert_row_with_ttl(&s, row(1, "a"), Some(10)).unwrap();
    tx.insert_row(&s, row(2, "a")).unwrap();
    tx.commit().unwrap();

    env.at(1009);
    let old = env.db.begin();
    for ids in every_path(&old, &s, "a") {
        assert_eq!(ids, [1, 2]);
    }
    env.at(1010);
    let new = env.db.begin();
    for ids in every_path(&new, &s, "a") {
        assert_eq!(ids, [2]);
    }
    assert!(new.get_row(&s, &[Datum::Int(1)]).unwrap().is_none());
    let key = [wisedb_model::PathSeg::Key("k".into())];
    let term = s.inverted[0].term(&key, false, &Datum::Text("a".into()));
    let probe = Probe::Term(term.unwrap());
    let found: Vec<i64> = new
        .scan_inverted_iter(&s, &probe, None)
        .unwrap()
        .map(|r| id_of(&r.unwrap().1))
        .collect();
    assert_eq!(found, [2]);
    // Pehle shuru hua snapshot apne "abhi" par chalta hai.
    for ids in every_path(&old, &s, "a") {
        assert_eq!(ids, [1, 2]);
    }
    // Expired pk dobara insert ho sakti hai.
    let mut tx = env.db.begin();
    tx.insert_row(&s, row(1, "a")).unwrap();
    tx.commit().unwrap();
}

#[test]
fn table_default_applies_insert_ttl_overrides_and_updates_keep_expiry() {
    let env = Env::new();
    let s = setup(&env, Some(100));
    let mut tx = env.db.begin();
    tx.insert_row(&s, row(1, "a")).unwrap();
    tx.insert_row_with_ttl(&s, row(2, "a"), Some(500)).unwrap();
    tx.commit().unwrap();
    // Row 1 ko beech mein badlo: expiry wahi (1100) rehni chahiye, nayi entry ki bhi.
    env.at(1050);
    let mut tx = env.db.begin();
    tx.upsert_row(&s, row(1, "b")).unwrap();
    tx.commit().unwrap();
    env.at(1099);
    assert_eq!(every_path(&env.db.begin(), &s, "b")[1], [1]);
    env.at(1100);
    let now = env.db.begin();
    assert!(every_path(&now, &s, "b")[1].is_empty());
    assert_eq!(every_path(&now, &s, "a")[0], [2]);
    env.at(1500);
    assert!(env.db.begin().scan_rows(&s, None).unwrap().is_empty());
}

#[test]
fn index_created_later_inherits_row_expiry() {
    let env = Env::new();
    let mut tx = env.db.begin();
    let s = tx.create_table(items(None)).unwrap();
    tx.insert_row_with_ttl(&s, row(1, "a"), Some(10)).unwrap();
    tx.commit().unwrap();
    let mut tx = env.db.begin();
    let s = tx.create_index("items", "by_tag", "tag").unwrap();
    tx.commit().unwrap();
    let count = |env: &Env| {
        let tx = env.db.begin();
        wisedb_model::ModelStore::index_entry_count(tx.raw(), &s, "by_tag").unwrap()
    };
    assert_eq!(count(&env), 1);
    env.at(1010);
    assert_eq!(count(&env), 0);
}

#[test]
fn wide_cells_and_documents_expire() {
    let env = Env::new();
    let mut tx = env.db.begin();
    let w = tx
        .create_table(schema(
            "w",
            DataModel::WideColumn,
            vec![
                col("p", ColType::Int),
                col("a", ColType::Int),
                col("b", ColType::Int),
            ],
        ))
        .unwrap();
    let d = tx
        .create_table(schema("d", DataModel::Document, vec![]))
        .unwrap();
    tx.put_cells_with_ttl(&w, &[Datum::Int(1)], &[], &[("a", Datum::Int(1))], Some(10))
        .unwrap();
    tx.put_cells(&w, &[Datum::Int(1)], &[], &[("b", Datum::Int(2))])
        .unwrap();
    tx.put_doc_with_ttl(&d, &Datum::Int(1), &json!({"x": 1}), Some(10))
        .unwrap();
    tx.commit().unwrap();
    env.at(1010);
    let tx = env.db.begin();
    assert_eq!(
        tx.get_cells(&w, &[Datum::Int(1)], &[]).unwrap(),
        vec![("b".to_string(), Datum::Int(2))]
    );
    assert!(tx.get_doc(&d, &Datum::Int(1)).unwrap().is_none());
    assert!(tx.scan_docs(&d, None).unwrap().is_empty());
}

#[test]
fn dump_and_restore_keep_the_expiry() {
    let env = Env::new();
    let s = setup(&env, None);
    let mut tx = env.db.begin();
    tx.insert_row_with_ttl(&s, row(1, "a"), Some(10)).unwrap();
    tx.commit().unwrap();
    let (dumped, _) = env.db.dump_data_at(b"none", 1000).unwrap();
    let entries: Vec<_> = dumped
        .iter()
        .map(|(k, v, _)| (k.clone(), v.clone()))
        .collect();
    let expiries = dumped
        .iter()
        .filter(|e| e.2 > 0)
        .map(|e| (e.0.clone(), e.2))
        .collect();
    let other = Env::new();
    other
        .db
        .restore_data_expiring(&entries, &expiries, &[])
        .unwrap();
    let s = other.db.begin().get_table("items").unwrap().unwrap();
    assert_eq!(other.db.begin().scan_rows(&s, None).unwrap().len(), 1);
    other.at(1010);
    assert!(other.db.begin().scan_rows(&s, None).unwrap().is_empty());
}

#[test]
fn schema_written_before_ttl_still_decodes() {
    let new = serde_json::to_value(items(None)).unwrap();
    // `None` likha hi nahi jaata, to purane bytes aur naye bytes ek jaise.
    assert!(new.get("default_ttl_secs").is_none());
    let old: TableSchema = serde_json::from_value(new).unwrap();
    assert_eq!(old.default_ttl_secs, None);
}

// Graph mein query ke paas sab expired vectors hon, tab bhi ANN / hybrid ko door wale zinda vectors milne chahiye.
#[test]
fn ann_and_hybrid_look_past_expired_vectors() {
    let env = Env::new();
    let s = setup(&env, None);
    let mut tx = env.db.begin();
    for id in 1..=40 {
        tx.insert_row_with_ttl(&s, row(id, "a"), Some(10)).unwrap();
    }
    for id in 100..=101 {
        tx.insert_row(&s, row(id, "a")).unwrap();
    }
    tx.commit().unwrap();
    env.db.wait_ann_indexed();
    // Graph abhi bana do (saari 42 rows zinda hain).
    let q = [0.0f32, 0.0];
    env.db
        .begin()
        .vector_search_ann(&s, "emb", &q, 1, 4)
        .unwrap();
    env.db.wait_ann_indexed();
    env.at(1010);
    let tx = env.db.begin();
    let ann: Vec<i64> = tx
        .vector_search_ann(&s, "emb", &q, 2, 2)
        .unwrap()
        .iter()
        .map(|h| id_of(&h.pk))
        .collect();
    assert_eq!(ann, [100, 101]);
    let hybrid = tx
        .hybrid_search(&s, "emb", &q, 2, &Filter::None, &HybridOptions::default())
        .unwrap();
    let hybrid: Vec<i64> = hybrid.hits.iter().map(|h| id_of(&h.row)).collect();
    assert_eq!(hybrid, [100, 101]);
}
