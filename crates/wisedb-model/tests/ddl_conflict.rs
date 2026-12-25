//! DDL vs concurrent writers (decision 0042): index ban-te waqt chal raha writer index se chhoot na jaye.
//!
//! Har test do transactions ko haath se interleave karta hai: koi thread ya sleep nahi, order hamesha ek jaisa.

use std::sync::Arc;

use wisedb_model::{
    ColType, ColumnDef, ConflictMode, DataModel, Datum, HnswSettings, MergeKind, Metric, ModelDb,
    ModelError, ModelTxn, TableSchema, VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::{TxnError, TxnManager};

// Temp folder par naya database (ModelDb merge operator khud lagata hai).
fn open(dir: &std::path::Path) -> Arc<ModelDb> {
    // storage -> txn manager -> model layer
    ModelDb::new(TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap())
}

// Table (id pk, a Int, n Int, v Vector[2]).
fn table(name: &str) -> TableSchema {
    // ek column banane ka chhota helper
    let col = |name: &str, ty, nullable| ColumnDef {
        name: name.into(),
        ty,
        nullable,
    };
    TableSchema {
        id: 0,
        name: name.into(),
        model: DataModel::Relational,
        columns: vec![
            col("id", ColType::Int, false),
            col("a", ColType::Int, true),
            col("n", ColType::Int, true),
            col("v", ColType::Vector { dim: 2 }, true),
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: 3,
            dim: 2,
            metric: Metric::L2,
            index_id: 0,
            hnsw: None,
        }],
        indexes: vec![],
        inverted: vec![],
        clustering_desc: vec![],
        durability: None,
        conflict_mode: ConflictMode::Strict,
        default_ttl_secs: None,
    }
}

// Ek row: (id, a, n=0, v=[id,0]).
fn row(id: i64, a: i64) -> Vec<Datum> {
    vec![
        Datum::Int(id),
        Datum::Int(a),
        Datum::Int(0),
        Datum::Vector(vec![id as f32, 0.0]),
    ]
}

// Table banao aur `ids` wali rows daalo (a = id), sab commit.
fn setup(db: &Arc<ModelDb>, ids: &[i64]) -> TableSchema {
    let mut t = db.begin();
    let schema = t.create_table(table("t")).unwrap();
    for &id in ids {
        t.insert_row(&schema, row(id, id)).unwrap();
    }
    t.commit().unwrap();
    schema
}

// Is transaction ke snapshot ka taaza schema.
fn schema_of(t: &ModelTxn) -> TableSchema {
    t.get_table("t").unwrap().unwrap()
}

// Commit result "write conflict" hi hona chahiye.
fn assert_conflict<T: std::fmt::Debug>(out: Result<T, ModelError>) {
    assert!(
        matches!(out, Err(ModelError::Txn(TxnError::Conflict))),
        "conflict chahiye tha, mila {out:?}"
    );
}

// Index `a` se id-list (naye snapshot par).
fn ids_by_a(db: &Arc<ModelDb>, a: i64) -> Vec<Vec<Datum>> {
    let t = db.begin();
    let schema = schema_of(&t);
    t.find_by_index(&schema, "ix", &Datum::Int(a)).unwrap()
}

// Writer ne purana schema padha, DDL pehle commit hua: writer ko Conflict, warna uski row index se gayab.
#[test]
fn insert_committing_after_create_index_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1]);

    let mut writer = db.begin();
    let old = schema_of(&writer);
    writer.insert_row(&old, row(2, 2)).unwrap();

    let mut ddl = db.begin();
    ddl.create_index("t", "ix", "a").unwrap();
    ddl.commit().unwrap();

    assert_conflict(writer.commit());
    // retry naye schema se: row index mein aati hai
    let mut retry = db.begin();
    let new = schema_of(&retry);
    retry.insert_row(&new, row(2, 2)).unwrap();
    retry.commit().unwrap();
    assert_eq!(ids_by_a(&db, 2).len(), 1);
}

// DDL chal raha tha aur writer pehle commit ho gaya: backfill ne wo row nahi dekhi, to DDL ko Conflict.
#[test]
fn create_index_committing_after_insert_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1]);

    let mut ddl = db.begin();
    ddl.create_index("t", "ix", "a").unwrap();

    let mut writer = db.begin();
    let old = schema_of(&writer);
    writer.insert_row(&old, row(2, 2)).unwrap();
    writer.commit().unwrap();

    assert_conflict(ddl.commit());
    // retry: ab backfill dono rows dekhta hai
    let mut ddl = db.begin();
    ddl.create_index("t", "ix", "a").unwrap();
    ddl.commit().unwrap();
    assert_eq!(ids_by_a(&db, 2).len(), 1);
}

