//! HNSW checkpoint file ka benchmark (Day 61):
//! `cargo run --release -p wisedb-bench --bin bench_ann_load -- <base.fvecs> [rows]`.
//!
//! Vectors DB mein daalta hai, phir naapta hai: storage se poora build, checkpoint, restart par file se load, dono ka
//! recall@10 (exact ke muqable), aur 30% delete ke baad cleanup. Har restart mein OS page cache garam hai.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Durability, Metric, ModelDb, TableSchema, VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const QUERIES: usize = 200;

// fvecs: har row `dim (i32 LE)` + `dim` f32. Pehli `limit` rows.
fn read_fvecs(path: &str, limit: usize) -> Vec<Vec<f32>> {
    let mut file = std::io::BufReader::new(std::fs::File::open(path).expect("fvecs file"));
    let mut out = Vec::with_capacity(limit);
    let mut head = [0u8; 4];
    while out.len() < limit && file.read_exact(&mut head).is_ok() {
        let mut row = vec![0u8; u32::from_le_bytes(head) as usize * 4];
        file.read_exact(&mut row).expect("adhoori row");
        out.push(
            row.as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        );
    }
    out
}

fn schema(dim: u16) -> TableSchema {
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
            metric: Metric::L2,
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

fn recall(db: &Arc<ModelDb>, s: &TableSchema, queries: &[Vec<f32>]) -> f64 {
    let t = db.begin();
    let mut found = 0;
    for q in queries {
        let exact = t.vector_search(s, "emb", q, 10).expect("exact");
        let want: HashSet<String> = exact.iter().map(|h| format!("{:?}", h.pk)).collect();
        let got = t.vector_search_ann(s, "emb", q, 10, 64).expect("ann");
        found += got
            .iter()
            .filter(|h| want.contains(&format!("{:?}", h.pk)))
            .count();
    }
    found as f64 / (queries.len() * 10) as f64
}

// Restart jaisa: DB kholo, pehli search ka waqt.
fn first_search(dir: &Path, s: &TableSchema, q: &[f32]) -> (Arc<ModelDb>, f64) {
    let db = open(dir);
    let at = Instant::now();
    db.begin()
        .vector_search_ann(s, "emb", q, 10, 64)
        .expect("search");
    (db, at.elapsed().as_secs_f64())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .expect("istemaal: bench_ann_load <base.fvecs> [rows]");
    let rows: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(100_000);
    let mut all = read_fvecs(&path, rows + QUERIES);
    let queries = all.split_off(all.len() - QUERIES); // queries index mein nahi hain
    let dir = TempDir::new().expect("dir");
    let s = {
        let db = open(dir.path());
        let mut t = db.begin();
        let s = t
            .create_table(schema(queries[0].len() as u16))
            .expect("table");
        t.commit().expect("commit");
        for (c, chunk) in all.chunks(1_000).enumerate() {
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
    println!("rows={} dim={}", all.len(), queries[0].len());

    let (db, build) = first_search(dir.path(), &s, &queries[0]);
    println!(
        "restart, file nahi: pehli search (poora build) {build:.2} s, recall@10 {:.4}",
        recall(&db, &s, &queries)
    );

    // Checkpoint, aur usi waqt chalti searches ki sabse lambi.
    db.wait_ann_indexed();
    let done = AtomicBool::new(false);
    let (took, worst) = std::thread::scope(|scope| {
        let searcher = scope.spawn(|| {
            let mut worst = Duration::ZERO;
            for q in queries.iter().cycle() {
                let at = Instant::now();
                db.begin()
                    .vector_search_ann(&s, "emb", q, 10, 64)
                    .expect("search");
                worst = worst.max(at.elapsed());
                if done.load(Ordering::Relaxed) {
                    break;
                }
            }
            worst
        });
        let at = Instant::now();
        assert!(db.checkpoint_ann(id).expect("checkpoint"));
        let took = at.elapsed();
        done.store(true, Ordering::Relaxed);
        (took, searcher.join().expect("searcher"))
    });
    let file = dir.path().join("ann").join(format!("{id}.hnsw"));
    println!(
        "checkpoint: {:.2} s, {:.1} MB; us dauran sabse lambi search {:.1} ms",
        took.as_secs_f64(),
        std::fs::metadata(&file).expect("file").len() as f64 / 1e6,
        worst.as_secs_f64() * 1000.0
    );
    drop(db);

    for run in 1..=3 {
        let (db, load) = first_search(dir.path(), &s, &queries[0]);
        assert_eq!(db.ann_stats().loads, 1);
        println!(
            "restart {run}, file se: pehli search {load:.2} s ({:.0}x tez), recall@10 {:.4}",
            build / load,
            recall(&db, &s, &queries)
        );
    }

    // 30% delete, phir cleanup.
    let db = open(dir.path());
    recall(&db, &s, &queries);
    db.pause_ann_indexer(true); // background cleanup hamare naap se pehle na chale
    let mut t = db.begin();
    for i in 0..all.len() * 3 / 10 {
        t.delete_row(&s, &[Datum::Int(i as i64)]).expect("delete");
    }
    t.commit().expect("commit");
    let before = recall(&db, &s, &queries);
    let bytes = db.ann_memory_bytes();
    db.pause_ann_indexer(false);
    let at = Instant::now();
    while db.ann_stats().cleanups == 0 {
        std::thread::sleep(Duration::from_millis(20));
    }
    println!(
        "30% delete: log lagana + cleanup {:.2} s, memory {:.1} -> {:.1} MB, recall@10 {before:.4} -> {:.4}",
        at.elapsed().as_secs_f64(),
        bytes as f64 / 1e6,
        db.ann_memory_bytes() as f64 / 1e6,
        recall(&db, &s, &queries)
    );
}
