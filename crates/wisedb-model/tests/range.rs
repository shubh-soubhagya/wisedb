//! Day 52: composite / desc index aur pk par range scan (BTreeMap jaise model se mel), unique index, catalog v2.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use proptest::prelude::*;
use wisedb_model::catalog::{decode_schema, encode_schema};
use wisedb_model::{
    Bound, Catalog, ColType, ColumnDef, DataModel, Datum, IndexDef, KeyRange, ModelError,
    ModelStore, TableSchema,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn open(dir: &std::path::Path) -> Arc<TxnManager> {
    TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap()
}

// pk (p, id); a: nullable Int, b: nullable Text.
fn table() -> TableSchema {
    let col = |name: &str, ty, nullable| ColumnDef {
        name: name.into(),
        ty,
        nullable,
    };
    TableSchema {
        id: 0,
        name: "t".into(),
        model: DataModel::Relational,
        columns: vec![
            col("p", ColType::Int, false),
            col("id", ColType::Int, false),
            col("a", ColType::Int, true),
            col("b", ColType::Text, true),
        ],
        primary_key: vec![0, 1],
        partition_key: vec![],
        clustering_key: vec![],
        durability: None,
        conflict_mode: Default::default(),
        default_ttl_secs: None,
        vector_cols: vec![],
        indexes: vec![],
        inverted: vec![],
        clustering_desc: vec![],
    }
}

fn int(v: Option<i64>) -> Datum {
    v.map_or(Datum::Null, Datum::Int)
}

fn text(v: &Option<String>) -> Datum {
    v.clone().map_or(Datum::Null, Datum::Text)
}

fn arb_int() -> impl Strategy<Value = Datum> {
    prop::option::weighted(0.85, -3i64..3).prop_map(int)
}

fn arb_text() -> impl Strategy<Value = Datum> {
    prop::option::weighted(0.85, "[a-c\\x00]{0,2}").prop_map(|s| text(&s))
}

fn arb_bound(v: BoxedStrategy<Datum>) -> impl Strategy<Value = Option<Bound>> {
    prop::option::of((v, any::<bool>()).prop_map(|(value, inclusive)| Bound { value, inclusive }))
}

// Model: kya `v` range ke andar hai (`Datum` ka apna order: Null sabse chhota).
fn within(v: &Datum, lower: &Option<Bound>, upper: &Option<Bound>) -> bool {
    lower.as_ref().is_none_or(|b| match v.cmp(&b.value) {
        Ordering::Greater => true,
        Ordering::Equal => b.inclusive,
        Ordering::Less => false,
    }) && upper.as_ref().is_none_or(|b| match v.cmp(&b.value) {
        Ordering::Less => true,
        Ordering::Equal => b.inclusive,
        Ordering::Greater => false,
    })
}

// Index columns (a ya b) par random disha aur range.
#[derive(Debug, Clone)]
struct Query {
    a_desc: bool,
    b_desc: bool,
    range: KeyRange,
}

fn arb_query() -> impl Strategy<Value = Query> {
    let dirs = (any::<bool>(), any::<bool>());
    let first =
        (arb_bound(arb_int().boxed()), arb_bound(arb_int().boxed())).prop_map(|(lower, upper)| {
            KeyRange {
                eq: vec![],
                lower,
                upper,
            }
        });
    let second = (
        arb_int(),
        arb_bound(arb_text().boxed()),
        arb_bound(arb_text().boxed()),
    )
        .prop_map(|(a, lower, upper)| KeyRange {
            eq: vec![a],
            lower,
            upper,
        });
    let point = (arb_int(), arb_text()).prop_map(|(a, b)| KeyRange::equal(vec![a, b]));
    (dirs, prop_oneof![first, second, point]).prop_map(|((a_desc, b_desc), range)| Query {
        a_desc,
        b_desc,
        range,
    })
}

// (p, id) -> (a, b). Chhota key space, taaki update / delete bhi purani rows par lagein.
type Writes = Vec<((i64, i64), Option<(Datum, Datum)>)>;

fn arb_writes() -> impl Strategy<Value = Writes> {
    prop::collection::vec(
        (
            (0i64..3, 0i64..10),
            prop::option::weighted(0.85, (arb_int(), arb_text())),
        ),
        0..60,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    // Composite index range scan = model (BTreeMap) par filter + (a, b, pk) sort. Updates/deletes ke baad bhi.
    #[test]
    fn composite_index_range_matches_model(writes in arb_writes(), q in arb_query(), cut in 0usize..20) {
        let dir = tempfile::tempdir().unwrap();
        let m = open(dir.path());
        let mut tx = m.begin();
        Catalog::create_table(&mut tx, table()).unwrap();
        let s = ModelStore::create_index_with(&mut tx, "t", "ab", &[("a", q.a_desc), ("b", q.b_desc)], false).unwrap();
        let mut model = BTreeMap::new();
        for ((p, id), w) in &writes {
            match w {
                Some((a, b)) => {
                    let row = vec![Datum::Int(*p), Datum::Int(*id), a.clone(), b.clone()];
                    ModelStore::upsert_row(&mut tx, &s, row).unwrap();
                    model.insert((*p, *id), (a.clone(), b.clone()));
                }
                None => {
                    ModelStore::delete_row(&mut tx, &s, &[Datum::Int(*p), Datum::Int(*id)]).unwrap();
                    model.remove(&(*p, *id));
                }
            }
        }
        let r = &q.range;
        let mut want: Vec<((i64, i64), (Datum, Datum))> = model
            .into_iter()
            .filter(|(_, (a, b))| {
                let cols = [a, b];
                let eq = r.eq.iter().enumerate().all(|(i, v)| cols[i] == v);
                eq && cols.get(r.eq.len()).is_none_or(|v| within(v, &r.lower, &r.upper))
            })
            .collect();
        let dir_of = |o: Ordering, desc: bool| if desc { o.reverse() } else { o };
        want.sort_by(|x, y| {
            dir_of(x.1 .0.cmp(&y.1 .0), q.a_desc)
                .then(dir_of(x.1 .1.cmp(&y.1 .1), q.b_desc))
                .then(x.0.cmp(&y.0))
        });
        let want: Vec<Vec<Datum>> = want
            .into_iter()
            .map(|((p, id), (a, b))| vec![Datum::Int(p), Datum::Int(id), a, b])
            .collect();
        let got: Vec<(Vec<u8>, Vec<Datum>)> = ModelStore::scan_index_range_iter(&tx, &s, "ab", r, None)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let rows: Vec<Vec<Datum>> = got.iter().map(|x| x.1.clone()).collect();
        prop_assert_eq!(&rows, &want);
        // cursor: kisi bhi entry ki key ke baad se shuru karo, theek baaki wali rows milein
        if let Some((key, _)) = got.get(cut) {
            let rest: Vec<Vec<Datum>> = ModelStore::scan_index_range_iter(&tx, &s, "ab", r, Some(key))
                .unwrap()
                .map(|x| x.unwrap().1)
                .collect();
            prop_assert_eq!(&rest, &want[cut + 1..].to_vec());
        }
    }

    // Composite primary key par prefix + range.
    #[test]
    fn pk_range_matches_model(
        keys in prop::collection::btree_set((-3i64..3, -5i64..5), 0..40),
        p in -3i64..3,
        lower in arb_bound((-5i64..5).prop_map(Datum::Int).boxed()),
        upper in arb_bound((-5i64..5).prop_map(Datum::Int).boxed()),
        whole in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let m = open(dir.path());
        let mut tx = m.begin();
        let s = Catalog::create_table(&mut tx, table()).unwrap();
        for &(p, id) in &keys {
            ModelStore::insert_row(&mut tx, &s, vec![Datum::Int(p), Datum::Int(id), Datum::Null, Datum::Null]).unwrap();
        }
        // ya to pehle column par range, ya pehla barabar aur doosre par range
        let eq = if whole { vec![] } else { vec![Datum::Int(p)] };
        let range = KeyRange { eq, lower, upper };
        let want: Vec<(i64, i64)> = keys
            .iter()
            .copied()
            .filter(|&(kp, id)| {
                if whole {
                    within(&Datum::Int(kp), &range.lower, &range.upper)
                } else {
                    kp == p && within(&Datum::Int(id), &range.lower, &range.upper)
                }
            })
            .collect();
        let got: Vec<(i64, i64)> = ModelStore::scan_pk_range_iter(&tx, &s, &range, None)
            .unwrap()
            .map(|x| match x.unwrap().1.as_slice() {
                [Datum::Int(a), Datum::Int(b), ..] => (*a, *b),
                other => panic!("{other:?}"),
            })
            .collect();
        prop_assert_eq!(got, want);
    }
}

fn row(id: i64, a: Option<i64>, b: &str) -> Vec<Datum> {
    vec![Datum::Int(0), Datum::Int(id), int(a), Datum::Text(b.into())]
}

fn ids(rows: Vec<Vec<Datum>>) -> Vec<Datum> {
    rows.into_iter().map(|r| r[1].clone()).collect()
}

// Composite index: leading column se barabari (find_by_index) pk order hi deta hai.
#[test]
fn leading_column_lookup_on_composite_index_is_in_pk_order() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    Catalog::create_table(&mut tx, table()).unwrap();
    let s = ModelStore::create_index_with(&mut tx, "t", "ab", &[("a", false), ("b", true)], false)
        .unwrap();
    for (id, b) in [(1, "a"), (2, "c"), (3, "b")] {
        ModelStore::insert_row(&mut tx, &s, row(id, Some(7), b)).unwrap();
    }
    let got = ModelStore::find_by_index(&tx, &s, "ab", &Datum::Int(7)).unwrap();
    assert_eq!(ids(got), vec![Datum::Int(1), Datum::Int(2), Datum::Int(3)]);
}

// Unique index: duplicate mana, apni row dobara likhna theek, Null kai baar, delete se value khaali.
#[test]
fn unique_index_rules() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    Catalog::create_table(&mut tx, table()).unwrap();
    let s = ModelStore::create_index_with(&mut tx, "t", "u", &[("a", false)], true).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(1, Some(5), "x")).unwrap();
    let dup = ModelStore::insert_row(&mut tx, &s, row(2, Some(5), "y"));
    assert!(
        matches!(dup, Err(ModelError::UniqueViolation(_))),
        "{dup:?}"
    );
    // fail statement ne kuch nahi likha (row bhi nahi)
    assert!(
        ModelStore::get_row(&tx, &s, &[Datum::Int(0), Datum::Int(2)])
            .unwrap()
            .is_none()
    );
    ModelStore::upsert_row(&mut tx, &s, row(1, Some(5), "z")).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(3, None, "n")).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(4, None, "n")).unwrap();
    assert_eq!(ModelStore::index_entry_count(&tx, &s, "u").unwrap(), 3);
    // update se kisi aur ki value lena bhi mana
    ModelStore::insert_row(&mut tx, &s, row(5, Some(9), "q")).unwrap();
    let steal = ModelStore::upsert_row(&mut tx, &s, row(5, Some(5), "q"));
    assert!(matches!(steal, Err(ModelError::UniqueViolation(_))));
    // value badalne / row hatane se purani value khaali
    ModelStore::upsert_row(&mut tx, &s, row(1, Some(6), "z")).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(2, Some(5), "y")).unwrap();
    ModelStore::delete_row(&mut tx, &s, &[Datum::Int(0), Datum::Int(2)]).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(6, Some(5), "w")).unwrap();
    assert_eq!(
        ids(ModelStore::find_by_index(&tx, &s, "u", &Datum::Int(5)).unwrap()),
        vec![Datum::Int(6)]
    );
}

