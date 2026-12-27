//! Day 68: chalte database ka poora data ek checkpoint se badalna. Chalti transactions, commit ts, TTL, aur vector graphs.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, HnswSettings, IvfSettings, Metric, ModelDb, ModelError,
    TableSchema, VectorColDef,
};
use wisedb_storage::{MvccDb, StagedCheckpoint};
use wisedb_txn::{TxnError, TxnManager};

const DIM: u16 = 4;

fn open(dir: &Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(3_600));
    db
}

fn items(db: &Arc<ModelDb>) -> TableSchema {
    items_with(db, None)
}

// IVF index (Day 64) bhi usi `ann/` folder aur slot mein rehta hai.
fn ivf() -> Option<HnswSettings> {
    Some(HnswSettings {
        ivf: Some(IvfSettings {
            nlist: Some(4),
            nprobe: None,
        }),
        ..HnswSettings::default()
    })
}

fn items_with(db: &Arc<ModelDb>, settings: Option<HnswSettings>) -> TableSchema {
    let column = |name: &str, ty, nullable| ColumnDef {
        name: name.into(),
        ty,
        nullable,
    };
    let mut t = db.begin();
    let s = t
        .create_table(TableSchema {
            durability: None,
            id: 0,
            name: "items".into(),
            model: DataModel::Relational,
            columns: vec![
                column("id", ColType::Int, false),
                column("emb", ColType::Vector { dim: DIM }, true),
            ],
            primary_key: vec![0],
            partition_key: vec![],
            clustering_key: vec![],
            vector_cols: vec![VectorColDef {
                col: 1,
                dim: DIM,
                metric: Metric::L2,
                index_id: 0,
                hnsw: settings,
            }],
            indexes: vec![],
            inverted: vec![],
            clustering_desc: vec![],
            conflict_mode: Default::default(),
            default_ttl_secs: None,
        })
        .unwrap();
    t.commit().unwrap();
    s
}

fn put(db: &Arc<ModelDb>, s: &TableSchema, id: i64, x: f32) {
    let mut t = db.begin();
    t.upsert_row(s, vec![Datum::Int(id), Datum::Vector(vec![x; 4])])
        .unwrap();
    t.commit().unwrap();
}

fn nearest(db: &Arc<ModelDb>, s: &TableSchema, x: f32) -> i64 {
    let hits = db
        .begin()
        .vector_search_ann(s, "emb", &[x; 4], 1, 32)
        .unwrap();
    match hits[0].pk[0] {
        Datum::Int(i) => i,
        _ => unreachable!(),
    }
}

fn rows(db: &Arc<ModelDb>) -> Vec<(Vec<u8>, Vec<u8>)> {
    db.dump_data(b"none").unwrap().0
}

// `from` ka checkpoint `work` mein bana kar `to` par lagao.
fn copy(from: &Arc<ModelDb>, to: &Arc<ModelDb>, work: &Path) {
    let ann = work.join("ann");
    let cut = from.begin_checkpoint(&ann).unwrap();
    cut.write_to(&work.join("db")).unwrap();
    let staged = StagedCheckpoint::open(&work.join("db")).unwrap();
    let ready = to.prepare_checkpoint(staged).unwrap();
    to.install_checkpoint(ready, &ann).unwrap();
}

fn replaced<T>(r: Result<T, ModelError>) -> bool {
    matches!(r, Err(ModelError::Txn(TxnError::Replaced)))
}

