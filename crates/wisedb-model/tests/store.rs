//! ModelStore tests: relational (+ secondary index), wide-column, document: asli Db par.

use std::collections::BTreeMap;
use std::sync::Arc;

use proptest::prelude::*;
use serde_json::json;
use wisedb_model::{
    Catalog, ColType, ColumnDef, DataModel, Datum, ModelError, ModelStore, TableSchema,
};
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

fn base(name: &str, model: DataModel) -> TableSchema {
    TableSchema {
        durability: None,
        id: 0,
        name: name.into(),
        model,
        columns: vec![],
        primary_key: vec![],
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

fn users() -> TableSchema {
    TableSchema {
        columns: vec![
            col("id", ColType::Int, false),
            col("city", ColType::Text, true),
            col("age", ColType::Int, true),
        ],
        primary_key: vec![0],
        ..base("users", DataModel::Relational)
    }
}

fn events() -> TableSchema {
    TableSchema {
        columns: vec![
            col("device", ColType::Text, false),
            col("ts", ColType::Int, false),
            col("temp", ColType::Float, false),
            col("note", ColType::Text, false),
        ],
        partition_key: vec![0],
        clustering_key: vec![1],
        clustering_desc: vec![true], // latest pehle
        conflict_mode: Default::default(),
        default_ttl_secs: None,
        ..base("events", DataModel::WideColumn)
    }
}

fn t(s: &str) -> Datum {
    Datum::Text(s.into())
}

fn user(id: i64, city: &str, age: i64) -> Vec<Datum> {
    vec![Datum::Int(id), t(city), Datum::Int(age)]
}

#[test]
fn relational_crud_and_scan_order() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, users()).unwrap();
    for id in [3, -1, 2] {
        ModelStore::insert_row(&mut tx, &s, user(id, "x", 20)).unwrap();
    }
    assert!(matches!(
        ModelStore::insert_row(&mut tx, &s, user(2, "y", 1)),
        Err(ModelError::RowExists)
    ));
    ModelStore::upsert_row(&mut tx, &s, user(2, "y", 1)).unwrap();
    tx.commit().unwrap();

    let tx = m.begin();
    let rows = ModelStore::scan_rows(&tx, &s, None).unwrap();
    let ids: Vec<_> = rows.iter().map(|r| r[0].clone()).collect();
    assert_eq!(ids, vec![Datum::Int(-1), Datum::Int(2), Datum::Int(3)]); // negative pehle
    assert_eq!(
        ModelStore::get_row(&tx, &s, &[Datum::Int(2)])
            .unwrap()
            .unwrap(),
        user(2, "y", 1)
    );
    assert_eq!(ModelStore::scan_rows(&tx, &s, Some(2)).unwrap().len(), 2);
    // galat type / null pk / galat model.
    assert!(ModelStore::get_row(&tx, &s, &[t("2")]).is_err());
    assert!(matches!(
        ModelStore::get_doc(&tx, &s, &Datum::Int(1)),
        Err(ModelError::WrongModel(_))
    ));
}

#[test]
fn rows_survive_restart_and_rollback_hides_writes() {
    let dir = tempfile::tempdir().unwrap();
    let s;
    {
        let m = open(dir.path());
        let mut tx = m.begin();
        s = Catalog::create_table(&mut tx, users()).unwrap();
        ModelStore::insert_row(&mut tx, &s, user(1, "a", 1)).unwrap();
        tx.commit().unwrap();
        let mut tx = m.begin();
        ModelStore::insert_row(&mut tx, &s, user(2, "b", 2)).unwrap();
        tx.rollback();
    }
    let m = open(dir.path());
    let tx = m.begin();
    let s2 = Catalog::get_table(&tx, "users").unwrap().unwrap();
    assert_eq!(s, s2);
    assert_eq!(ModelStore::scan_rows(&tx, &s2, None).unwrap().len(), 1);
}

