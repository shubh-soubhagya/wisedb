//! Vector ingest + search benchmark (Day 36): `cargo run --release -p wisedb-bench --bin bench_ann [rows]`.
//! Graph pehle se bana hota hai; 16 writer threads ek-ek row commit karte hain aur 4 searcher threads saath-saath
//! search karte hain. Ingest txn/s, ingest ke dauran search latency, aur baad mein recall@10 naapta hai.
//! "Pehle" wale numbers isi file ke pehle version se aaye the (bina indexer wali lines ke), workload wahi.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_model::{
    ColType, ColumnDef, DataModel, Datum, Metric, ModelDb, TableSchema, VectorColDef,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const DIM: u16 = 32;
const WRITERS: usize = 16;
const SEARCHERS: usize = 4;

// Chhota deterministic random (LCG): same seed = same vector.
fn vector(seed: u64) -> Vec<f32> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
    (0..DIM)
        .map(|_| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((x >> 40) as f32 / 16_777_216.0) - 0.5
        })
        .collect()
}

fn schema() -> TableSchema {
    TableSchema {
        durability: None,
        id: 0,
        name: "items".into(),
        model: DataModel::Relational,
        columns: vec![
            ColumnDef {
                name: "id".into(),
                ty: ColType::Int,
                nullable: false,
            },
            ColumnDef {
                name: "emb".into(),
                ty: ColType::Vector { dim: DIM },
                nullable: true,
            },
        ],
        primary_key: vec![0],
        partition_key: vec![],
        clustering_key: vec![],
        vector_cols: vec![VectorColDef {
            col: 1,
            dim: DIM,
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

fn percentile(sorted: &[Duration], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f64 * p) as usize;
    sorted[i].as_secs_f64() * 1000.0
}

fn main() {
    let rows: i64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(100_000);
    let dir = TempDir::new().expect("dir");
    let engine = Arc::new(MvccDb::open(dir.path()).expect("engine"));
    let db = ModelDb::new(TxnManager::open(engine).expect("txn"));

    let mut t = db.begin();
    let s = t.create_table(schema()).expect("table");
    t.commit().expect("commit");
    // Khaali graph pehle bana lo, taaki ingest ke dauran har commit index ka kaam kare.
    db.begin()
        .vector_search_ann(&s, "emb", &vector(1), 1, 64)
        .expect("warmup");

    let next = Arc::new(AtomicI64::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let writers: Vec<_> = (0..WRITERS)
        .map(|_| {
            let (db, s, next) = (Arc::clone(&db), s.clone(), Arc::clone(&next));
            std::thread::spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= rows {
                    break;
                }
                let mut t = db.begin();
                t.insert_row(
                    &s,
                    vec![Datum::Int(i), Datum::Vector(vector(i as u64 + 10))],
                )
                .expect("insert");
                t.commit().expect("commit");
            })
        })
        .collect();
    let searchers: Vec<_> = (0..SEARCHERS)
        .map(|w| {
            let (db, s, done) = (Arc::clone(&db), s.clone(), Arc::clone(&done));
            std::thread::spawn(move || {
                let mut times = Vec::new();
                let mut n = w as u64 * 1_000_000;
                while !done.load(Ordering::Relaxed) {
                    n += 1;
                    let q = vector(n);
                    let at = Instant::now();
                    db.begin()
                        .vector_search_ann(&s, "emb", &q, 10, 64)
                        .expect("search");
                    times.push(at.elapsed());
                    // Searcher CPU ko poora na kha jaye: 5 ms saans.
                    std::thread::sleep(Duration::from_millis(5));
                }
                times
            })
        })
        .collect();
    for w in writers {
        w.join().expect("writer");
    }
    let ingest = start.elapsed();
    let stats = db.ann_stats();
    done.store(true, Ordering::Relaxed);
    let mut times: Vec<Duration> = searchers
        .into_iter()
        .flat_map(|h| h.join().expect("searcher"))
        .collect();
    times.sort();

    // Indexer ko baaki kaam karne do aur naapo ki kitni der lagi.
    let catch = Instant::now();
    db.wait_ann_indexed();
    let catch_up = catch.elapsed();

    // Recall@10: ingest ke turant baad, exact (brute force) ke muqable.
    let queries = 50u64;
    let mut hit = 0usize;
    let recall_start = Instant::now();
    let mut ann_times = Vec::new();
    for q in 0..queries {
        let query = vector(5_000_000_000 + q);
        let t = db.begin();
        let exact: HashSet<i64> = t
            .vector_search(&s, "emb", &query, 10)
            .expect("exact")
            .iter()
            .filter_map(|h| match h.pk.first() {
                Some(Datum::Int(i)) => Some(*i),
                _ => None,
            })
            .collect();
        let at = Instant::now();
        let ann = t
            .vector_search_ann(&s, "emb", &query, 10, 128)
            .expect("ann");
        ann_times.push(at.elapsed());
        hit += ann
            .iter()
            .filter(|h| matches!(h.pk.first(), Some(Datum::Int(i)) if exact.contains(i)))
            .count();
    }
    ann_times.sort();
    println!("rows={rows} dim={DIM} writers={WRITERS} searchers={SEARCHERS}");
    println!(
        "ingest: {:.1} s = {:.0} txn/s",
        ingest.as_secs_f64(),
        rows as f64 / ingest.as_secs_f64()
    );
    println!(
        "search during ingest: n={} p50={:.2} ms p99={:.2} ms max={:.2} ms",
        times.len(),
        percentile(&times, 0.50),
        percentile(&times, 0.99),
        percentile(&times, 1.0)
    );
    println!(
        "indexer: delta at end of ingest={} lag={} ms, catch-up={:.1} s, throttled commits={}, max search lock wait={:.2} ms",
        stats.delta,
        stats.lag_ms,
        catch_up.as_secs_f64(),
        stats.throttled,
        db.ann_stats().max_search_wait_us as f64 / 1000.0
    );
    println!(
        "after ingest: recall@10={:.3} ann p50={:.2} ms p99={:.2} ms ({:.1} s)",
        hit as f64 / (queries as usize * 10) as f64,
        percentile(&ann_times, 0.50),
        percentile(&ann_times, 0.99),
        recall_start.elapsed().as_secs_f64()
    );

    // Flush + poora compaction ke baad wahi queries: LSM ki haalat ka asar alag dikhe.
    let lsm = db.manager().engine().inner();
    lsm.flush().expect("flush");
    lsm.compact_all().expect("compact");
    let mut after = Vec::new();
    for q in 0..queries {
        let query = vector(5_000_000_000 + q);
        let t = db.begin();
        let at = Instant::now();
        t.vector_search_ann(&s, "emb", &query, 10, 128)
            .expect("ann");
        after.push(at.elapsed());
    }
    after.sort();
    println!(
        "after full compaction: ann p50={:.2} ms p99={:.2} ms",
        percentile(&after, 0.50),
        percentile(&after, 0.99)
    );
}
