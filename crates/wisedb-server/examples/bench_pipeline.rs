//! Commit pipeline benchmark (Day 39): `cargo run --release -p wisedb-server --example bench_pipeline`.
//!
//! Sirf purani public API use karta hai, isliye yahi file Day 39 se pehle wale commit par bhi chalti hai ("pehle" number):
//! (A) 1 client, har `Execute` mein ek insert (har txn apna fsync; dono code par lagbhag barabar hona chahiye);
//! (B) 1 client, har `Execute` mein 100 inserts (naye code mein commits pipeline hote hain, purane mein ek-ek fsync);
//! (C) 64 threads, `TxnManager::commit` alag-alag keys par (conflict shards ka asar).
//! gRPC service ko seedha (bina network) bulaya jaata hai. Numbers machine par nirbhar hain.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use tonic::Request;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_server::WiseDb;
use wisedb_server::pb::ExecuteRequest;
use wisedb_server::WiseDbService;
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

type Failure = Box<dyn std::error::Error + Send + Sync>;

// Ek scenario ki line: txn/s aur har txn par kitne fsync.
fn report(name: &str, txns: usize, started: Instant, fsyncs: u64) {
    let secs = started.elapsed().as_secs_f64();
    println!(
        "| {name} | {txns} | {:.0} | {:.3} |",
        txns as f64 / secs,
        fsyncs as f64 / txns as f64
    );
}

fn open(dir: &TempDir) -> Result<Arc<TxnManager>, Failure> {
    Ok(TxnManager::open(Arc::new(MvccDb::open(dir.path())?))?)
}

async fn run(svc: &WiseDbService, text: String) -> Result<(), Failure> {
    let response = svc
        .execute(Request::new(ExecuteRequest {
            text,
            ..Default::default()
        }))
        .await?
        .into_inner();
    if !response.error.is_empty() {
        return Err(response.error.into());
    }
    Ok(())
}

// (A) aur (B): ek client, `per_request` inserts har request mein.
async fn one_client(name: &str, txns: usize, per_request: usize) -> Result<(), Failure> {
    let dir = TempDir::new()?;
    let mgr = open(&dir)?;
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml"))?;
    let svc = WiseDbService::new(lang, Executor::new(ModelDb::new(Arc::clone(&mgr))));
    run(
        &svc,
        "kw_make kw_tbl t ( id t_int, v t_int ) kw_key ( id )".to_string(),
    )
    .await?;
    let before = mgr.engine().inner().metrics().group_syncs;
    let started = Instant::now();
    let ids: Vec<usize> = (0..txns).collect();
    for chunk in ids.chunks(per_request) {
        let text: Vec<String> = chunk
            .iter()
            .map(|id| format!("kw_put t ( id, v ) kw_rows ({id}, 1)"))
            .collect();
        run(&svc, text.join(" ; ")).await?;
    }
    let fsyncs = mgr.engine().inner().metrics().group_syncs - before;
    report(name, txns, started, fsyncs);
    Ok(())
}

// (C): `threads` threads, har ek apni keys par.
fn disjoint(threads: usize, per_thread: usize) -> Result<(), Failure> {
    let dir = TempDir::new()?;
    let mgr = open(&dir)?;
    let before = mgr.engine().inner().metrics().group_syncs;
    let started = Instant::now();
    let workers: Vec<_> = (0..threads)
        .map(|t| {
            let mgr = Arc::clone(&mgr);
            std::thread::spawn(move || -> Result<(), Failure> {
                for i in 0..per_thread {
                    let mut txn = mgr.begin();
                    txn.put(format!("k{t:03}-{i:06}").as_bytes(), b"value")?;
                    txn.commit()?;
                }
                Ok(())
            })
        })
        .collect();
    for worker in workers {
        worker.join().map_err(|_| "thread panic")??;
    }
    let fsyncs = mgr.engine().inner().metrics().group_syncs - before;
    report(
        &format!("{threads} threads, disjoint keys"),
        threads * per_thread,
        started,
        fsyncs,
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Failure> {
    println!("| scenario | txns | txn/s | fsync per txn |\n|---|---|---|---|");
    one_client("1 client, sequential (1 per Execute)", 1000, 1).await?;
    one_client("1 client, pipelined (100 per Execute)", 5000, 100).await?;
    disjoint(64, 200)?;
    Ok(())
}