// Writer DDL se PEHLE shuru hua aur DDL ke snapshot se pehle commit nahi hua: update aur delete bhi wahi niyam.
#[test]
fn update_and_delete_race_with_create_index() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1, 2]);

    // update: DDL pehle commit
    let mut writer = db.begin();
    let old = schema_of(&writer);
    writer.upsert_row(&old, row(1, 10)).unwrap();
    let mut ddl = db.begin();
    ddl.create_index("t", "ix", "a").unwrap();
    ddl.commit().unwrap();
    assert_conflict(writer.commit());
    assert_eq!(ids_by_a(&db, 1).len(), 1);

    // delete: writer pehle commit, to DDL haarta hai (warna index mein bhoot entry)
    let mut ddl = db.begin();
    ddl.create_index("t", "ix_n", "n").unwrap();
    let mut writer = db.begin();
    let cur = schema_of(&writer);
    assert!(writer.delete_row(&cur, &[Datum::Int(2)]).unwrap());
    writer.commit().unwrap();
    assert_conflict(ddl.commit());
}

// Unique index: purane schema wala writer duplicate value nahi ghusa sakta, dono order mein.
#[test]
fn unique_index_cannot_be_bypassed() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1]);

    // DDL pehle commit
    let mut writer = db.begin();
    let old = schema_of(&writer);
    writer.insert_row(&old, row(2, 1)).unwrap();
    let mut ddl = db.begin();
    ddl.create_index_with("t", "ix", &[("a", false)], true)
        .unwrap();
    ddl.commit().unwrap();
    assert_conflict(writer.commit());
    assert_eq!(ids_by_a(&db, 1).len(), 1);

    // writer pehle commit
    let mut ddl = db.begin();
    ddl.create_index_with("t", "ix_n", &[("id", false)], true)
        .unwrap();
    let mut writer = db.begin();
    let cur = schema_of(&writer);
    writer.insert_row(&cur, row(3, 3)).unwrap();
    writer.commit().unwrap();
    assert_conflict(ddl.commit());
}

// Merge write purane schema se validate hua; us column par index ban gaya to merge commit nahi ho sakta.
#[test]
fn merge_validated_against_old_schema_conflicts_with_create_index() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1]);
    let change = [(1usize, MergeKind::AddInt, Datum::Int(5))];

    // DDL pehle commit
    let mut writer = db.begin();
    let old = schema_of(&writer);
    writer.merge_row(&old, &[Datum::Int(1)], &change).unwrap();
    let mut ddl = db.begin();
    ddl.create_index("t", "ix", "a").unwrap();
    ddl.commit().unwrap();
    assert_conflict(writer.commit());
    assert_eq!(ids_by_a(&db, 1).len(), 1);

    // merge pehle commit: backfill ne purani value dekhi thi, to DDL haarta hai
    let mut ddl = db.begin();
    ddl.create_index("t", "ix_n", "n").unwrap();
    let mut writer = db.begin();
    let cur = schema_of(&writer);
    let change = [(2usize, MergeKind::AddInt, Datum::Int(5))];
    writer.merge_row(&cur, &[Datum::Int(1)], &change).unwrap();
    writer.commit().unwrap();
    assert_conflict(ddl.commit());
}

// Writers aapas mein (merge aur alag rows) kabhi nahi takraate, aur doosri table ka DDL bhi unhe nahi rokta.
#[test]
fn writers_do_not_conflict_with_each_other_or_other_tables_ddl() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let schema = setup(&db, &[1]);
    let change = [(2usize, MergeKind::AddInt, Datum::Int(1))];
    let mut t = db.begin();
    t.create_table(table("u")).unwrap();
    t.commit().unwrap();

    let mut a = db.begin();
    let mut b = db.begin();
    let mut c = db.begin();
    a.merge_row(&schema, &[Datum::Int(1)], &change).unwrap();
    b.merge_row(&schema, &[Datum::Int(1)], &change).unwrap();
    c.insert_row(&schema, row(7, 7)).unwrap();
    let mut ddl = db.begin();
    ddl.create_index("u", "ix", "a").unwrap();
    ddl.commit().unwrap();
    a.commit().unwrap();
    b.commit().unwrap();
    c.commit().unwrap();

    let t = db.begin();
    let got = t.get_row(&schema, &[Datum::Int(1)]).unwrap().unwrap();
    assert_eq!(got[2], Datum::Int(2));
}

// DDL ke baad shuru hua writer purane DDL se takraata nahi.
#[test]
fn writer_started_after_ddl_commits() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1]);
    let mut ddl = db.begin();
    ddl.create_index("t", "ix", "a").unwrap();
    ddl.commit().unwrap();

    let mut writer = db.begin();
    let new = schema_of(&writer);
    writer.insert_row(&new, row(2, 2)).unwrap();
    writer.commit().unwrap();
    assert_eq!(ids_by_a(&db, 2).len(), 1);
}