#[test]
fn secondary_index_backfill_maintenance_and_atomicity() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, users()).unwrap();
    ModelStore::insert_row(&mut tx, &s, user(1, "pune", 30)).unwrap();
    ModelStore::insert_row(&mut tx, &s, user(2, "delhi", 31)).unwrap();
    tx.commit().unwrap();

    // Index baad mein: purani rows ka backfill.
    let mut tx = m.begin();
    let s = ModelStore::create_index(&mut tx, "users", "by_city", "city").unwrap();
    ModelStore::insert_row(&mut tx, &s, user(3, "pune", 5)).unwrap();
    tx.commit().unwrap();

    let tx = m.begin();
    let pune = ModelStore::find_by_index(&tx, &s, "by_city", &t("pune")).unwrap();
    assert_eq!(
        pune.iter().map(|r| r[0].clone()).collect::<Vec<_>>(),
        vec![Datum::Int(1), Datum::Int(3)]
    );
    assert!(ModelStore::find_by_index(&tx, &s, "by_city", &t("nowhere"))
        .unwrap()
        .is_empty());
    drop(tx);

    // Update city: purani entry jaati hai; delete: entry jaati hai; ek hi txn mein, ek saath commit.
    let mut tx = m.begin();
    ModelStore::upsert_row(&mut tx, &s, user(1, "delhi", 30)).unwrap();
    ModelStore::delete_row(&mut tx, &s, &[Datum::Int(3)]).unwrap();
    // Apni hi likhi hui index entries usi txn mein dikhti hain.
    assert_eq!(
        ModelStore::find_by_index(&tx, &s, "by_city", &t("delhi"))
            .unwrap()
            .len(),
        2
    );
    tx.commit().unwrap();
    let tx = m.begin();
    assert!(ModelStore::find_by_index(&tx, &s, "by_city", &t("pune"))
        .unwrap()
        .is_empty());
    assert_eq!(
        ModelStore::find_by_index(&tx, &s, "by_city", &t("delhi"))
            .unwrap()
            .len(),
        2
    );
    // Index entries = rows (koi dangling nahi).
    assert_eq!(
        ModelStore::index_entry_count(&tx, &s, "by_city").unwrap(),
        2
    );
    // Rolled back txn index ko bhi nahi chhodta.
    drop(tx);
    let mut tx = m.begin();
    ModelStore::insert_row(&mut tx, &s, user(9, "pune", 1)).unwrap();
    tx.rollback();
    let tx = m.begin();
    assert!(ModelStore::find_by_index(&tx, &s, "by_city", &t("pune"))
        .unwrap()
        .is_empty());
}

#[test]
fn wide_column_partitions_clustering_desc_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, events()).unwrap();
    for (dev, ts) in [("d1", 1), ("d1", 3), ("d1", 2), ("d2", 9)] {
        ModelStore::put_cells(
            &mut tx,
            &s,
            &[t(dev)],
            &[Datum::Int(ts)],
            &[("temp", Datum::Float(ts as f64)), ("note", t("ok"))],
        )
        .unwrap();
    }
    tx.commit().unwrap();

    let mut tx = m.begin();
    let rows = ModelStore::scan_partition(&tx, &s, &[t("d1")], None).unwrap();
    let ts: Vec<_> = rows.iter().map(|r| r.clustering[0].clone()).collect();
    assert_eq!(ts, vec![Datum::Int(3), Datum::Int(2), Datum::Int(1)]); // desc
    assert_eq!(rows[0].cells.len(), 2);
    assert_eq!(rows[0].cells[0].0, "note"); // cell-naam ke order mein
    assert_eq!(
        ModelStore::scan_partition(&tx, &s, &[t("d1")], Some(2))
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        ModelStore::scan_partition(&tx, &s, &[t("d2")], None)
            .unwrap()
            .len(),
        1
    ); // partitions mix nahi
    let c = ModelStore::get_cells(&tx, &s, &[t("d1")], &[Datum::Int(2)]).unwrap();
    assert_eq!(
        c,
        vec![("note".into(), t("ok")), ("temp".into(), Datum::Float(2.0))]
    );
    // key column ko cell nahi bana sakte; galat type.
    assert!(ModelStore::put_cells(
        &mut tx,
        &s,
        &[t("d1")],
        &[Datum::Int(7)],
        &[("ts", Datum::Int(1))]
    )
    .is_err());
    assert!(ModelStore::put_cells(
        &mut tx,
        &s,
        &[t("d1")],
        &[Datum::Int(7)],
        &[("temp", t("hot"))]
    )
    .is_err());
    assert_eq!(
        ModelStore::delete_wide_row(&mut tx, &s, &[t("d1")], &[Datum::Int(2)]).unwrap(),
        2
    );
    assert_eq!(
        ModelStore::scan_partition(&tx, &s, &[t("d1")], None)
            .unwrap()
            .len(),
        2
    );
    tx.commit().unwrap();
}