#[test]
fn running_transactions_see_the_old_data_or_an_error_never_a_mix() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (open(&tmp.path().join("a")), open(&tmp.path().join("b")));
    let mut t = a.begin();
    for i in 0..500u32 {
        t.kv_put(&i.to_be_bytes(), b"new").unwrap();
    }
    t.commit().unwrap();
    let mut t = b.begin();
    for i in 0..500u32 {
        t.kv_put(&i.to_be_bytes(), b"old").unwrap();
    }
    t.commit().unwrap();

    let reader = b.begin();
    let mut writer = b.begin();
    writer.kv_put(b"stray", b"x").unwrap();
    let mut open_scan = reader.raw().scan(&[0], &[0x20]).unwrap();
    let first = open_scan.next().unwrap().unwrap();
    copy(&a, &b, &tmp.path().join("work"));
    // Khula scan apna purana data poora deta hai.
    let rest: Vec<_> = open_scan.map(Result::unwrap).collect();
    assert_eq!(rest.len() + 1, 500);
    assert!([first]
        .iter()
        .chain(&rest)
        .all(|(_, v)| v.ends_with(b"old")));
    // Naya read naya data nahi, error deta hai; commit bhi.
    assert!(replaced(reader.kv_get(&0u32.to_be_bytes())));
    let raw = reader.raw();
    for scan in [raw.scan(&[0], &[0x20]), raw.scan_values(&[0], &[0x20])] {
        assert!(matches!(scan, Err(TxnError::Replaced)));
    }
    assert!(replaced(writer.commit().map(|_| ())));
    assert_eq!(rows(&b), rows(&a));
    let t = b.begin();
    assert_eq!(t.kv_get(b"stray").unwrap(), None);
    assert_eq!(t.kv_get(&7u32.to_be_bytes()).unwrap().unwrap(), b"new");
}

// Commit ts dono taraf se aage: jis node ka ts bada ho ya chhota, install ke baad bhi peeche nahi jaata aur restart bhi sahi.
#[test]
fn commit_timestamps_never_go_back() {
    for (from, to) in [(5, 60), (60, 5)] {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (open(&tmp.path().join("a")), open(&tmp.path().join("b")));
        for (db, n) in [(&a, from), (&b, to)] {
            for i in 0..n {
                let mut t = db.begin();
                t.kv_put(b"k", format!("{i}").as_bytes()).unwrap();
                t.commit().unwrap();
            }
        }
        let last = a
            .manager()
            .last_committed()
            .max(b.manager().last_committed());
        copy(&a, &b, &tmp.path().join("work"));
        let want = format!("{}", from - 1).into_bytes();
        assert_eq!(b.begin().kv_get(b"k").unwrap().unwrap(), want);
        let mut t = b.begin();
        t.kv_put(b"k", b"after").unwrap();
        assert!(t.commit().unwrap() > last);
        // GC purane versions hataye to bhi sabse naya hi dikhe.
        b.manager().engine().inner().compact_all().unwrap();
        assert_eq!(b.begin().kv_get(b"k").unwrap().unwrap(), b"after");
        drop(b);
        let b = open(&tmp.path().join("b"));
        assert_eq!(b.begin().kv_get(b"k").unwrap().unwrap(), b"after");
        let mut t = b.begin();
        t.kv_put(b"k", b"again").unwrap();
        t.commit().unwrap();
        assert_eq!(b.begin().kv_get(b"k").unwrap().unwrap(), b"again");
    }
}

// Dono nodes par wahi index id, wahi epoch (0), alag vectors: purana graph (RAM ya file) naye data par kabhi na chale.
#[test]
fn an_old_vector_graph_never_answers_for_the_new_data() {
    for settings in [None, ivf()] {
        old_vector_graph_never_answers_for_the_new_data(settings);
    }
}

fn old_vector_graph_never_answers_for_the_new_data(settings: Option<HnswSettings>) {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (open(&tmp.path().join("a")), open(&tmp.path().join("b")));
    let (sa, sb) = (items_with(&a, settings), items_with(&b, settings));
    assert_eq!(sa.vector_cols[0].index_id, sb.vector_cols[0].index_id);
    let id = sa.vector_cols[0].index_id;
    for i in 0..60 {
        put(&a, &sa, i, i as f32);
        // B par ulta: row 0 door, row 59 paas. Aur zyada commits, taaki uski graph file ka ts bhi naye data se peeche na ho.
        put(&b, &sb, i, (59 - i) as f32);
    }
    assert_eq!((nearest(&a, &sa, 0.0), nearest(&b, &sb, 0.0)), (0, 59));
    assert!(a.checkpoint_ann(id).unwrap() && b.checkpoint_ann(id).unwrap());
    // File ke baad ke badlav log mein: naye node par bhi lagne chahiye.
    put(&a, &sa, 100, -5.0);
    copy(&a, &b, &tmp.path().join("work"));
    assert_eq!(nearest(&b, &sa, 0.0), 0);
    assert_eq!(nearest(&b, &sa, -5.0), 100);
    assert_eq!(
        b.ann_stats().loads,
        1,
        "graph file saath aayi: poora build nahi"
    );
    // Aage ke badlav indexer lagata hai.
    put(&b, &sa, 101, -50.0);
    b.wait_ann_indexed();
    assert_eq!(nearest(&b, &sa, -50.0), 101);
    drop(b);
    let b = open(&tmp.path().join("b"));
    assert_eq!((nearest(&b, &sa, 0.0), nearest(&b, &sa, -50.0)), (0, 101));
}

