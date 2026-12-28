//! Vector ingest ka benchmark (Phase P, Kaam D): index pehle se bana ho, phir kai writers vectors daalein.
//! `cargo run --release -p wisedb-bench --bin bench_ann_ingest -- <base.fvecs> [rows] [writers]`.
//!
//! Naapta hai: commit ki raftaar, aakhri commit ke baad indexer kitna peeche (lag), searchable hone tak vectors/s,
//! graph ki RAM, aur recall@10 (`ef` 64, exact ke muqable).

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Durability, HnswSettings, Metric, ModelDb, TableSchema,
    VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const QUERIES: usize = 200;
const BATCH: usize = 100;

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
            hnsw: Some(HnswSettings::default()),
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

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .expect("istemaal: bench_ann_ingest <base.fvecs> [rows] [writers]");
    let rows: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(100_000);
    let writers: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(1).max(1);
    let mut all = read_fvecs(&path, rows + QUERIES);
    let queries = all.split_off(all.len() - QUERIES); // queries index mein nahi hain
    let dir = TempDir::new().expect("dir");
    let db = open(dir.path());
    let mut t = db.begin();
    let s = t
        .create_table(schema(queries[0].len() as u16))
        .expect("table");
    t.commit().expect("commit");
    // Khaali table par graph banao, taaki aage ka har vector indexer se jaaye.
    db.begin()
        .vector_search_ann(&s, "emb", &queries[0], 10, 64)
        .expect("search");

    let start = Instant::now();
    std::thread::scope(|scope| {
        for w in 0..writers {
            let (db, s, all) = (&db, &s, &all);
            scope.spawn(move || {
                for (c, chunk) in all.chunks(BATCH).enumerate().skip(w).step_by(writers) {
                    let mut t = db.begin();
                    for (i, v) in chunk.iter().enumerate() {
                        let id = (c * BATCH + i) as i64;
                        t.insert_row(s, vec![Datum::Int(id), Datum::Vector(v.clone())])
                            .expect("insert");
                    }
                    t.commit().expect("commit");
                }
            });
        }
    });
    let committed = start.elapsed().as_secs_f64();
    db.wait_ann_indexed();
    let indexed = start.elapsed().as_secs_f64();
    let n = all.len() as f64;
    println!(
        "rows={} dim={} writers={writers}: commit {:.0} vec/s, lag {:.2} s, searchable {:.0} vec/s, graph {:.1} MB, recall@10 {:.4}",
        all.len(),
        queries[0].len(),
        n / committed,
        indexed - committed,
        n / indexed,
        db.ann_memory_bytes() as f64 / 1e6,
        recall(&db, &s, &queries)
    );
}
