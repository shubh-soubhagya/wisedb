//! Filtered vector search ka DB-level benchmark (Day 63):
//! `cargo run --release -p wisedb-bench --bin bench_ann_filter -- <vecs folder> <l2|cosine> [rows] [queries] [none|sq8]`.
//!
//! Harness (`vecbench --filter`) sirf graph naapta hai; yahan poora raasta hai: secondary index se matching pks, graph,
//! storage se rows / asli vectors, snapshot verify. Planner (`hybrid.rs`) ki seemaayein inhi numbers se hain.
//!
//! Do label columns: `lab` (vector se bejod, hisse 0.1 / 1 / 5 / 20 / 50%) aur `near` (sabse paas wala pivot, ~20%).
//! `near` par query apne sabse paas wale pivot ko maangti hai, `far` sabse door wale ko.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_model::vector::distance;
use wisedb_model::{
    CheckedOptions, ColType, ColumnDef, DataModel, Datum, Durability, Filter, FilterEstimate,
    HnswSettings, HybridOptions, HybridStrategy, Metric, ModelDb, ModelError, ModelTxn,
    Quantization, TableSchema, VectorColDef, LIST_KEY_US, SCAN_ROW_US,
};
use wisedb_storage::{MvccDb, WorkMem};
use wisedb_txn::TxnManager;

const LEVELS: [f64; 5] = [0.001, 0.01, 0.05, 0.2, 0.5];
const PIVOTS: usize = 5;
const K: usize = 10;

// fvecs: har row `dim (i32 LE)` + `dim` f32. Pehli `limit` rows.
fn read_fvecs(path: &Path, limit: usize) -> Vec<Vec<f32>> {
    let mut file = std::io::BufReader::new(std::fs::File::open(path).expect("fvecs file"));
    let mut out = Vec::new();
    let mut head = [0u8; 4];
    while out.len() < limit && file.read_exact(&mut head).is_ok() {
        let mut row = vec![0u8; u32::from_le_bytes(head) as usize * 4];
        file.read_exact(&mut row).expect("adhoori row");
        let words = row.as_chunks::<4>().0.iter();
        out.push(words.map(|b| f32::from_le_bytes(*b)).collect());
    }
    out
}

fn schema(dim: u16, metric: Metric) -> TableSchema {
    let column = |name: &str, ty| ColumnDef {
        name: name.into(),
        ty,
        nullable: false,
    };
    TableSchema {
        durability: Some(Durability::Async),
        id: 0,
        name: "items".into(),
        model: DataModel::Relational,
        columns: vec![
            column("id", ColType::Int),
            column("lab", ColType::Int),
            column("near", ColType::Int),
            column("emb", ColType::Vector { dim }),
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: 3,
            dim,
            metric,
            index_id: 0,
            hnsw: None,
        }],
        indexes: vec![],
        inverted: vec![],
        clustering_desc: vec![],
        conflict_mode: Default::default(),
        default_ttl_secs: None,
    }
}

// Row number se seedha ek bikhra hua label; bacha hua data aakhri label mein.
fn label(i: usize) -> i64 {
    let mut z = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    let mut u = ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64;
    for (l, s) in LEVELS.iter().enumerate() {
        if u < *s {
            return l as i64;
        }
        u -= s;
    }
    LEVELS.len() as i64
}

// Pivots, `v` se paas wale pehle.
fn pivots(metric: Metric, pivots: &[Vec<f32>], v: &[f32]) -> Vec<i64> {
    let mut all: Vec<(f32, i64)> = (0..)
        .zip(pivots)
        .map(|(i, p)| (distance(metric, p, v), i))
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().map(|x| x.1).collect()
}

struct Case {
    name: String,
    col: usize,
    share: f64,
    want: Vec<i64>,
    truth: Vec<HashSet<i64>>,
}

fn id(row: &[Datum]) -> i64 {
    match row[0] {
        Datum::Int(i) => i,
        _ => panic!("id Int nahi"),
    }
}

