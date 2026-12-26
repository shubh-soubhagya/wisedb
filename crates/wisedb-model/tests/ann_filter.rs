//! Day 63: filter ke saath vector search. Kasauti har jagah: poori table par naive filter + sort (usi snapshot se).

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use wisedb_model::catalog::{decode_schema, encode_schema};
use wisedb_model::merge::check_merge;
use wisedb_model::vector::distance;
use wisedb_model::{
    prefilter_threshold, CheckedOptions, ColType, ColumnDef, DataModel, Datum, Filter,
    FilterEstimate, HnswSettings, HybridHit, HybridOptions, HybridStrategy, MergeKind, Metric,
    ModelDb, ModelError, ModelTxn, Quantization, TableSchema, VectorColDef,
};
use wisedb_storage::{MvccDb, WorkMem};
use wisedb_txn::TxnManager;

const DIM: usize = 16;
const TEAM: usize = 1;
const N: usize = 2;
const EMB: usize = 3;

fn open(dir: &Path) -> Arc<ModelDb> {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir).unwrap())).unwrap();
    let db = ModelDb::new(mgr);
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(3_600));
    db
}

fn schema(metric: Metric, quantization: Quantization, partition: Option<usize>) -> TableSchema {
    let column = |name: &str, ty, nullable| ColumnDef {
        name: name.into(),
        ty,
        nullable,
    };
    TableSchema {
        durability: None,
        id: 0,
        name: "docs".into(),
        model: DataModel::Relational,
        columns: vec![
            column("id", ColType::Int, false),
            column("team", ColType::Text, true),
            column("n", ColType::Int, false),
            column("emb", ColType::Vector { dim: DIM as u16 }, true),
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: EMB,
            dim: DIM as u16,
            metric,
            index_id: 0,
            hnsw: Some(HnswSettings {
                m: Some(8), // debug build mein tez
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
    }
}

fn create(db: &Arc<ModelDb>, schema: TableSchema) -> TableSchema {
    let mut t = db.begin();
    let s = t.create_table(schema).unwrap();
    t.commit().unwrap();
    s
}

fn noise(seed: u64) -> impl FnMut() -> f32 {
    let mut x = seed.wrapping_mul(0xD134_2543_DE82_EF95);
    move || {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (((z ^ (z >> 31)) >> 40) as f32 / 16_777_216.0) - 0.5
    }
}

// Guchhe `group` ke aas-paas; `scale` se poore data ki lambai badalti hai.
fn vector(group: u64, seed: u64, scale: f32) -> Vec<f32> {
    let (mut center, mut own) = (noise(9_000 + group), noise(seed + 77));
    let mut point = || (center() * 2.0 + own()) * scale;
    (0..DIM).map(|_| point()).collect()
}

// Teams: ek badi, ek beech ki, 50 chhoti (~6 rows), aur bina team wali rows.
fn team(i: i64) -> Datum {
    match i % 10 {
        0..=5 => text("big"),
        6 | 7 => text("mid"),
        8 => Datum::Null,
        _ => text(&format!("small{}", i / 10 % 50)),
    }
}

fn text(s: &str) -> Datum {
    Datum::Text(s.into())
}

fn row(id: i64, team: Datum, v: Vec<f32>) -> Vec<Datum> {
    vec![Datum::Int(id), team, Datum::Int(id % 100), Datum::Vector(v)]
}

fn put(db: &Arc<ModelDb>, s: &TableSchema, rows: impl IntoIterator<Item = Vec<Datum>>) {
    let mut t = db.begin();
    for r in rows {
        t.upsert_row(s, r).unwrap();
    }
    t.commit().unwrap();
}

type Hit = (i64, u32);

fn ids(hits: &[HybridHit]) -> Vec<Hit> {
    hits.iter()
        .map(|h| (id(&h.row), h.distance.to_bits()))
        .collect()
}

fn id(row: &[Datum]) -> i64 {
    match row[0] {
        Datum::Int(i) => i,
        _ => unreachable!(),
    }
}

// Poori table padh kar: filter, asli distance, sort.
fn naive(
    t: &ModelTxn,
    s: &TableSchema,
    q: &[f32],
    k: usize,
    test: &dyn Fn(&[Datum]) -> bool,
) -> Vec<Hit> {
    let mut all: Vec<(f32, i64)> = t
        .scan_rows(s, None)
        .unwrap()
        .iter()
        .filter(|r| test(r))
        .filter_map(|r| match &r[EMB] {
            Datum::Vector(v) => Some((distance(s.vector_cols[0].metric, q, v), id(r))),
            _ => None,
        })
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    all.truncate(k);
    all.into_iter().map(|(d, i)| (i, d.to_bits())).collect()
}

struct Ask<'a> {
    q: &'a [f32],
    k: usize,
    partition: Option<Datum>,
    share: f64,
}

// `checked_search`, seedhi jaanch ke saath: ginti poori, har row filter maanti, distance asli. `None` = haar maani.
fn checked(
    t: &ModelTxn,
    s: &TableSchema,
    ask: &Ask,
    test: &dyn Fn(&[Datum]) -> bool,
) -> Option<(usize, Vec<Hit>)> {
    let opts = CheckedOptions {
        ef: 64,
        share: ask.share,
        partition: ask.partition.clone(),
    };
    let ok = |r: &[Datum]| Ok::<_, ModelError>(test(r));
    let found = t
        .checked_search(s, "emb", ask.q, ask.k, &opts, ok, &mut WorkMem::unlimited())
        .unwrap()?;
    assert!(found.hits.iter().all(|h| test(&h.row)), "filter toota");
    let got = ids(&found.hits);
    let want = naive(t, s, ask.q, ask.k, test);
    assert_eq!(got.len(), want.len(), "adhoora jawab");
    let want: HashSet<Hit> = want.into_iter().collect();
    Some((got.iter().filter(|h| want.contains(h)).count(), got))
}

fn in_team(name: &Datum) -> impl Fn(&[Datum]) -> bool + '_ {
    move |r| r[TEAM] == *name
}

#[test]
fn a_partition_search_matches_brute_force_on_every_kind_of_data() {
    // (metric, codes, data ki lambai, team aur vector ka rishta)
    let cases = [
        (Metric::L2, Quantization::None, 1.0, false),
        (Metric::L2, Quantization::Sq8, 300.0, true),
        (Metric::Cosine, Quantization::Pq, 0.01, false),
        (Metric::Dot, Quantization::Sq8, 5.0, true),
        (Metric::Cosine, Quantization::Binary, 1.0, true),
    ];
    std::thread::scope(|scope| {
        for (metric, kind, scale, together) in cases {
            scope.spawn(move || {
                let what = format!("{metric:?} {kind:?} x{scale} {together}");
                let dir = tempfile::tempdir().unwrap();
                let db = open(dir.path());
                let s = create(&db, schema(metric, kind, Some(TEAM)));
                let group = |i: i64| if together { i % 10 } else { i * 7 % 13 } as u64;
                put(
                    &db,
                    &s,
                    (0..3_000).map(|i| row(i, team(i), vector(group(i), i as u64, scale))),
                );
                // Graph pehle: apne se baad mein bane graph par purana snapshot chhoti ginti ko poora nahi maanta.
                db.begin()
                    .vector_search_ann(&s, "emb", &vector(0, 1, scale), 1, 64)
                    .unwrap();
                db.wait_ann_indexed();
                let t = db.begin();
                let (mut same, mut all) = (0, 0);
                for q in 0..6 {
                    let q = vector(q % 13, 1_000_000 + q, scale);
                    let teams = ["big", "mid", "small7", "koi nahi"].map(text);
                    for name in teams.iter().chain([&Datum::Null]) {
                        // akela partition, aur uske saath ek aur shart
                        for limit in [100, 30] {
                            let test = |r: &[Datum]| r[TEAM] == *name && r[N] < Datum::Int(limit);
                            let ask = Ask {
                                q: &q,
                                k: 10,
                                partition: Some(name.clone()),
                                share: limit as f64 / 100.0,
                            };
                            let (n, got) = checked(&t, &s, &ask, &test)
                                .unwrap_or_else(|| panic!("{what} {name:?} {limit}: haar"));
                            same += n;
                            all += got.len();
                        }
                    }
                }
                let recall = same as f64 / all as f64;
                println!("{what}: {recall:.3} of {all}");
                // Dot + ek hi guchhe wali team sabse mushkil (0.917): sirf usi team ki rows ka alag aam index bhi wahi 50/60
                // deta hai, yaani kami partition ki nahi, dot wale graph ki hai.
                assert!(recall > 0.9, "{what}: {recall}");
            });
        }
    });
}

#[test]
fn a_partition_follows_every_write_and_survives_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, schema(Metric::L2, Quantization::None, Some(TEAM)));
    let index = s.vector_cols[0].index_id;
    put(
        &db,
        &s,
        (0..600).map(|i| row(i, team(i), vector(i as u64 % 5, i as u64, 1.0))),
    );
    let far = vec![50.0f32; DIM];
    // Team ke andar query ke sabse paas kaun.
    let nearest = |t: &ModelTxn, name: &str| {
        let name = text(name);
        let ask = Ask {
            q: &far,
            k: 1,
            partition: Some(name.clone()),
            share: 1.0,
        };
        let (_, got) = checked(t, &s, &ask, &in_team(&name)).expect("jawab");
        got.first().map(|h| h.0)
    };
    nearest(&db.begin(), "big");
    db.wait_ann_indexed();
    db.pause_ann_indexer(true); // neeche sab index log ke delta se
    let old = db.begin();
    let before = nearest(&old, "mid");

    let mut t = db.begin();
    t.upsert_row(&s, row(9_000, text("mid"), far.clone()))
        .unwrap();
    assert_eq!(nearest(&t, "mid"), Some(9_000), "apni likhi row");
    assert_ne!(nearest(&t, "big"), Some(9_000), "doosri team");
    t.rollback();
    assert_eq!(nearest(&db.begin(), "mid"), before, "rollback");

    put(&db, &s, [row(9_000, text("mid"), far.clone())]);
    let steps = |db: &Arc<ModelDb>| {
        let t = db.begin();
        ["mid", "big", "nayi"].map(|team| nearest(&t, team) == Some(9_000))
    };
    assert_eq!(steps(&db), [true, false, false]);
    assert_eq!(nearest(&old, "mid"), before, "purana snapshot");
    // Sirf team badli, vector wahi: doosre graph mein jaana hai.
    put(&db, &s, [row(9_000, text("big"), far.clone())]);
    assert_eq!(steps(&db), [false, true, false]);
    db.pause_ann_indexer(false);
    db.wait_ann_indexed();
    assert_eq!(steps(&db), [false, true, false], "graph mein aane ke baad");
    // Aisi team jo graph banate waqt thi hi nahi.
    put(&db, &s, [row(9_000, text("nayi"), far.clone())]);
    db.wait_ann_indexed();
    assert_eq!(steps(&db), [false, false, true]);

    // File: version 3, load hoti hai, baad ke badlav log se.
    assert!(db.checkpoint_ann(index).unwrap());
    put(&db, &s, [row(9_000, text("mid"), far.clone())]);
    drop(old);
    drop(db);
    let path = dir.path().join("ann").join(format!("{index}.hnsw"));
    assert_eq!(std::fs::read(&path).unwrap()[8], 3, "format version");
    let db = open(dir.path());
    assert_eq!(steps(&db), [true, false, false], "restart");
    let st = db.ann_stats();
    assert_eq!((st.loads, st.rejected_files), (1, 0));

    // Bahut delete: graph dobara banta hai, teams phir bhi alag.
    let mut t = db.begin();
    for i in 0..400 {
        assert!(t.delete_row(&s, &[Datum::Int(i)]).unwrap());
    }
    t.commit().unwrap();
    db.wait_ann_indexed();
    db.clean_ann(index).unwrap();
    assert_eq!(steps(&db), [true, false, false], "cleanup");
    assert_eq!(db.ann_len(index), Some(201));

    // Doosre column ka partition: purane column wali file bilkul sahi hai, par is index ki nahi.
    let old_file = std::fs::read(&path).unwrap();
    let mut t = db.begin();
    let settings = HnswSettings {
        m: Some(8),
        partition: Some(N),
        ..HnswSettings::default()
    };
    let by_n = t.enable_ann("docs", "emb", settings).unwrap();
    t.commit().unwrap();
    drop(db);
    let index = by_n.vector_cols[0].index_id;
    let path = dir.path().join("ann").join(format!("{index}.hnsw"));
    std::fs::write(&path, old_file).unwrap();
    let db = open(dir.path());
    let ask = Ask {
        q: &far,
        k: 3,
        partition: Some(Datum::Int(50)),
        share: 1.0,
    };
    let fifty = |r: &[Datum]| r[N] == Datum::Int(50);
    let (_, got) = checked(&db.begin(), &by_n, &ask, &fifty).unwrap();
    assert_eq!(got.len(), 2, "450 aur 550");
    assert_eq!(db.ann_stats().rejected_files, 1);

    // Partition hata do: purani file aur graph bekaar, aam index chalta hai, aur partition wala sawaal haar maanta hai.
    let mut t = db.begin();
    let plain = t
        .enable_ann("docs", "emb", HnswSettings::default())
        .unwrap();
    t.commit().unwrap();
    let t = db.begin();
    let hits = t.vector_search_ann(&plain, "emb", &far, 1, 64).unwrap();
    assert_eq!(hits[0].pk, vec![Datum::Int(9_000)]);
    let ask = Ask {
        q: &far,
        k: 1,
        partition: Some(text("mid")),
        share: 1.0,
    };
    assert!(checked(&t, &plain, &ask, &in_team(&text("mid"))).is_none());
}

