//! Vector quantization ka DB-level benchmark (Day 62):
//! `cargo run --release -p wisedb-bench --bin bench_ann_quant -- <vecs folder> <l2|cosine> [rows] [queries]`.
//!
//! Folder mein `base.fvecs` aur `query.fvecs`. Har quantization par wahi table: index build (codec training aur `ef`
//! tune samet), index ki RAM, checkpoint file, restart ka load, aur `ef` sweep. **Rerank storage se** (poora DB raasta:
//! snapshot verify ke saath), ek thread par. Rows OS / block cache mein garam hain.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Durability, HnswSettings, Metric, ModelDb, Quantization,
    TableSchema, VectorColDef,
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, metric, rest @ ..] = args.as_slice() else {
        panic!("istemaal: bench_ann_quant <vecs folder> <l2|cosine> [rows] [queries]");
    };
    let metric = match metric.as_str() {
        "l2" => Metric::L2,
        "cosine" => Metric::Cosine,
        m => panic!("metric? {m}"),
    };
    let number =
        |i: usize, default: usize| rest.get(i).map_or(default, |a| a.parse().expect("number"));
    let rows = read_fvecs(&Path::new(folder).join("base.fvecs"), number(0, 100_000));
    let queries = read_fvecs(&Path::new(folder).join("query.fvecs"), number(1, 200));
    let dim = queries[0].len();
    let dir = TempDir::new().expect("dir");
    let s = {
        let db = open(dir.path());
        let mut t = db.begin();
        let s = t.create_table(schema(dim as u16, metric)).expect("table");
        t.commit().expect("commit");
        for (c, chunk) in rows.chunks(1_000).enumerate() {
            let mut t = db.begin();
            for (i, v) in chunk.iter().enumerate() {
                let id = (c * 1_000 + i) as i64;
                t.insert_row(&s, vec![Datum::Int(id), Datum::Vector(v.clone())])
                    .expect("insert");
            }
            t.commit().expect("commit");
        }
        s
    };
    let id = s.vector_cols[0].index_id;
    let n = rows.len();
    drop(rows);
    println!("rows={n} dim={dim} queries={}", queries.len());
    let truth: Vec<HashSet<String>> = {
        let db = open(dir.path());
        let t = db.begin();
        queries
            .iter()
            .map(|q| {
                let exact = t.vector_search(&s, "emb", q, 10).expect("exact");
                ids(&exact).into_iter().collect()
            })
            .collect()
    };
    println!("quantization,build_train_tune_s,index_bytes_per_vec,file_mb,load_s,tuned_ef_95");
    let mut sweep = String::from("quantization,ef,recall10,qps_1t\n");
    for quantization in [
        Quantization::None,
        Quantization::Sq8,
        Quantization::Pq,
        Quantization::Binary,
    ] {
        let s = {
            let db = open(dir.path());
            let mut t = db.begin();
            let settings = HnswSettings {
                quantization,
                recall: Some(95),
                ..HnswSettings::default()
            };
            let s = t.enable_ann("items", "emb", settings).expect("index");
            t.commit().expect("commit");
            let at = Instant::now();
            let first = |db: &Arc<ModelDb>| {
                db.begin()
                    .vector_search_ann(&s, "emb", &queries[0], 10, 64)
                    .expect("search")
            };
            first(&db);
            let build = at.elapsed().as_secs_f64();
            db.wait_ann_indexed();
            assert!(db.checkpoint_ann(id).expect("checkpoint"));
            let bytes = db.ann_memory_bytes() / n;
            drop(db);
            let file = dir.path().join("ann").join(format!("{id}.hnsw"));
            let mb = std::fs::metadata(file).expect("file").len() as f64 / 1e6;
            let db = open(dir.path());
            let at = Instant::now();
            first(&db);
            let load = at.elapsed().as_secs_f64();
            assert_eq!(db.ann_stats().loads, 1);
            let ef = db.begin().tuned_ef(&s, "emb", 10).expect("ef");
            println!(
                "{quantization:?},{build:.1},{bytes},{mb:.1},{load:.2},{}",
                ef.unwrap_or(0)
            );
            let t = db.begin();
            for ef in [40, 80, 160, 320].into_iter().chain(ef) {
                let run = || -> usize {
                    let one = |(q, want): (&Vec<f32>, &HashSet<String>)| {
                        let hits = t.vector_search_ann(&s, "emb", q, 10, ef).expect("search");
                        ids(&hits).iter().filter(|i| want.contains(*i)).count()
                    };
                    queries.iter().zip(&truth).map(one).sum()
                };
                let found = run(); // garam karne wala pass
                let mut times: Vec<f64> = (0..3)
                    .map(|_| {
                        let at = Instant::now();
                        run();
                        at.elapsed().as_secs_f64()
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                let recall = found as f64 / (queries.len() * 10) as f64;
                let qps = queries.len() as f64 / times[1];
                sweep.push_str(&format!("{quantization:?},{ef},{recall:.4},{qps:.0}\n"));
            }
            s
        };
        assert_eq!(s.vector_cols[0].index_id, id);
    }
    println!("{sweep}");
}