#[test]
fn documents_roundtrip_order_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, base("posts", DataModel::Document)).unwrap();
    ModelStore::put_doc(
        &mut tx,
        &s,
        &t("b"),
        &json!({"title": "B", "tags": ["x", "y"], "n": {"k": 1}}),
    )
    .unwrap();
    ModelStore::put_doc(&mut tx, &s, &t("a"), &json!({"title": "A"})).unwrap();
    assert!(ModelStore::put_doc(&mut tx, &s, &t("c"), &json!([1, 2])).is_err()); // object nahi
    assert!(ModelStore::put_doc(&mut tx, &s, &Datum::Json(json!(1)), &json!({})).is_err()); // id keyable nahi
    tx.commit().unwrap();

    let mut tx = m.begin();
    assert_eq!(
        ModelStore::get_doc(&tx, &s, &t("b")).unwrap().unwrap()["n"]["k"],
        1
    );
    let all = ModelStore::scan_docs(&tx, &s, None).unwrap();
    assert_eq!(
        all.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        vec![t("a"), t("b")]
    );
    assert!(ModelStore::delete_doc(&mut tx, &s, &t("a")).unwrap());
    assert!(!ModelStore::delete_doc(&mut tx, &s, &t("a")).unwrap());
    assert_eq!(ModelStore::scan_docs(&tx, &s, None).unwrap().len(), 1);
}

#[test]
fn models_do_not_bleed_into_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let u = Catalog::create_table(&mut tx, users()).unwrap();
    let u2 = Catalog::create_table(
        &mut tx,
        TableSchema {
            name: "users2".into(),
            ..users()
        },
    )
    .unwrap();
    let d = Catalog::create_table(&mut tx, base("docs", DataModel::Document)).unwrap();
    ModelStore::insert_row(&mut tx, &u, user(1, "a", 1)).unwrap();
    ModelStore::insert_row(&mut tx, &u2, user(1, "b", 2)).unwrap();
    ModelStore::put_doc(&mut tx, &d, &Datum::Int(1), &json!({})).unwrap();
    tx.commit().unwrap();
    let tx = m.begin();
    assert_eq!(
        ModelStore::scan_rows(&tx, &u, None).unwrap(),
        vec![user(1, "a", 1)]
    );
    assert_eq!(
        ModelStore::scan_rows(&tx, &u2, None).unwrap(),
        vec![user(1, "b", 2)]
    );
    assert_eq!(ModelStore::scan_docs(&tx, &d, None).unwrap().len(), 1);
}