// Bina partition: (query ke paas wale / bikhre / door wale) filters. Door wale par `checked_search` ko haar maanni hai,
// aur list wala raasta phir bhi poora jawab de.
#[test]
fn far_and_rare_filters_give_up_and_still_get_full_answers() {
    for (metric, kind) in [
        (Metric::L2, Quantization::None),
        (Metric::Cosine, Quantization::Sq8),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        let s = create(&db, schema(metric, kind, None));
        // `team` = guchha: 10 guchhe, har ek mein 300.
        let group = |i: i64| text(&format!("g{}", i % 10));
        put(
            &db,
            &s,
            (0..3_000).map(|i| row(i, group(i), vector(i as u64 % 10, i as u64, 4.0))),
        );
        let t = db.begin();
        let (mut same, mut gave_up, mut walked) = (0, 0, HashSet::new());
        for seed in 0..8u64 {
            let q = vector(seed % 10, 1_000_000 + seed, 4.0);
            let ask = |share| Ask {
                q: &q,
                k: 10,
                partition: None,
                share,
            };
            // Paas wala guchha, aur bikhra hua 30%.
            let near = text(&format!("g{}", seed % 10));
            same += checked(&t, &s, &ask(0.1), &in_team(&near)).unwrap().0;
            let some = |r: &[Datum]| r[N] < Datum::Int(30);
            same += checked(&t, &s, &ask(0.3), &some).unwrap().0;
            // Sabse door wala guchha; stats ka andaaza bhi bahut zyada.
            let last = naive(&t, &s, &q, 3_000, &|_| true)[2_999].0;
            let far = group(last);
            gave_up += i32::from(checked(&t, &s, &ask(0.5), &in_team(&far)).is_none());
            // `k` se kam rows hon: ya to sab, ya haar. Kabhi chupchap kam nahi (`checked` ginti jaanchta hai).
            let rare = |r: &[Datum]| id(r) % 500 == 3;
            if let Some((n, got)) = checked(&t, &s, &ask(0.4), &rare) {
                assert_eq!((n, got.len()), (6, 6));
            }
            let pks = |test: &dyn Fn(&[Datum]) -> bool| {
                let rows = t.scan_rows(&s, None).unwrap();
                Filter::PkIn(
                    rows.iter()
                        .filter(|r| test(r))
                        .map(|r| vec![r[0].clone()])
                        .collect(),
                )
            };
            for test in [&in_team(&far) as &dyn Fn(&[Datum]) -> bool, &rare] {
                let opts = HybridOptions {
                    ef: 40,
                    strategy: HybridStrategy::FilteredAnn,
                    ..HybridOptions::default()
                };
                let found = t
                    .hybrid_search(&s, "emb", &q, 10, &pks(test), &opts)
                    .unwrap();
                let want = naive(&t, &s, &q, 10, test);
                assert_eq!(found.hits.len(), want.len());
                same += ids(&found.hits).iter().filter(|h| want.contains(h)).count();
                walked.insert(format!("{:?}", found.strategy));
            }
        }
        println!("{metric:?} {kind:?}: {same}, {gave_up}, {walked:?}");
        assert_eq!(gave_up, 8);
        assert!(walked.contains("Acorn"), "door wale par raasta nahi badla");
        // 8 sawaal x (10 + 10 + 10 + 6)
        assert!(same >= 270, "{metric:?} {kind:?}: {same} / 288");
    }
}