// SetConflictMode: LWW writer ka "check mat karo" schema badalne ke baad nahi chalta.
#[test]
fn set_conflict_mode_invalidates_open_writers() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1]);
    let mut t = db.begin();
    t.set_conflict_mode("t", ConflictMode::LastWriterWins)
        .unwrap();
    t.commit().unwrap();

    let mut writer = db.begin();
    let old = schema_of(&writer);
    writer.upsert_row(&old, row(1, 50)).unwrap();
    let mut ddl = db.begin();
    ddl.set_conflict_mode("t", ConflictMode::Strict).unwrap();
    ddl.commit().unwrap();
    assert_conflict(writer.commit());

    // koi backfill nahi: pehle commit hue writer se SetConflictMode fail nahi hota
    let mut ddl = db.begin();
    ddl.set_conflict_mode("t", ConflictMode::LastWriterWins)
        .unwrap();
    let mut writer = db.begin();
    let cur = schema_of(&writer);
    writer.upsert_row(&cur, row(1, 51)).unwrap();
    writer.commit().unwrap();
    ddl.commit().unwrap();
}

// DROP TABLE ke saath chal rahi insert anaath row nahi chhod sakti.
#[test]
fn drop_table_and_insert_cannot_both_commit() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let schema = setup(&db, &[1]);

    // drop pehle
    let mut writer = db.begin();
    writer.insert_row(&schema, row(2, 2)).unwrap();
    let mut ddl = db.begin();
    ddl.drop_table("t").unwrap();
    ddl.commit().unwrap();
    assert_conflict(writer.commit());

    // writer pehle
    let mut t = db.begin();
    let schema = t.create_table(table("t")).unwrap();
    t.commit().unwrap();
    let mut ddl = db.begin();
    ddl.drop_table("t").unwrap();
    let mut writer = db.begin();
    writer.insert_row(&schema, row(2, 2)).unwrap();
    writer.commit().unwrap();
    assert_conflict(ddl.commit());
}

// Vector index (ANN) banna: pehle commit hua writer DDL ko nahi rokta, aur uska vector search mein milta hai.
#[test]
fn enable_ann_keeps_concurrent_vectors() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    setup(&db, &[1]);

    let mut ddl = db.begin();
    ddl.enable_ann("t", "v", HnswSettings::default()).unwrap();
    let mut writer = db.begin();
    let cur = schema_of(&writer);
    writer.insert_row(&cur, row(9, 9)).unwrap();
    writer.commit().unwrap();
    ddl.commit().unwrap();

    let t = db.begin();
    let schema = schema_of(&t);
    let hits = t
        .vector_search_ann(&schema, "v", &[9.0, 0.0], 1, 16)
        .unwrap();
    assert_eq!(hits[0].pk, vec![Datum::Int(9)]);
}

// Snapshot restore (Raft) bhi schema badlav hai: usse pehle ka khula writer commit nahi kar sakta.
#[test]
fn restore_data_invalidates_open_writers() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let schema = setup(&db, &[1]);
    let (entries, _) = db.dump_data(b"m").unwrap();

    let mut writer = db.begin();
    writer.insert_row(&schema, row(2, 2)).unwrap();
    db.restore_data(&entries, &[]).unwrap();
    assert_conflict(writer.commit());
}

// Ek hi transaction mein DDL + write (atomic batch / Raft apply jaisa): khud se takraav nahi.
#[test]
fn ddl_and_writes_in_one_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let mut t = db.begin();
    let schema = t.create_table(table("t")).unwrap();
    t.insert_row(&schema, row(1, 1)).unwrap();
    let schema = t.create_index("t", "ix", "a").unwrap();
    t.insert_row(&schema, row(2, 2)).unwrap();
    t.commit().unwrap();
    assert_eq!(ids_by_a(&db, 2).len(), 1);
}

// Asli threads: writers chalte hue index banta hai. Schedule kuch bhi ho, aakhir mein index mein har row honi chahiye
// (guard ka check se record tak atomic hona yahin parkha jaata hai). Koi sleep nahi; DDL conflict par retry.
#[test]
fn index_stays_complete_under_concurrent_inserts() {
    const WRITERS: i64 = 4;
    const ROWS: i64 = 50;
    for _ in 0..5 {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        setup(&db, &[]);
        let start = std::sync::Barrier::new(WRITERS as usize + 1);
        std::thread::scope(|scope| {
            for w in 0..WRITERS {
                let (db, start) = (&db, &start);
                scope.spawn(move || {
                    start.wait();
                    for i in 0..ROWS {
                        // conflict sirf DDL se aa sakta hai: naye snapshot par dobara
                        loop {
                            let mut t = db.begin();
                            let schema = schema_of(&t);
                            t.insert_row(&schema, row(w * ROWS + i, 1)).unwrap();
                            match t.commit() {
                                Ok(_) => break,
                                Err(ModelError::Txn(TxnError::Conflict)) => {}
                                Err(e) => panic!("{e}"),
                            }
                        }
                    }
                });
            }
            start.wait();
            loop {
                let mut ddl = db.begin();
                ddl.create_index("t", "ix", "a").unwrap();
                match ddl.commit() {
                    Ok(_) => break,
                    Err(ModelError::Txn(TxnError::Conflict)) => {}
                    Err(e) => panic!("{e}"),
                }
            }
        });
        assert_eq!(ids_by_a(&db, 1).len(), (WRITERS * ROWS) as usize);
    }
}
