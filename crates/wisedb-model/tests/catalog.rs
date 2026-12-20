//! Catalog tests: asli Db + MvccDb + TxnManager par.

use std::sync::Arc;

use wisedb_model::{Catalog, ColType, ColumnDef, DataModel, ModelError, TableSchema};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn open(dir: &std::path::Path) -> Arc<TxnManager> {
    TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap()
}

fn col(name: &str, ty: ColType, nullable: bool) -> ColumnDef {
    ColumnDef {
        name: name.into(),
        ty,
        nullable,
    }
}

fn users() -> TableSchema {
    TableSchema {
        id: 0,
        name: "users".into(),
        model: DataModel::Relational,
        columns: vec![
            col("id", ColType::Int, false),
            col("name", ColType::Text, true),
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![],
        indexes: vec![],
        clustering_desc: vec![],
    }
}

#[test]
fn create_get_and_persist_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let m = open(dir.path());
        let mut t = m.begin();
        let s = Catalog::create_table(&mut t, users()).unwrap();
        assert_eq!(s.id, 1);
        t.commit().unwrap();
    }
    let m = open(dir.path());
    let t = m.begin();
    let got = Catalog::get_table(&t, "users").unwrap().unwrap();
    assert_eq!(got.id, 1);
    assert_eq!(got.columns.len(), 2);
    assert!(Catalog::get_table(&t, "nope").unwrap().is_none());
}

#[test]
fn duplicate_name_and_ids_increase() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut t = m.begin();
    Catalog::create_table(&mut t, users()).unwrap();
    assert!(matches!(
        Catalog::create_table(&mut t, users()),
        Err(ModelError::TableExists(_))
    ));
    let mut other = users();
    other.name = "orders".into();
    assert_eq!(Catalog::create_table(&mut t, other).unwrap().id, 2);
    t.commit().unwrap();
}

#[test]
fn uncommitted_and_rolled_back_tables_are_invisible() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut t = m.begin();
    Catalog::create_table(&mut t, users()).unwrap();
    assert!(Catalog::get_table(&m.begin(), "users").unwrap().is_none());
    t.rollback();
    assert!(Catalog::get_table(&m.begin(), "users").unwrap().is_none());
}

#[test]
fn concurrent_creates_never_share_an_id() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut a = m.begin();
    let mut b = m.begin();
    let mut s1 = users();
    s1.name = "a".into();
    let mut s2 = users();
    s2.name = "b".into();
    Catalog::create_table(&mut a, s1).unwrap();
    Catalog::create_table(&mut b, s2).unwrap();
    a.commit().unwrap();
    // Dono ne counter likha: doosra conflict hona chahiye.
    assert!(b.commit().is_err());
}

#[test]
fn invalid_schemas_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut t = m.begin();
    let mut s = users();
    s.primary_key = vec![5];
    assert!(matches!(
        Catalog::create_table(&mut t, s),
        Err(ModelError::InvalidSchema(_))
    ));
    let mut s = users();
    s.primary_key = vec![1]; // nullable
    assert!(Catalog::create_table(&mut t, s).is_err());
    let mut s = users();
    s.columns.push(col("id", ColType::Int, false)); // duplicate
    assert!(Catalog::create_table(&mut t, s).is_err());
    let mut s = users();
    s.columns.push(col("j", ColType::Json, false));
    s.primary_key = vec![2]; // Json key nahi
    assert!(Catalog::create_table(&mut t, s).is_err());
}

#[test]
fn check_row_types() {
    use wisedb_model::Datum::*;
    let s = users();
    assert!(s.check_row(&[Int(1), Text("a".into())]).is_ok());
    assert!(s.check_row(&[Int(1), Null]).is_ok());
    assert!(s.check_row(&[Null, Null]).is_err());
    assert!(s.check_row(&[Text("x".into()), Null]).is_err());
    assert!(s.check_row(&[Int(1)]).is_err());
}