// Do concurrent transactions ek hi value: dono ko commit nahi milta.
#[test]
fn concurrent_transactions_cannot_both_take_a_unique_value() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    Catalog::create_table(&mut tx, table()).unwrap();
    let s = ModelStore::create_index_with(&mut tx, "t", "u", &[("b", false)], true).unwrap();
    tx.commit().unwrap();
    let (mut a, mut b) = (m.begin(), m.begin());
    ModelStore::insert_row(&mut a, &s, row(1, None, "neo")).unwrap();
    ModelStore::insert_row(&mut b, &s, row(2, None, "neo")).unwrap();
    a.commit().unwrap();
    assert!(b.commit().is_err());
    let mut c = m.begin();
    let again = ModelStore::insert_row(&mut c, &s, row(2, None, "neo"));
    assert!(matches!(again, Err(ModelError::UniqueViolation(_))));
}

// Maujooda data mein duplicate ho to unique index banta hi nahi, aur kuch nahi likha jaata.
#[test]
fn unique_index_on_duplicate_data_fails_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let mut tx = m.begin();
    let s = Catalog::create_table(&mut tx, table()).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(1, Some(1), "x")).unwrap();
    ModelStore::insert_row(&mut tx, &s, row(2, Some(1), "y")).unwrap();
    let out = ModelStore::create_index_with(&mut tx, "t", "u", &[("a", false)], true);
    assert!(
        matches!(out, Err(ModelError::UniqueViolation(_))),
        "{out:?}"
    );
    assert!(Catalog::get_table(&tx, "t")
        .unwrap()
        .unwrap()
        .indexes
        .is_empty());
    // (a, b) par duplicate nahi: ban jaata hai
    ModelStore::create_index_with(&mut tx, "t", "u", &[("a", false), ("b", false)], true).unwrap();
}