fn run(
    t: &ModelTxn,
    s: &TableSchema,
    case: &Case,
    mode: HybridStrategy,
    ef: usize,
    (q, i): (&[f32], usize),
) -> Option<Vec<i64>> {
    let value = Datum::Int(case.want[i]);
    let hits = match mode {
        HybridStrategy::PostFilter | HybridStrategy::Partition => {
            let opts = CheckedOptions {
                ef,
                share: if mode == HybridStrategy::Partition {
                    1.0
                } else {
                    case.share
                },
                partition: (mode == HybridStrategy::Partition).then(|| value.clone()),
            };
            let test = |row: &[Datum]| Ok::<_, ModelError>(row[case.col] == value);
            t.checked_search(s, "emb", q, K, &opts, test, &mut WorkMem::unlimited())
                .expect("search")?
                .hits
        }
        strategy => {
            let filter = Filter::IndexEq {
                index: s.columns[case.col].name.clone(),
                value,
            };
            let opts = HybridOptions {
                ef,
                strategy,
                ..HybridOptions::default()
            };
            t.hybrid_search(s, "emb", q, K, &filter, &opts)
                .expect("search")
                .hits
        }
    };
    Some(hits.iter().map(|h| id(&h.row)).collect())
}

fn sweep(
    t: &ModelTxn,
    s: &TableSchema,
    cases: &[&Case],
    modes: &[HybridStrategy],
    qs: &[Vec<f32>],
) {
    for case in cases {
        for &mode in modes {
            let efs: &[usize] = match mode {
                HybridStrategy::PreFilter => &[64],
                _ => &[20, 40, 64, 128, 256],
            };
            for &ef in efs {
                // Garam karne ko kuch queries, phir do second tak.
                for (i, q) in qs.iter().take(10).enumerate() {
                    run(t, s, case, mode, ef, (q, i));
                }
                let (mut hit, mut want, mut gave_up, mut n) = (0, 0, 0, 0);
                let at = Instant::now();
                for (i, q) in qs.iter().enumerate() {
                    if i >= 20 && at.elapsed() > Duration::from_secs(2) {
                        break;
                    }
                    n += 1;
                    match run(t, s, case, mode, ef, (q, i)) {
                        Some(got) => {
                            hit += got.iter().filter(|x| case.truth[i].contains(x)).count();
                            want += case.truth[i].len();
                        }
                        None => gave_up += 1,
                    }
                }
                let us = at.elapsed().as_secs_f64() * 1e6 / n as f64;
                let recall = hit as f64 / want.max(1) as f64;
                println!(
                    "{},{:.4},{mode:?},{ef},{recall:.4},{:.0},{us:.0},{gave_up}/{n}",
                    case.name,
                    case.share,
                    1e6 / us
                );
                if recall >= 0.995 {
                    break;
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, metric, rest @ ..] = args.as_slice() else {
        panic!("istemaal: bench_ann_filter <vecs folder> <l2|cosine> [rows] [queries] [none|sq8]");
    };
    let metric = match metric.as_str() {
        "l2" => Metric::L2,
        "cosine" => Metric::Cosine,
        m => panic!("metric? {m}"),
    };
    let number =
        |i: usize, default: usize| rest.get(i).map_or(default, |a| a.parse().expect("number"));
    let quantization = match rest.get(2).map(String::as_str) {
        None | Some("none") => Quantization::None,
        Some("sq8") => Quantization::Sq8,
        Some(q) => panic!("quantizer? {q}"),
    };
    let rows = read_fvecs(&Path::new(folder).join("base.fvecs"), number(0, 100_000));
    let queries = read_fvecs(&Path::new(folder).join("query.fvecs"), number(1, 200));
    let (n, dim) = (rows.len(), queries[0].len());
    let piv: Vec<Vec<f32>> = (0..PIVOTS).map(|i| rows[i * n / PIVOTS].clone()).collect();
    let labels: Vec<[i64; 2]> = rows
        .iter()
        .enumerate()
        .map(|(i, v)| [label(i), pivots(metric, &piv, v)[0]])
        .collect();
    let mut cases: Vec<Case> = Vec::new();
    for (l, level) in LEVELS.iter().enumerate() {
        cases.push(Case {
            name: format!("random_{level}"),
            col: 1,
            share: *level,
            want: vec![l as i64; queries.len()],
            truth: vec![],
        });
    }
    for name in ["near", "far"] {
        let pick = |q: &Vec<f32>| {
            let order = pivots(metric, &piv, q);
            order[if name == "near" { 0 } else { PIVOTS - 1 }]
        };
        cases.push(Case {
            name: name.into(),
            col: 2,
            share: 1.0 / PIVOTS as f64,
            want: queries.iter().map(pick).collect(),
            truth: vec![],
        });
    }
    for case in &mut cases {
        for (q, want) in queries.iter().zip(&case.want) {
            let mut all: Vec<(f32, i64)> = (0..)
                .zip(rows.iter().zip(&labels))
                .filter(|(_, (_, l))| l[case.col - 1] == *want)
                .map(|(i, (v, _))| (distance(metric, q, v), i))
                .collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            case.truth.push(all.iter().take(K).map(|x| x.1).collect());
        }
    }
    let dir = TempDir::new().expect("dir");
    let engine = Arc::new(MvccDb::open(dir.path()).expect("engine"));
    let db = ModelDb::new(TxnManager::open(engine).expect("txn"));
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(86_400));
    let mut t = db.begin();
    t.create_table(schema(dim as u16, metric)).expect("table");
    t.create_index("items", "lab", "lab").expect("index");
    let s = t.create_index("items", "near", "near").expect("index");
    t.commit().expect("commit");
    for (c, chunk) in rows.chunks(1_000).enumerate() {
        let mut t = db.begin();
        for (i, v) in chunk.iter().enumerate() {
            let i = c * 1_000 + i;
            let [lab, near] = labels[i].map(Datum::Int);
            let row = vec![Datum::Int(i as i64), lab, near, Datum::Vector(v.clone())];
            t.insert_row(&s, row).expect("insert");
        }
        t.commit().expect("commit");
    }
    drop(rows);
    let index = |partition: Option<usize>| {
        let mut t = db.begin();
        let settings = HnswSettings {
            quantization,
            partition,
            ..HnswSettings::default()
        };
        let s = t.enable_ann("items", "emb", settings).expect("index");
        t.commit().expect("commit");
        let at = Instant::now();
        let t = db.begin();
        t.vector_search_ann(&s, "emb", &queries[0], K, 64)
            .expect("search");
        println!(
            "# partition={partition:?} {quantization:?}: build {:.1}s, {} bytes/vec",
            at.elapsed().as_secs_f64(),
            db.ann_memory_bytes() / n
        );
        let at = Instant::now();
        for q in &queries {
            t.vector_search_ann(&s, "emb", q, K, 64).expect("search");
        }
        let us = at.elapsed().as_secs_f64() * 1e6 / queries.len() as f64;
        println!("# bina filter, ef 64: {us:.0} us");
        s
    };
    println!("# rows={n} dim={dim} queries={}", queries.len());
    println!("case,share,mode,ef,recall10,qps_1t,mean_us,gave_up");
    // Bina index ke filter ko poori table padhni padti hai: planner ka `SCAN_ROW_US`.
    let at = Instant::now();
    let seen = db.begin().scan_rows(&s, None).expect("scan").len();
    println!(
        "# scan: {:.2} us har row",
        at.elapsed().as_secs_f64() * 1e6 / seen as f64
    );
    // Planner in cases mein kya chunega (index wala filter / bina index ka / partition).
    for case in &cases {
        let pick = |list_us: f64, partition: Option<f64>| {
            let known = FilterEstimate {
                rows: n as f64,
                share: case.share,
                partition,
                list_us,
            };
            known.choose(K, 64, quantization)
        };
        let rows = n as f64;
        println!(
            "# planner {}: index {:?}, scan {:?}, partition {:?}",
            case.name,
            pick(LIST_KEY_US * rows * case.share, None),
            pick(SCAN_ROW_US * rows, None),
            pick(LIST_KEY_US * rows * case.share, Some(case.share)),
        );
    }
    let s = index(None);
    let all: Vec<&Case> = cases.iter().collect();
    let modes = [
        HybridStrategy::PreFilter,
        HybridStrategy::FilteredAnn,
        HybridStrategy::Acorn,
        HybridStrategy::PostFilter,
    ];
    sweep(&db.begin(), &s, &all, &modes, &queries);
    for col in [1, 2] {
        let s = index(Some(col));
        let mine: Vec<&Case> = cases.iter().filter(|c| c.col == col).collect();
        sweep(
            &db.begin(),
            &s,
            &mine,
            &[HybridStrategy::Partition],
            &queries,
        );
    }
}