// Sender ke paas graph file nahi: receiver ki purani file phir bhi kaam nahi aani chahiye.
#[test]
fn a_stale_graph_file_is_removed_even_when_none_arrives() {
    for settings in [None, ivf()] {
        stale_graph_file_is_removed_even_when_none_arrives(settings);
    }
}

fn stale_graph_file_is_removed_even_when_none_arrives(settings: Option<HnswSettings>) {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (open(&tmp.path().join("a")), open(&tmp.path().join("b")));
    let (sa, sb) = (items_with(&a, settings), items_with(&b, settings));
    for i in 0..60 {
        put(&b, &sb, i, (59 - i) as f32);
    }
    assert_eq!(nearest(&b, &sb, 0.0), 59);
    assert!(b.checkpoint_ann(sb.vector_cols[0].index_id).unwrap());
    // A ke commits zyada: B ki file ka ts "purana par maanya" lagta.
    for i in 0..100 {
        put(&a, &sa, i % 60, (i % 60) as f32);
    }
    copy(&a, &b, &tmp.path().join("work"));
    assert_eq!(nearest(&b, &sa, 0.0), 0);
    assert_eq!(b.ann_stats().loads, 0);
}

#[test]
fn ttl_and_expiry_come_with_the_checkpoint() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (open(&tmp.path().join("a")), open(&tmp.path().join("b")));
    let s = items(&a);
    let mut t = a.begin_at_time(1_000);
    t.insert_row_with_ttl(&s, vec![Datum::Int(1), Datum::Null], Some(10))
        .unwrap();
    t.commit().unwrap();
    copy(&a, &b, &tmp.path().join("work"));
    let seen = |now| b.begin_at_time(now).get_row(&s, &[Datum::Int(1)]).unwrap();
    assert!(seen(1_009).is_some());
    assert!(seen(1_010).is_none());
}

// Baar-baar install, saath mein padhne aur likhne wale: har transaction ko ek hi generation ka poora data dikhe.
#[test]
fn installs_race_with_readers_and_writers() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (open(&tmp.path().join("a")), open(&tmp.path().join("b")));
    let fill = |db: &Arc<ModelDb>, tag: u32| {
        let mut t = db.begin();
        for i in 0..50u32 {
            t.kv_put(&i.to_be_bytes(), &tag.to_be_bytes()).unwrap();
        }
        t.commit().unwrap();
    };
    fill(&a, 0);
    fill(&b, 0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for writer in [false, false, true, true] {
            let (b, stop) = (&b, &stop);
            scope.spawn(move || {
                let mut n = 0u32;
                while !stop.load(Ordering::SeqCst) {
                    n += 1;
                    let mut t = b.begin();
                    if writer {
                        t.kv_put(&(1_000 + n % 7).to_be_bytes(), b"noise").unwrap();
                        match t.commit() {
                            Ok(_) => {}
                            Err(ModelError::Txn(TxnError::Replaced | TxnError::Conflict)) => {}
                            Err(e) => panic!("{e}"),
                        }
                        continue;
                    }
                    let mut seen = Vec::new();
                    for i in 0..50u32 {
                        match t.kv_get(&i.to_be_bytes()) {
                            Ok(v) => seen.push(v.unwrap()),
                            Err(e) => {
                                assert!(replaced::<()>(Err(e)));
                                break;
                            }
                        }
                    }
                    assert!(
                        seen.windows(2).all(|w| w[0] == w[1]),
                        "mila-jula data: {seen:?}"
                    );
                }
            });
        }
        for tag in 1..=15u32 {
            fill(&a, tag);
            copy(&a, &b, &tmp.path().join(format!("work{tag}")));
            let got = b.begin().kv_get(&0u32.to_be_bytes()).unwrap().unwrap();
            assert_eq!(got, tag.to_be_bytes());
        }
        stop.store(true, Ordering::SeqCst);
    });
}