// Catalog format: purana (v1) schema padha jaata hai; naye index features par hi v2 likha jaata hai.
#[test]
fn catalog_reads_v1_and_writes_v2_only_for_new_index_features() {
    // v1 bytes haath se: index mein sirf name / col / id (Day 51 tak ka format)
    let old = br#"{"id":1,"name":"t","model":"Relational","columns":[{"name":"p","ty":"Int","nullable":false},{"name":"a","ty":"Int","nullable":true}],"primary_key":[0],"partition_key":[],"clustering_key":[],"vector_cols":[],"indexes":[{"name":"a","col":1,"id":2}]}"#;
    let mut bytes = vec![1u8];
    bytes.extend_from_slice(old);
    let mut s = decode_schema(&Bytes::from(bytes)).unwrap();
    assert_eq!(
        s.indexes,
        vec![IndexDef {
            name: "a".into(),
            col: 1,
            id: 2,
            more: vec![],
            desc: vec![],
            unique: false
        }]
    );
    assert_eq!(encode_schema(&s).unwrap()[0], 1);
    for change in 0..3 {
        let mut s2 = s.clone();
        match change {
            0 => s2.indexes[0].more = vec![0],
            1 => s2.indexes[0].desc = vec![true],
            _ => s2.indexes[0].unique = true,
        }
        let out = encode_schema(&s2).unwrap();
        assert_eq!(out[0], 2);
        assert_eq!(decode_schema(&Bytes::from(out)).unwrap(), s2);
    }
    // anjaana version ab bhi error
    s.name = "x".into();
    let mut out = encode_schema(&s).unwrap();
    out[0] = 9; // 3 = inverted index (Day 55), 4 = recall target (Day 60), 5 = quantization (Day 62), 6 = partition (Day 63), 7 = IVF (Day 64), 8 = DiskANN (Day 65)
    assert!(decode_schema(&Bytes::from(out)).is_err());
}
