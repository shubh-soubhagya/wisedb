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
        durability: None,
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
        inverted: vec![],
        clustering_desc: vec![],
        conflict_mode: Default::default(),
        default_ttl_secs: None,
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

// Day 40: purana (v1) schema bytes bina `durability` ke padhe jaate hain; level wala schema v2 mein jaata hai.
#[test]
fn schema_format_keeps_old_bytes_readable_and_versions_durability() {
    use wisedb_model::catalog::{decode_schema, encode_schema};
    use wisedb_model::Durability;
    // Day 39 tak ke binary ne jo likha tha, hu-ba-hu (version byte 1 + JSON).
    let mut old = vec![1u8];
    old.extend_from_slice(
        br#"{"id":7,"name":"t","model":"Document","columns":[],"primary_key":[],"partition_key":[],"clustering_key":[],"vector_cols":[],"indexes":[],"clustering_desc":[]}"#,
    );
    let mut schema = decode_schema(&old.clone().into()).unwrap();
    assert_eq!(schema.durability, None);
    // Level na ho to bytes pehle jaise hi.
    assert_eq!(encode_schema(&schema).unwrap(), old);
    for level in [Durability::Strict, Durability::Async] {
        schema.durability = Some(level);
        let bytes = encode_schema(&schema).unwrap();
        assert_eq!(bytes[0], 2);
        assert_eq!(decode_schema(&bytes.into()).unwrap(), schema);
    }
}

// Day 41: purana stored schema (format 1, `conflict_mode` field ke bina) Strict padha jaata hai; strict schema aaj bhi
// format 1 hi likhta hai; last-writer-wins format 2.
#[test]
fn old_schema_bytes_decode_as_strict_and_lww_bumps_the_version() {
    use wisedb_model::catalog::{decode_schema, encode_schema};
    use wisedb_model::ConflictMode;
    let old = br#"{"id":3,"name":"t","model":"Relational","columns":[{"name":"id","ty":"Int","nullable":false}],"primary_key":[0],"partition_key":[],"clustering_key":[],"vector_cols":[]}"#;
    let mut bytes = vec![1u8];
    bytes.extend_from_slice(old);
    let mut schema = decode_schema(&bytes.into()).unwrap();
    assert_eq!(schema.conflict_mode, ConflictMode::Strict);
    assert_eq!(encode_schema(&schema).unwrap()[0], 1);
    schema.conflict_mode = ConflictMode::LastWriterWins;
    let new = encode_schema(&schema).unwrap();
    assert_eq!(new[0], 2);
    assert_eq!(decode_schema(&new.into()).unwrap(), schema);
}

// Day 55: inverted index wala schema format 3 hai (purana binary entries maintain nahi karta, to padhe hi na); uske
// bina bytes pehle jaise, aur purane v1 / v2 bytes aaj bhi padhe jaate hain.
#[test]
fn an_inverted_index_bumps_the_schema_format_and_old_bytes_still_decode() {
    use wisedb_model::catalog::{decode_schema, encode_schema};
    use wisedb_model::{ConflictMode, InvertedIndex, JsonPath};
    let old = br#"{"id":3,"name":"d","model":"Document","columns":[],"primary_key":[],"partition_key":[],"clustering_key":[],"vector_cols":[]}"#;
    for version in [1u8, 2] {
        let mut bytes = vec![version];
        bytes.extend_from_slice(old);
        assert!(decode_schema(&bytes.into()).unwrap().inverted.is_empty());
    }
    let mut bytes = vec![1u8];
    bytes.extend_from_slice(old);
    let mut schema = decode_schema(&bytes.into()).unwrap();
    assert_eq!(encode_schema(&schema).unwrap()[0], 1);
    schema.inverted.push(InvertedIndex {
        id: 4,
        col: None,
        path: Some(JsonPath::key("a")),
    });
    schema.validate().unwrap();
    let new = encode_schema(&schema).unwrap();
    assert_eq!(new[0], 3);
    assert_eq!(decode_schema(&new.into()).unwrap(), schema);
    // last-writer-wins par purani entry hatane wala koi nahi bachta: mana
    schema.conflict_mode = ConflictMode::LastWriterWins;
    assert!(schema.validate().is_err());
}

#[test]
fn a_recall_target_bumps_the_schema_format_and_old_settings_still_decode() {
    use wisedb_model::catalog::{decode_schema, encode_schema};
    use wisedb_model::{HnswSettings, Quantization};
    // Day 59 tak ke bytes: `hnsw` mein `recall` field hi nahi.
    let old = br#"{"id":3,"name":"d","model":"Relational","columns":[],"primary_key":[],"partition_key":[],"clustering_key":[],"vector_cols":[{"col":0,"dim":2,"metric":"L2","index_id":1,"hnsw":{"m":8,"ef":50}}]}"#;
    let mut bytes = vec![1u8];
    bytes.extend_from_slice(old);
    let mut schema = decode_schema(&bytes.into()).unwrap();
    let want = HnswSettings {
        m: Some(8),
        ef: Some(50),
        recall: None,
        quantization: Quantization::None,
        partition: None,
        ivf: None,
        disk_ann: false,
    };
    assert_eq!(schema.vector_cols[0].hnsw, Some(want));
    // Target na ho to purana version hi (purane binary padh sakein), aur JSON mein field nahi.
    let same = encode_schema(&schema).unwrap();
    assert_eq!(same[0], 1);
    assert!(!String::from_utf8_lossy(&same).contains("recall"));
    schema.vector_cols[0].hnsw = Some(HnswSettings {
        recall: Some(95),
        ef: None,
        ..want
    });
    let new = encode_schema(&schema).unwrap();
    assert_eq!(new[0], 4);
    assert_eq!(decode_schema(&new.into()).unwrap(), schema);
    // Day 62: quantization bhi waise hi. Bina iske JSON mein field nahi, iske saath version 5.
    assert!(!String::from_utf8_lossy(&same).contains("quantization"));
    for quantization in [Quantization::Sq8, Quantization::Pq, Quantization::Binary] {
        schema.vector_cols[0].hnsw = Some(HnswSettings {
            quantization,
            ..want
        });
        let new = encode_schema(&schema).unwrap();
        assert_eq!(new[0], 5);
        assert_eq!(decode_schema(&new.into()).unwrap(), schema);
    }
}
