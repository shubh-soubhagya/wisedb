//! Commit-path benchmark (Day 35): `cargo run --release -p wisedb-bench --bin bench_commit`.
//! (A) txn layer: T threads, har ek autocommit single-row insert (har commit ek fsync): txn/s. Group commit se concurrent
//!     commits ek fsync baant sakte hain.
//! (B) Raft (1-node, network nahi): T concurrent proposers, har ek single-row insert command: writes/s. Raft log fsync aur
//!     state-machine apply dono naapta hai.
//! Numbers machine par nirbhar hain; `docs/benchmark.md` mein "pehle" aur "baad" ke run likhe hain.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{Executor, Session};
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_raft::{BoxFut, NodeOptions, RaftNode, Transport};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn lang() -> Arc<Language> {
    Arc::new(Language::from_toml(include_str!("../../../../lang/test.lang.toml")).expect("lang"))
}

fn fresh(dir: &TempDir) -> Arc<Executor> {
    let engine = Arc::new(MvccDb::open(dir.path().join("db")).expect("engine"));
    let mgr = TxnManager::open(engine).expect("txn");
    Arc::new(Executor::new(ModelDb::new(mgr)))
}

// (A) T threads x per_thread inserts, har insert apna autocommit transaction.
fn txn_layer(threads: usize, per_thread: usize) -> f64 {
    let dir = TempDir::new().expect("dir");
    std::fs::create_dir_all(dir.path().join("db")).expect("mkdir");
    let exec = fresh(&dir);
    let l = lang();
    let mut s = Session::new();
    let op = l
        .parse("kw_make kw_tbl t ( id t_int, v t_int ) kw_key ( id )")
        .expect("parse");
    exec.execute(&mut s, op).expect("create");
    let t0 = Instant::now();
    let handles: Vec<_> = (0..threads)
        .map(|t| {
            let (exec, l) = (Arc::clone(&exec), Arc::clone(&l));
            std::thread::spawn(move || {
                let mut s = Session::new();
                for i in 0..per_thread {
                    let id = t * per_thread + i;
                    let op = l
                        .parse(&format!("kw_put t ( id, v ) kw_rows ({id}, {t})"))
                        .expect("parse");
                    exec.execute(&mut s, op).expect("insert");
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("thread");
    }
    (threads * per_thread) as f64 / t0.elapsed().as_secs_f64()
}

struct NoNet;
impl Transport for NoNet {
    fn call(&self, addr: String, _k: &'static str, _p: Vec<u8>) -> BoxFut<Result<Vec<u8>, String>> {
        Box::pin(async move { Err(format!("{addr}: network nahi")) })
    }
}

// (B) 1-node Raft: `proposers` concurrent tasks x per inserts.
async fn raft_writes(proposers: usize, per: usize) -> f64 {
    let dir = TempDir::new().expect("dir");
    std::fs::create_dir_all(dir.path().join("db")).expect("mkdir");
    let exec = fresh(&dir);
    let l = lang();
    let opts = NodeOptions {
        election_min_ms: 200,
        election_max_ms: 400,
        heartbeat_ms: 60,
        ..NodeOptions::default()
    };
    let node = RaftNode::start(1, dir.path(), Arc::clone(&exec), Arc::new(NoNet), opts)
        .await
        .expect("start");
    node.initialize([(1u64, "n1".to_string())].into())
        .await
        .expect("init");
    while !node.is_leader() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    node.propose(
        l.parse_script("kw_make kw_tbl t ( id t_int, v t_int ) kw_key ( id )")
            .expect("parse"),
    )
    .await
    .expect("create");
    let t0 = Instant::now();
    let mut tasks = Vec::new();
    for p in 0..proposers {
        let (node, l) = (Arc::clone(&node), Arc::clone(&l));
        tasks.push(tokio::spawn(async move {
            for i in 0..per {
                let id = p * per + i;
                let ops = l
                    .parse_script(&format!("kw_put t ( id, v ) kw_rows ({id}, {p})"))
                    .expect("parse");
                node.propose(ops).await.expect("propose");
            }
        }));
    }
    for t in tasks {
        t.await.expect("task");
    }
    let rate = (proposers * per) as f64 / t0.elapsed().as_secs_f64();
    let _ = node.shutdown().await;
    rate
}

fn main() {
    println!("| scenario | threads | ops/s |\n|---|---|---|");
    for threads in [1usize, 4, 16] {
        // Total ~800 inserts har run mein (1 thread par 300: har insert ek fsync, dheema).
        let per = if threads == 1 { 300 } else { 800 / threads };
        println!(
            "| txn layer: autocommit insert | {threads} | {:.0} |",
            txn_layer(threads, per)
        );
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("runtime");
    for proposers in [1usize, 16] {
        let per = if proposers == 1 { 150 } else { 20 };
        let rate = rt.block_on(raft_writes(proposers, per));
        println!("| raft 1-node: propose insert | {proposers} | {rate:.0} |");
    }
}