#[derive(Clone, Debug)]
enum Op {
    Upsert(i64, u8, i64),
    Delete(i64),
    Commit,
    Rollback,
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    proptest::collection::vec(
        prop_oneof![
            (0i64..6, 0u8..3, 0i64..5).prop_map(|(i, c, a)| Op::Upsert(i, c, a)),
            (0i64..6).prop_map(Op::Delete),
            Just(Op::Commit),
            Just(Op::Rollback),
        ],
        1..40,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    // Model: BTreeMap<id, (city, age)>. Har step ke baad rows aur index dono model se mel khane chahiye.
    #[test]
    fn relational_with_index_matches_model(ops in ops()) {
        let dir = tempfile::tempdir().unwrap();
        let m = open(dir.path());
        let mut tx = m.begin();
        Catalog::create_table(&mut tx, users()).unwrap();
        let s = ModelStore::create_index(&mut tx, "users", "by_city", "city").unwrap();
        tx.commit().unwrap();

        let cities = ["a", "b", "c"];
        let mut committed: BTreeMap<i64, (u8, i64)> = BTreeMap::new();
        let mut pending = committed.clone();
        let mut tx = m.begin();
        for op in ops {
            match op {
                Op::Upsert(i, c, a) => {
                    ModelStore::upsert_row(&mut tx, &s, user(i, cities[c as usize], a)).unwrap();
                    pending.insert(i, (c, a));
                }
                Op::Delete(i) => {
                    let was = ModelStore::delete_row(&mut tx, &s, &[Datum::Int(i)]).unwrap();
                    prop_assert_eq!(was, pending.remove(&i).is_some());
                }
                Op::Commit => { tx.commit().unwrap(); committed = pending.clone(); tx = m.begin(); }
                Op::Rollback => { tx.rollback(); pending = committed.clone(); tx = m.begin(); }
            }
            let rows = ModelStore::scan_rows(&tx, &s, None).unwrap();
            let want: Vec<_> = pending.iter().map(|(i, (c, a))| user(*i, cities[*c as usize], *a)).collect();
            prop_assert_eq!(rows, want);
            for (ci, city) in cities.iter().enumerate() {
                let got = ModelStore::find_by_index(&tx, &s, "by_city", &t(city)).unwrap();
                let want: Vec<_> = pending.iter().filter(|(_, (c, _))| *c as usize == ci)
                    .map(|(i, (c, a))| user(*i, cities[*c as usize], *a)).collect();
                prop_assert_eq!(got, want);
            }
            // Dangling/extra index entries nahi.
            prop_assert_eq!(ModelStore::index_entry_count(&tx, &s, "by_city").unwrap(), pending.len());
        }
    }
}

// Har column type ek-ek (id, bool, int, float, text, bytes, json, vector); id ke alawa sab NULL ho sakte hain.
fn every_type() -> TableSchema {
    let types = [
        ColType::Int,
        ColType::Bool,
        ColType::Int,
        ColType::Float,
        ColType::Text,
        ColType::Bytes,
        ColType::Json,
        ColType::Vector { dim: 3 },
    ];
    TableSchema {
        columns: types
            .into_iter()
            .enumerate()
            .map(|(i, ty)| col(&format!("c{i}"), ty, i > 0))
            .collect(),
        primary_key: vec![0],
        ..base("wide_types", DataModel::Relational)
    }
}

// `every_type` ki ek row; `nulls` ka i-va bit = column i NULL.
fn typed_row() -> impl Strategy<Value = Vec<Datum>> {
    (
        (0i64..12, any::<bool>(), any::<i64>(), -1e9f64..1e9),
        "[a\u{0}\u{905}]{0,8}",
        proptest::collection::vec(prop_oneof![Just(0u8), any::<u8>()], 0..8),
        "[a-c]{0,3}",
        proptest::collection::vec(-5f32..5.0, 3),
        any::<u8>(),
    )
        .prop_map(|((id, yes, int, float), text, bytes, j, v, nulls)| {
            let mut row = vec![
                Datum::Int(id),
                Datum::Bool(yes),
                Datum::Int(int),
                Datum::Float(float),
                Datum::Text(text),
                Datum::Bytes(bytes),
                Datum::Json(json!({ "k": j, "n": [1, null] })),
                Datum::Vector(v),
            ];
            for (i, d) in row.iter_mut().enumerate().skip(1) {
                if nulls >> i & 1 == 1 {
                    *d = Datum::Null;
                }
            }
            row
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    // Projected scan = poora scan jisme na maange columns NULL: committed, overwritten, deleted aur transaction ki apni
    // (uncommitted) rows par, har mask, key ke saath aur bina, aur kisi bhi row ke baad se resume.
    #[test]
    fn projected_scan_equals_full_scan(
        committed in proptest::collection::vec(typed_row(), 0..14),
        gone in proptest::collection::vec(0i64..12, 0..4),
        local in proptest::collection::vec(typed_row(), 0..5),
        mask in any::<u8>(),
        resume in any::<proptest::sample::Index>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let m = open(dir.path());
        let mut tx = m.begin();
        let s = Catalog::create_table(&mut tx, every_type()).unwrap();
        for row in committed {
            ModelStore::upsert_row(&mut tx, &s, row).unwrap();
        }
        tx.commit().unwrap();
        let mut tx = m.begin();
        for id in gone {
            ModelStore::delete_row(&mut tx, &s, &[Datum::Int(id)]).unwrap();
        }
        tx.commit().unwrap();
        let mut tx = m.begin();
        for row in local {
            ModelStore::upsert_row(&mut tx, &s, row).unwrap();
        }
        let wanted: Vec<bool> = (0..8).map(|i| mask >> i & 1 == 1).collect();
        let full: Vec<(Vec<u8>, Vec<Datum>)> = ModelStore::scan_rows_iter(&tx, &s, None)
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        prop_assert_eq!(
            full.iter().map(|(_, r)| r.clone()).collect::<Vec<_>>(),
            ModelStore::scan_rows(&tx, &s, None).unwrap()
        );
        let project = |row: &[Datum]| -> Vec<Datum> {
            let keep = |(d, w): (&Datum, &bool)| if *w { d.clone() } else { Datum::Null };
            row.iter().zip(&wanted).map(keep).collect()
        };
        let scan = |after: Option<&[u8]>, keys: bool| -> Vec<(Vec<u8>, Vec<Datum>)> {
            ModelStore::scan_rows_projected(&tx, &s, after, Some(wanted.clone()), keys, Default::default())
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        let want: Vec<_> = full.iter().map(|(k, r)| (k.clone(), project(r))).collect();
        prop_assert_eq!(scan(None, true), want.clone());
        prop_assert_eq!(
            scan(None, false).into_iter().map(|(_, r)| r).collect::<Vec<_>>(),
            want.iter().map(|(_, r)| r.clone()).collect::<Vec<_>>()
        );
        if !want.is_empty() {
            let at = resume.index(want.len());
            prop_assert_eq!(scan(Some(&want[at].0), true), want[at + 1..].to_vec());
        }
    }
}

// Mask ki lambai schema se alag ho to chup-chaap galat columns nahi.
#[test]
fn projection_mask_must_match_the_schema() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, users()).unwrap();
    assert!(ModelStore::scan_rows_projected(
        &tx,
        &s,
        None,
        Some(vec![true; 2]),
        false,
        Default::default()
    )
    .is_err());
}