#[test]
fn unindexed_writes_obey_the_filter_without_a_partition() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, schema(Metric::L2, Quantization::None, None));
    put(
        &db,
        &s,
        (0..400).map(|i| row(i, team(i), vector(0, i as u64, 1.0))),
    );
    db.begin()
        .vector_search_ann(&s, "emb", &vector(0, 1, 1.0), 1, 64)
        .unwrap();
    db.wait_ann_indexed();
    db.pause_ann_indexer(true);
    let far = vec![50.0f32; DIM];
    // Delta mein pehle bahut saari galat team ki rows, unke peeche sahi wali: `k` galat rows se nahi bharna.
    put(
        &db,
        &s,
        (0..40).map(|i| row(5_000 + i, text("mid"), far.clone())),
    );
    let close: Vec<f32> = far.iter().map(|x| x - 1.0).collect();
    put(&db, &s, [row(6_000, text("big"), close.clone())]);
    let mut t = db.begin();
    t.upsert_row(&s, row(6_001, text("big"), close)).unwrap();
    t.upsert_row(&s, row(6_002, text("mid"), far.clone()))
        .unwrap();
    let ask = Ask {
        q: &far,
        k: 2,
        partition: None,
        share: 0.6,
    };
    let (_, got) = checked(&t, &s, &ask, &in_team(&text("big"))).unwrap();
    assert_eq!(got.iter().map(|h| h.0).collect::<Vec<_>>(), [6_000, 6_001]);
}

