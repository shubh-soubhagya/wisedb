//! Row lock + secondary index: locked row ki value lock ke waqt ki hoti hai, jabki index entries snapshot ki. Index se
//! query ko locked rows unki **abhi ki** value se dekhni chahiye, warna plain scan aur index alag jawab dete.

use std::sync::Arc;

use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, KeyRange, ModelDb, ModelTxn, TableSchema,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn setup(dir: &std::path::Path) -> (Arc<ModelDb>, TableSchema) {
    let db = ModelDb::new(TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap());
    let col = |name: &str| ColumnDef {
        name: name.into(),
        ty: ColType::Int,
        nullable: false,
    };
    let mut t = db.begin();
    t.create_table_with(
        TableSchema {
            durability: None,
            id: 0,
            name: "events".into(),
            model: DataModel::Relational,
            columns: vec![col("id"), col("a")],
            primary_key: vec![0],
            partition_key: vec![],
            clustering_key: vec![],
            vector_cols: vec![],
            indexes: vec![],
            clustering_desc: vec![],
            conflict_mode: Default::default(),
            default_ttl_secs: None,
            inverted: vec![],
        },
        None,
    )
    .unwrap();
    t.create_index("events", "by_a", "a").unwrap();
    t.commit().unwrap();
    let mut t = db.begin();
    let schema = t.get_table("events").unwrap().unwrap();
    for (id, a) in [(1, 10), (2, 10), (3, 30), (4, 40)] {
        t.insert_row(&schema, row(id, a)).unwrap();
    }
    t.commit().unwrap();
    (db, schema)
}

fn row(id: i64, a: i64) -> Vec<Datum> {
    vec![Datum::Int(id), Datum::Int(a)]
}

fn find(t: &ModelTxn, schema: &TableSchema, a: i64) -> Vec<Vec<Datum>> {
    t.find_by_index(schema, "by_a", &Datum::Int(a)).unwrap()
}

// Snapshot ke baad row 1 badli (10 -> 30) aur row 2 hati; phir dono lock ki.
#[test]
fn locked_rows_are_found_by_their_current_value() {
    let dir = tempfile::tempdir().unwrap();
    let (db, schema) = setup(dir.path());
    let mut holder = db.begin();
    let mut other = db.begin();
    other.upsert_row(&schema, row(1, 30)).unwrap();
    other.delete_row(&schema, &[Datum::Int(2)]).unwrap();
    other.commit().unwrap();
    // Lock se pehle: snapshot hi dikhta hai.
    assert_eq!(find(&holder, &schema, 10), vec![row(1, 10), row(2, 10)]);

    assert_eq!(
        holder.lock_row(&schema, &[Datum::Int(1)]).unwrap(),
        Some(row(1, 30))
    );
    assert_eq!(holder.lock_row(&schema, &[Datum::Int(2)]).unwrap(), None);

    // Purani value par ab kuch nahi, nayi value par row 1 (row 3 ke saath, key order mein).
    assert_eq!(find(&holder, &schema, 10), Vec::<Vec<Datum>>::new());
    assert_eq!(find(&holder, &schema, 30), vec![row(1, 30), row(3, 30)]);

    // Lazy range scan: poora index order, aur cursor se aage.
    let all = KeyRange::default();
    let scan: Vec<_> = holder
        .scan_index_range_iter(&schema, "by_a", &all, None)
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let rows: Vec<_> = scan.iter().map(|(_, r)| r.clone()).collect();
    assert_eq!(rows, vec![row(1, 30), row(3, 30), row(4, 40)]);
    let rest: Vec<_> = holder
        .scan_index_range_iter(&schema, "by_a", &all, Some(&scan[0].0))
        .unwrap()
        .map(|r| r.unwrap().1)
        .collect();
    assert_eq!(rest, vec![row(3, 30), row(4, 40)]);

    // Apni likhi value bhi.
    holder.upsert_row(&schema, row(1, 40)).unwrap();
    assert_eq!(find(&holder, &schema, 30), vec![row(3, 30)]);
    assert_eq!(find(&holder, &schema, 40), vec![row(1, 40), row(4, 40)]);
}
