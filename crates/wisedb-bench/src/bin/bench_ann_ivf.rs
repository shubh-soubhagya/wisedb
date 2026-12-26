//! IVF vs HNSW, database ke andar (Day 64):
//! `cargo run --release -p wisedb-bench --bin bench_ann_ivf -- <vecs folder> <l2|cosine> [rows] [queries]`.
//!
//! Folder mein `base.fvecs` aur `query.fvecs`. 90% rows table mein, phir har index: build (recall 95 ka tune samet), RAM,
//! checkpoint file, restart ka load, sweep (ek thread, poora DB raasta: snapshot verify ke saath). Aakhir mein baaki 10%
//! rows commit hoti hain: index kitni tezi se unhe apnaata hai, aur uske baad ki recall.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Durability, HnswSettings, IvfSettings, Metric, ModelDb,
    ModelTxn, Quantization, TableSchema, VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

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
            column("emb", ColType::Vector { dim }),
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: 1,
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

fn open(dir: &Path) -> Arc<ModelDb> {
    let engine = Arc::new(MvccDb::open(dir).expect("engine"));
    let db = ModelDb::new(TxnManager::open(engine).expect("txn"));
    // Checkpoint sirf jab hum kahein.
    db.set_ann_checkpoint(usize::MAX, Duration::from_secs(86_400));
    db
}

fn ids(hits: &[wisedb_model::VectorHit]) -> Vec<String> {
    hits.iter().map(|h| format!("{:?}", h.pk)).collect()
}

type Truth = Vec<HashSet<String>>;

fn exact(t: &ModelTxn, s: &TableSchema, queries: &[Vec<f32>]) -> Truth {
    queries
        .iter()
        .map(|q| {
            let hits = t.vector_search(s, "emb", q, 10).expect("exact");
            ids(&hits).into_iter().collect()
        })
        .collect()
}

// (recall@10, qps, p99 us): ek pass garam karne ko, phir teen (beech wala).
fn measure(
    t: &ModelTxn,
    s: &TableSchema,
    queries: &[Vec<f32>],
    truth: &Truth,
    ef: usize,
) -> (f64, f64, f64) {
    let run = || -> (usize, f64, f64) {
        let mut found = 0;
        let mut lat = Vec::with_capacity(queries.len());
        for (q, want) in queries.iter().zip(truth) {
            let at = Instant::now();
            let hits = t.vector_search_ann(s, "emb", q, 10, ef).expect("search");
            lat.push(at.elapsed().as_secs_f64());
            found += ids(&hits).iter().filter(|i| want.contains(*i)).count();
        }
        lat.sort_by(f64::total_cmp);
        let p99 = lat[(lat.len() * 99 / 100).min(lat.len() - 1)];
        (found, lat.iter().sum(), p99 * 1e6)
    };
    let (found, _, _) = run();
    let mut runs: Vec<(f64, f64)> = (0..3).map(|_| run()).map(|r| (r.1, r.2)).collect();
    runs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let n = queries.len() as f64;
    (found as f64 / (n * 10.0), n / runs[1].0, runs[1].1)
}

fn insert(db: &Arc<ModelDb>, s: &TableSchema, rows: &[Vec<f32>], from: usize, batch: usize) {
    for (c, chunk) in rows.chunks(batch).enumerate() {
        let mut t = db.begin();
        for (i, v) in chunk.iter().enumerate() {
            let id = (from + c * batch + i) as i64;
            t.insert_row(s, vec![Datum::Int(id), Datum::Vector(v.clone())])
                .expect("insert");
        }
        t.commit().expect("commit");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, metric, rest @ ..] = args.as_slice() else {
        panic!("istemaal: bench_ann_ivf <vecs folder> <l2|cosine> [rows] [queries]");
    };
    let metric = match metric.as_str() {
        "l2" => Metric::L2,
        "cosine" => Metric::Cosine,
        m => panic!("metric? {m}"),
    };
    let number =
        |i: usize, default: usize| rest.get(i).map_or(default, |a| a.parse().expect("number"));
    let rows = read_fvecs(&Path::new(folder).join("base.fvecs"), number(0, 100_000));
    let queries = read_fvecs(&Path::new(folder).join("query.fvecs"), number(1, 300));
    let dim = queries[0].len();
    let (bulk, later) = rows.split_at(rows.len() * 9 / 10);
    println!("rows={} dim={dim} queries={}", rows.len(), queries.len());
    println!("index,build_tune_s,bytes_per_vec,file_mb,load_s,tuned_95,insert_index_s,recall_after,qps_after");
    let mut sweep = String::from("index,ef_or_nprobe,recall10,qps_1t,p99_us\n");
    for name in ["hnsw", "hnsw_sq8", "ivf"] {
        let dir = TempDir::new().expect("dir");
        let settings = HnswSettings {
            recall: Some(95),
            quantization: match name {
                "hnsw_sq8" => Quantization::Sq8,
                _ => Quantization::None,
            },
            ivf: (name == "ivf").then(IvfSettings::default),
            ..HnswSettings::default()
        };
        let mut db = open(dir.path());
        let mut t = db.begin();
        let mut s = t.create_table(schema(dim as u16, metric)).expect("table");
        t.commit().expect("commit");
        insert(&db, &s, bulk, 0, 1_000);
        let mut t = db.begin();
        s = t.enable_ann("items", "emb", settings).expect("index");
        t.commit().expect("commit");
        let id = s.vector_cols[0].index_id;
        let first = |db: &Arc<ModelDb>| {
            let at = Instant::now();
            let t = db.begin();
            t.vector_search_ann(&s, "emb", &queries[0], 10, 16)
                .expect("search");
            at.elapsed().as_secs_f64()
        };
        let build = first(&db);
        db.wait_ann_indexed();
        assert!(db.checkpoint_ann(id).expect("checkpoint"));
        let bytes = db.ann_memory_bytes() / bulk.len();
        drop(db);
        let file = dir.path().join("ann").join(format!("{id}.hnsw"));
        let mb = std::fs::metadata(file).expect("file").len() as f64 / 1e6;
        db = open(dir.path());
        let load = first(&db);
        assert_eq!(db.ann_stats().loads, 1);
        let tuned = db.begin().tuned_ef(&s, "emb", 10).expect("ef").unwrap_or(1);
        {
            let t = db.begin();
            let truth = exact(&t, &s, &queries);
            let list: &[usize] = match name {
                "ivf" => &[4, 8, 16, 32, 64, 128],
                _ => &[20, 40, 80, 160, 320],
            };
            for &ef in list.iter().chain([&tuned]) {
                let (recall, qps, p99) = measure(&t, &s, &queries, &truth, ef);
                sweep.push_str(&format!("{name},{ef},{recall:.4},{qps:.0},{p99:.0}\n"));
            }
        }
        // Baaki rows chhote commits mein, index saath-saath.
        let at = Instant::now();
        insert(&db, &s, later, bulk.len(), 100);
        db.wait_ann_indexed();
        let indexed = at.elapsed().as_secs_f64();
        let t = db.begin();
        let truth = exact(&t, &s, &queries);
        let (recall, qps, _) = measure(&t, &s, &queries, &truth, tuned);
        println!(
            "{name},{build:.1},{bytes},{mb:.1},{load:.2},{tuned},{indexed:.1},{recall:.4},{qps:.0}"
        );
    }
    println!("{sweep}");
}