#[test]
fn the_planner_follows_the_measured_crossovers() {
    use HybridStrategy::{Auto, Partition, PostFilter};
    let rows = 100_000.0;
    let pick = |share: f64, partition: Option<f64>, list_us: f64| {
        let known = FilterEstimate {
            rows,
            share,
            partition,
            list_us,
        };
        known.choose(10, 64, Quantization::None)
    };
    // Index wala filter: list sasti, kam rows par wahi; 5% se nazdeeki rows par seedha filter.
    let listed = |share: f64| pick(share, None, 2.0 * rows * share);
    assert_eq!(
        [0.001, 0.01, 0.05, 0.2, 0.5].map(listed),
        [Auto, Auto, PostFilter, PostFilter, PostFilter]
    );
    // Codes par 4 guna rows padhni padti hain: 5% par list hi sasti.
    let coded = FilterEstimate {
        rows,
        share: 0.05,
        partition: None,
        list_us: 10_000.0,
    };
    assert_eq!(coded.choose(10, 64, Quantization::Sq8), Auto);
    // Index nahi: poora scan mehnga, to 0.1% se upar hi nazdeeki rows.
    assert_eq!(pick(0.01, None, 5.0 * rows), PostFilter);
    assert_eq!(pick(0.0001, None, 5.0 * rows), Auto);
    // Partition column par barabari: hamesha uska graph.
    for p in [0.0001, 0.01, 0.2] {
        assert_eq!(pick(p, Some(p), 2.0 * rows * p), Partition);
    }
    // Partition bada, par baaki filter mein do hi rows: index se unhe seedha padho.
    assert_eq!(pick(0.00002, Some(0.5), 100.0), Auto);
    // Matching ki asli ginti par exact ya graph.
    assert!((400..1_500).contains(&prefilter_threshold(100_000, 64)));
    assert!((1_200..3_500).contains(&prefilter_threshold(1_000_000, 64)));
    assert!(prefilter_threshold(100_000, 256) > prefilter_threshold(100_000, 64));
    assert_eq!(prefilter_threshold(0, 64), 64);
}

