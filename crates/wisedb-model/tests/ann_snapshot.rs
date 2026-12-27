//! HNSW search transaction ke snapshot par sahi rahe, jab graph us se aage (naye commits) ya peeche (delta) ho.
//!
//! Kasauti usi snapshot ka brute force. Vectors ek seedhi line par hain: wahan graph khud exact chalta hai, isliye har
//! farq snapshot wali galti hai, recall ki nahi.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use wisedb_model::{
    CheckedOptions, ColType, ColumnDef, DataModel, Datum, Filter, HnswSettings, HybridHit,
    HybridOptions, HybridStrategy, Metric, ModelDb, ModelError, ModelTxn, Quantization,
    TableSchema, VectorColDef,
};
use wisedb_storage::{MvccDb, WorkMem};
use wisedb_txn::TxnManager;

const DIM: usize = 4;
const K: usize = 5;
// Beam. Jo rows hatengi unki ginti is se zyada rakhi hai.
const EF: usize = 16;
const ROWS: i64 = 1_200;

fn open(dir: &Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(3_600));
    db
}

fn create(db: &Arc<ModelDb>, quantization: Quantization, partition: Option<usize>) -> TableSchema {
    let column = |name: &str, ty| ColumnDef {
        name: name.into(),
        ty,
        nullable: false,
    };
    let mut t = db.begin();
    let s = t
        .create_table(TableSchema {
            durability: None,
            id: 0,
            name: "docs".into(),
            model: DataModel::Relational,
            columns: vec![
                column("id", ColType::Int),
                column("side", ColType::Int),
                column("emb", ColType::Vector { dim: DIM as u16 }),
            ],
            primary_key: vec![0],
            partition_key: vec![],
            clustering_key: vec![],
            vector_cols: vec![VectorColDef {
                col: 2,
                dim: DIM as u16,
                metric: Metric::L2,
                index_id: 0,
                hnsw: Some(HnswSettings {
                    m: Some(8),
                    quantization,
                    partition,
                    ..HnswSettings::default()
                }),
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

fn at(x: f32) -> Vec<f32> {
    vec![x; DIM]
}

// Do hisse (`side`), dono poori line par.
fn row(id: i64, x: f32) -> Vec<Datum> {
    vec![Datum::Int(id), Datum::Int(id % 2), Datum::Vector(at(x))]
}

fn put(t: &mut ModelTxn, s: &TableSchema, rows: impl IntoIterator<Item = (i64, f32)>) {
    for (id, x) in rows {
        t.upsert_row(s, row(id, x)).unwrap();
    }
}

fn commit(db: &Arc<ModelDb>, change: impl FnOnce(&mut ModelTxn)) {
    let mut t = db.begin();
    change(&mut t);
    t.commit().unwrap();
}

type Hit = (i64, u32);

fn hits(found: &[HybridHit]) -> Vec<Hit> {
    let id = |h: &HybridHit| match h.row[0] {
        Datum::Int(i) => i,
        _ => unreachable!(),
    };
    found
        .iter()
        .map(|h| (id(h), h.distance.to_bits()))
        .collect()
}

// `x` 0 ke sabse paas wali rows, har raaste se, is snapshot ke brute force ke barabar.
fn assert_exact(t: &ModelTxn, s: &TableSchema, what: &str) {
    let q = at(0.0);
    let plain = |found: Vec<wisedb_model::VectorHit>| -> Vec<Hit> {
        let id = |pk: &[Datum]| match pk[0] {
            Datum::Int(i) => i,
            _ => unreachable!(),
        };
        found
            .iter()
            .map(|h| (id(&h.pk), h.distance.to_bits()))
            .collect()
    };
    let all = plain(t.vector_search(s, "emb", &q, 100_000).unwrap());
    let want = |keep: &dyn Fn(i64) -> bool| -> Vec<Hit> {
        let kept = all.iter().filter(|h| keep(h.0));
        kept.take(K).copied().collect()
    };
    let mut wrong = Vec::new();
    let mut expect = |way: &str, got: Vec<Hit>, want: Vec<Hit>| {
        if got != want {
            let ids = |h: Vec<Hit>| h.into_iter().map(|h| h.0).collect::<Vec<_>>();
            wrong.push(format!("{way}: {:?}, chahiye {:?}", ids(got), ids(want)));
        }
    };
    let ann = t.vector_search_ann(s, "emb", &q, K, EF).unwrap();
    expect("ann", plain(ann), want(&|_| true));

    let even: Vec<Vec<Datum>> = (0..20_000)
        .step_by(2)
        .map(|i| vec![Datum::Int(i)])
        .collect();
    for strategy in [HybridStrategy::FilteredAnn, HybridStrategy::Acorn] {
        let opts = HybridOptions {
            ef: EF,
            prefilter_threshold: 0,
            strategy,
        };
        let run = |filter: &Filter| {
            let found = t.hybrid_search(s, "emb", &q, K, filter, &opts).unwrap();
            hits(&found.hits)
        };
        let way = format!("{strategy:?}");
        expect(&way, run(&Filter::None), want(&|_| true));
        let found = run(&Filter::PkIn(even.clone()));
        expect(&format!("{way} + filter"), found, want(&|i| i % 2 == 0));
    }

    for partition in [None, s.vector_cols[0].hnsw.unwrap().partition] {
        let opts = CheckedOptions {
            ef: EF,
            share: if partition.is_some() { 1.0 } else { 0.5 },
            partition: partition.map(|_| Datum::Int(0)),
        };
        let test = |r: &[Datum]| Ok::<_, ModelError>(r[1] == Datum::Int(0));
        let mut work = WorkMem::unlimited();
        let found = t.checked_search(s, "emb", &q, K, &opts, test, &mut work);
        // `None` = saaf inkaar (list wala raasta chalega): galat jawab nahi.
        if let Some(found) = found.unwrap() {
            let way = format!("checked {:?}", found.strategy);
            expect(&way, hits(&found.hits), want(&|i| i % 2 == 0));
        }
    }
    assert!(wrong.is_empty(), "{what}:\n{}", wrong.join("\n"));
}

// Har tarah ka graph: aam, codes wala, partition wala. `ROWS` rows graph mein.
fn on_every_graph(test: impl Fn(&Arc<ModelDb>, &TableSchema, &str)) {
    for (kind, partition) in [
        (Quantization::None, None),
        (Quantization::Sq8, None),
        (Quantization::None, Some(1)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        let s = create(&db, kind, partition);
        commit(&db, |t| put(t, &s, (0..ROWS).map(|i| (i, i as f32))));
        let what = format!("{kind:?}, partition {partition:?}");
        db.begin()
            .vector_search_ann(&s, "emb", &at(0.0), 1, EF)
            .unwrap();
        db.wait_ann_indexed();
        assert_exact(&db.begin(), &s, &format!("{what}: build"));
        test(&db, &s, &what);
    }
}

// Data ke doosre sire par. (Isse bahut aage Sq8 codes ki seema toot-ti hai aur Acorn walk bhatakta hai: alag, purani kami.)
fn away(ids: std::ops::Range<i64>) -> impl Iterator<Item = (i64, f32)> {
    ids.map(|i| (i, 1_150.0 + i as f32 / 2.0))
}

// Query ke paas wali 100 rows door chali gayin, par graph mein (indexer ruka) purani jagah par hain.
#[test]
fn rows_that_moved_in_the_delta_do_not_fill_the_beam() {
    on_every_graph(|db, s, what| {
        db.pause_ann_indexer(true);
        commit(db, |t| put(t, s, away(0..100)));
        assert_exact(&db.begin(), s, what);
        commit(db, |t| {
            for i in 100..200 {
                t.delete_row(s, &[Datum::Int(i)]).unwrap();
            }
        });
        assert_exact(&db.begin(), s, &format!("{what}, delete"));
        db.pause_ann_indexer(false);
        db.wait_ann_indexed();
        assert_exact(&db.begin(), s, &format!("{what}, lagne ke baad"));
    });
}

#[test]
fn own_uncommitted_writes_do_not_fill_the_beam() {
    on_every_graph(|db, s, what| {
        let mut t = db.begin();
        put(&mut t, s, away(0..100));
        for i in 100..200 {
            t.delete_row(s, &[Datum::Int(i)]).unwrap();
        }
        assert_exact(&t, s, what);
        t.rollback();
        assert_exact(&db.begin(), s, &format!("{what}, rollback"));
    });
}

// Snapshot ke baad door wali rows paas aa gayin (graph mein paas, snapshot par door).
#[test]
fn rows_that_came_near_after_the_snapshot_do_not_fill_the_beam() {
    on_every_graph(|db, s, what| {
        let old = db.begin();
        commit(db, |t| {
            put(t, s, (900..1_000).map(|i| (i, 0.001 * i as f32)))
        });
        db.wait_ann_indexed();
        assert_exact(&old, s, what);
        assert_exact(&db.begin(), s, &format!("{what}, naya snapshot"));
    });
}

// Snapshot ko dikhne wali paas ki rows graph se ja chuki hain (delete aur update dono).
#[test]
fn an_old_snapshot_still_finds_rows_that_left_the_graph() {
    on_every_graph(|db, s, what| {
        let old = db.begin();
        commit(db, |t| {
            for i in 0..50 {
                t.delete_row(s, &[Datum::Int(i)]).unwrap();
            }
            put(t, s, away(50..100));
        });
        db.wait_ann_indexed();
        assert_exact(&old, s, what);
        // Lagbhag sab kuch hata: jawab chhota bhi nahi padna chahiye.
        commit(db, |t| {
            for i in 100..ROWS {
                t.delete_row(s, &[Datum::Int(i)]).unwrap();
            }
        });
        db.wait_ann_indexed();
        assert_exact(&old, s, &format!("{what}, sab delete"));
        assert_exact(&db.begin(), s, &format!("{what}, naya snapshot"));
    });
}

// Itne badlav ki unki list yaad nahi rehti, aur phir poora naya graph: tab bhi purana snapshot sahi.
#[test]
fn a_snapshot_too_old_to_track_is_still_exact() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Quantization::None, None);
    commit(&db, |t| put(t, &s, (0..ROWS).map(|i| (i, i as f32))));
    assert_exact(&db.begin(), &s, "build");
    let old = db.begin();
    commit(&db, |t| {
        for i in 0..100 {
            t.delete_row(&s, &[Datum::Int(i)]).unwrap();
        }
    });
    for round in 0..5 {
        let ids = 10_000 + round * 1_000..11_000 + round * 1_000;
        commit(&db, |t| put(t, &s, away(ids)));
    }
    db.wait_ann_indexed();
    assert_exact(&old, &s, "bahut badlav");
    assert!(db.clean_ann(s.vector_cols[0].index_id).is_ok());
    assert_exact(&old, &s, "cleanup ke baad");
    db.drop_ann_indexes();
    assert_exact(&old, &s, "naya graph");
    assert_exact(&db.begin(), &s, "naya snapshot");
}

// Graph purane snapshot ke baad bana, par beech mein kam badla: commit log bata deta hai kya, isliye index phir bhi kaam ka
// hai (`checked_search` inkaar nahi karti) aur jawab snapshot wala.
#[test]
fn a_graph_built_after_the_snapshot_is_still_usable() {
    on_every_graph(|db, s, what| {
        db.pause_ann_indexer(true); // log trim na ho
        let old = db.begin();
        commit(db, |t| {
            put(t, s, away(0..50));
            put(t, s, (900..950).map(|i| (i, 0.001 * i as f32)));
            for i in 50..100 {
                t.delete_row(s, &[Datum::Int(i)]).unwrap();
            }
        });
        db.drop_ann_indexes();
        assert_exact(&db.begin(), s, &format!("{what}, naya snapshot"));
        assert_exact(&old, s, what);
        let opts = CheckedOptions {
            ef: EF,
            share: 0.5,
            partition: None,
        };
        let test = |r: &[Datum]| Ok::<_, ModelError>(r[1] == Datum::Int(0));
        let mut work = WorkMem::unlimited();
        let found = old.checked_search(s, "emb", &at(0.0), K, &opts, test, &mut work);
        assert!(found.unwrap().is_some(), "{what}: inkaar");
    });
}

// Graph mein filter maanne wali ek hi row, baaki delta mein aur unse door: delta se bhari ginti use chhupa na de.
#[test]
fn new_rows_do_not_hide_a_filtered_search_that_fell_short() {
    on_every_graph(|db, s, what| {
        db.pause_ann_indexer(true);
        commit(db, |t| {
            put(t, s, (2_000..2_010).map(|i| (i, 9_000.0 + i as f32)));
        });
        let t = db.begin();
        let list = (2_000..2_010).chain([1_100, 1_110]);
        let filter = Filter::PkIn(list.map(|i| vec![Datum::Int(i)]).collect());
        for strategy in [HybridStrategy::FilteredAnn, HybridStrategy::Acorn] {
            let opts = HybridOptions {
                ef: 1,
                prefilter_threshold: 0,
                strategy,
            };
            let found = t.hybrid_search(s, "emb", &at(0.0), K, &filter, &opts);
            let got: Vec<i64> = hits(&found.unwrap().hits).iter().map(|h| h.0).collect();
            assert_eq!(got, [1_100, 1_110, 2_000, 2_001, 2_002], "{what}");
        }
    });
}

// Log trim nahi hua, par badlav itne ki sab nahi padhe jaate, aur asar wale sabse aakhir mein: aadhi list ko poora na maane.
#[test]
fn a_change_log_too_long_to_read_is_not_half_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, Quantization::None, None);
    commit(&db, |t| put(t, &s, (0..ROWS).map(|i| (i, i as f32))));
    db.pause_ann_indexer(true);
    let old = db.begin();
    commit(&db, |t| put(t, &s, away(10_000..14_200)));
    commit(&db, |t| {
        for i in 0..100 {
            t.delete_row(&s, &[Datum::Int(i)]).unwrap();
        }
    });
    db.drop_ann_indexes();
    assert_exact(&db.begin(), &s, "naya snapshot");
    assert_exact(&old, &s, "purana snapshot");
}
