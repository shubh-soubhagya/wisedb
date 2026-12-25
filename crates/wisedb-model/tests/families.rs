//! Table -> column family (Day 49-50): create, index, restart, snapshot restore, drop aur haari hui transaction.

use std::sync::Arc;

use wisedb_model::{
    ColType, ColumnDef, CompactionStrategy, DataModel, Datum, FamilyStats, ModelDb, TableSchema,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn open(dir: &std::path::Path) -> Arc<ModelDb> {
    ModelDb::new(TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap())
}

fn table(name: &str) -> TableSchema {
    let col = |name: &str| ColumnDef {
        name: name.into(),
        ty: ColType::Int,
        nullable: false,
    };
    TableSchema {
        durability: None,
        id: 0,
        name: name.into(),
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
    }
}

fn row(id: i64) -> Vec<Datum> {
    vec![Datum::Int(id), Datum::Int(id * 10)]
}

fn families(db: &ModelDb) -> Vec<FamilyStats> {
    db.manager().engine().inner().family_stats()
}

fn flush(db: &ModelDb) {
    db.manager().engine().inner().flush().unwrap();
}

// Family wali table: usi txn ka data bhi, baad ka index bhi usi family mein; default table ka data default mein.
// Restart aur snapshot restore (khaali node) par wahi layout; drop par sab saaf.
#[test]
fn a_table_with_a_strategy_lives_in_its_own_family() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = open(dir.path());
        let mut t = db.begin();
        let events = t
            .create_table_with(table("events"), Some(CompactionStrategy::SizeTiered))
            .unwrap();
        t.insert_row(&events, row(1)).unwrap();
        t.commit().unwrap();
        let mut t = db.begin();
        let users = t.create_table_with(table("users"), None).unwrap();
        t.insert_row(&users, row(2)).unwrap();
        t.commit().unwrap();
        let mut t = db.begin();
        t.create_index("events", "by_a", "a").unwrap();
        t.commit().unwrap();
        flush(&db);
        let stats = families(&db);
        assert_eq!(stats.len(), 2);
        assert_eq!(stats[1].strategy, CompactionStrategy::SizeTiered);
        assert!(stats[1].flush_bytes_written > 0);
    }
    let db = open(dir.path());
    let t = db.begin();
    let events = t.get_table("events").unwrap().unwrap();
    assert_eq!(t.get_row(&events, &[Datum::Int(1)]).unwrap(), Some(row(1)));
    let spec = t.table_family("events").unwrap().unwrap();
    // Rows + index, dono prefix.
    assert_eq!(spec.prefixes.len(), 2);
    assert!(t.table_family("users").unwrap().is_none());
    drop(t);

    let (entries, _) = db.dump_data(b"m").unwrap();
    let other = tempfile::tempdir().unwrap();
    let copy = open(other.path());
    copy.restore_data(&entries, &[]).unwrap();
    flush(&copy);
    let stats = families(&copy);
    assert_eq!(stats.len(), 2);
    assert!(!stats[1].level_table_ids.concat().is_empty());
    let t = copy.begin();
    assert_eq!(t.get_row(&events, &[Datum::Int(1)]).unwrap(), Some(row(1)));
    drop(t);

    let mut t = copy.begin();
    t.drop_table("events").unwrap();
    t.commit().unwrap();
    let t = copy.begin();
    assert!(t.table_family("events").unwrap().is_none());
}

// Commit haarne wali DDL transaction koi family nahi banati; jeetne wale ki strategy hi lagti hai.
#[test]
fn a_losing_ddl_creates_no_family() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let mut winner = db.begin();
    let mut loser = db.begin();
    winner
        .create_table_with(table("a"), Some(CompactionStrategy::Leveled))
        .unwrap();
    loser
        .create_table_with(table("b"), Some(CompactionStrategy::SizeTiered))
        .unwrap();
    assert_eq!(families(&db).len(), 1, "commit se pehle kuch nahi");
    winner.commit().unwrap();
    assert!(loser.commit().is_err());
    let stats = families(&db);
    assert_eq!(stats.len(), 2);
    assert_eq!(stats[1].strategy, CompactionStrategy::Leveled);
}

// Day 49-50 + Day 55: family wali table ka inverted index bhi usi family mein jaata hai.
#[test]
fn an_inverted_index_joins_the_table_family() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let mut schema = table("events");
    schema.columns[1].ty = ColType::Json;
    let mut t = db.begin();
    t.create_table_with(schema, Some(CompactionStrategy::SizeTiered))
        .unwrap();
    t.commit().unwrap();
    let mut t = db.begin();
    t.create_inverted_index("events", Some("a"), None).unwrap();
    t.commit().unwrap();
    let t = db.begin();
    let spec = t.table_family("events").unwrap().unwrap();
    // Rows + inverted index, dono prefix.
    assert_eq!(spec.prefixes.len(), 2);
}