#[test]
fn partition_settings_are_checked_and_stored_as_version_6() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = create(&db, schema(Metric::L2, Quantization::None, Some(TEAM)));
    let bytes = encode_schema(&s).unwrap();
    assert_eq!(bytes[0], 6);
    assert_eq!(decode_schema(&Bytes::from(bytes)).unwrap(), s);
    // Bina partition: purana hi format, purana binary bhi padh sake.
    let plain = encode_schema(&schema(Metric::L2, Quantization::None, None)).unwrap();
    assert_eq!(plain[0], 1);
    let bad = [
        (Some(9), None, "maujood nahi"),
        (Some(EMB), None, "vector column"),
        (Some(TEAM), Some(95), "recall target ke saath"),
    ];
    for (partition, recall, what) in bad {
        let settings = HnswSettings {
            partition,
            recall,
            ..HnswSettings::default()
        };
        let mut t = db.begin();
        assert!(t.enable_ann("docs", "emb", settings).is_err(), "{what}");
    }
    // Merge poori row nahi likhta, to vector apna group nahi badal paata: saaf mana.
    let mut by_n = s.clone();
    let hnsw = by_n.vector_cols[0].hnsw.as_mut().unwrap();
    hnsw.partition = Some(N);
    let add = |s: &TableSchema| check_merge(s, N, MergeKind::AddInt, &Datum::Int(1));
    assert!(add(&s).is_ok());
    assert!(add(&by_n).is_err());
    // Planner ke liye partition column ke stats bhi bante hain.
    put(
        &db,
        &s,
        (0..100).map(|i| row(i, team(i), vector(0, i as u64, 1.0))),
    );
    let mut t = db.begin();
    t.analyze(&s).unwrap();
    t.commit().unwrap();
    let stats = db.table_stats(&s).unwrap();
    let big = stats.columns[&TEAM].eq_fraction(&text("big"), stats.rows);
    assert!((big - 0.6).abs() < 0.01, "{big}");
}

// 400 rows `team_of` ke hisaab se, graph mein lagi hui; iske baad indexer ruka hua.
fn indexed(
    db: &Arc<ModelDb>,
    partition: Option<usize>,
    new: impl Fn(i64) -> Vec<Datum>,
) -> TableSchema {
    let s = create(db, schema(Metric::L2, Quantization::None, partition));
    put(db, &s, (0..400).map(new));
    db.begin()
        .vector_search_ann(&s, "emb", &vector(0, 1, 1.0), 1, 64)
        .unwrap();
    db.wait_ann_indexed();
    s
}

#[test]
fn rows_that_moved_away_do_not_use_up_the_search() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = indexed(&db, None, |i| row(i, team(i), vector(0, i as u64, 1.0)));
    db.pause_ann_indexer(true);
    let (q, big) = (vector(0, 9_999, 1.0), text("big"));
    // Sabse paas wali 12 rows door chali gayin, par graph mein abhi purani jagah par hain.
    let near = naive(&db.begin(), &s, &q, 12, &in_team(&big));
    let away = |id: i64| vec![50.0 + id as f32; DIM];
    put(
        &db,
        &s,
        near.iter().map(|h| row(h.0, text("big"), away(h.0))),
    );
    let ask = Ask {
        q: &q,
        k: 5,
        partition: None,
        share: 0.6,
    };
    let (right, _) = checked(&db.begin(), &s, &ask, &in_team(&big)).unwrap();
    assert_eq!(right, 5);
}

#[test]
fn far_new_rows_do_not_hide_a_graph_search_that_fell_short() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    // Query ke paas sirf "mid"; "big" (100 rows) thodi door.
    let s = indexed(&db, None, |i| {
        let big = i % 4 == 0;
        let v = vector(0, i as u64, 1.0);
        let v = v.iter().map(|x| x + if big { 20.0 } else { 0.0 }).collect();
        row(i, text(if big { "big" } else { "mid" }), v)
    });
    db.pause_ann_indexer(true);
    // Delta mein `k` se zyada "big", par graph wali "big" rows se kahin door.
    put(
        &db,
        &s,
        (0..5).map(|i| row(5_000 + i, text("big"), vec![900.0; DIM])),
    );
    let q = vector(0, 9_999, 1.0);
    let ask = Ask {
        q: &q,
        k: 3,
        partition: None,
        share: 0.9, // purane stats: beam chhota rahega
    };
    let got = checked(&db.begin(), &s, &ask, &in_team(&text("big")));
    assert!(
        got.is_none(),
        "door wali rows ko pakka jawab bataya: {got:?}"
    );
}

#[test]
fn an_old_snapshot_is_not_told_that_a_short_answer_is_complete() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path());
    let s = indexed(&db, Some(TEAM), |i| {
        row(i, team(i), vector(0, i as u64, 1.0))
    });
    let old = db.begin();
    let small = text("small3");
    let mut t = db.begin();
    let gone = naive(&t, &s, &[0.0; DIM], 100, &in_team(&small));
    assert!(!gone.is_empty());
    for (id, _) in &gone {
        t.delete_row(&s, &[Datum::Int(*id)]).unwrap();
    }
    t.commit().unwrap();
    db.wait_ann_indexed();
    // Rows graph se ja chuki hain, par `old` ko abhi dikhti hain: `None`, taaki list wala poora raasta chale.
    let ask = Ask {
        q: &[0.0; DIM],
        k: 5,
        partition: Some(small.clone()),
        share: 1.0,
    };
    assert!(checked(&old, &s, &ask, &in_team(&small)).is_none());
}
