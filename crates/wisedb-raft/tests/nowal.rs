//! Day 69: state machine ka WAL band (Raft log hi WAL). "Crash" = node band karke `Db` drop karna: bina flush wala
//! MemTable data chala jaata hai, bilkul process marne jaisa.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openraft::async_runtime::watch::WatchReceiver;
use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_raft::{BoxFut, NodeOptions, RaftNode, Transport};
use wisedb_storage::{Db, DbOptions, MvccDb};
use wisedb_txn::TxnManager;

struct NoNet;

impl Transport for NoNet {
    fn call(&self, _: String, _: &'static str, _: Vec<u8>) -> BoxFut<Result<Vec<u8>, String>> {
        Box::pin(async { Err("ek hi node".to_string()) })
    }
}

fn lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

fn opts(snapshot_every: u64) -> NodeOptions {
    NodeOptions {
        election_min_ms: 200,
        election_max_ms: 400,
        heartbeat_ms: 60,
        snapshot_every,
        keep_after_snapshot: 0,
        ..NodeOptions::default()
    }
}

// Purana node apna folder lock thodi der baad chhodta hai: tab tak dobara koshish.
async fn engine(dir: &Path) -> Arc<Executor> {
    let options = DbOptions {
        wal_disabled: true,
        ..DbOptions::default()
    };
    let end = Instant::now() + Duration::from_secs(20);
    let db = loop {
        match Db::open_with_options(dir.join("db"), options) {
            Ok(db) => break db,
            Err(e) => {
                assert!(Instant::now() < end, "engine nahi khula: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
    Arc::new(Executor::new(ModelDb::new(mgr)))
}

async fn start(dir: &Path, exec: &Arc<Executor>, snapshot_every: u64) -> Arc<RaftNode> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        match RaftNode::start(
            1,
            dir,
            Arc::clone(exec),
            Arc::new(NoNet),
            opts(snapshot_every),
        )
        .await
        {
            Ok(n) => return n,
            Err(e) => {
                assert!(Instant::now() < end, "node nahi chala: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(Instant::now() < end, "intezaar poora: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// Table `t` ke saare ids (None = table nahi).
fn ids(exec: &Executor) -> Option<BTreeSet<i64>> {
    let op = lang().parse("kw_get id kw_from t;").unwrap();
    match exec.execute(&mut Session::new(), op) {
        Ok(QueryResult::Rows { rows, .. }) => Some(
            rows.iter()
                .filter_map(|r| match r.first() {
                    Some(Datum::Int(i)) => Some(*i),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

async fn propose(node: &Arc<RaftNode>, text: &str) {
    let r = node.propose(lang().parse_script(text).unwrap()).await;
    assert_eq!(r.unwrap().error, None, "{text}");
}

async fn create_and_fill(node: &Arc<RaftNode>, rows: i64) {
    node.initialize([(1u64, "n1".to_string())].into())
        .await
        .unwrap();
    let n = Arc::clone(node);
    wait("leader", move || n.is_leader()).await;
    propose(node, "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    for i in 0..rows {
        propose(node, &format!("kw_put t ( id ) kw_rows ({i});")).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unflushed_state_is_rebuilt_from_the_raft_log() {
    let dir = TempDir::new().unwrap();
    {
        let exec = engine(dir.path()).await;
        let node = start(dir.path(), &exec, 5000).await;
        create_and_fill(&node, 30).await;
        let (entries, _, syncs) = node.log_stats();
        assert!(entries >= 31 && syncs > 0, "{entries} {syncs}");
        node.shutdown().await.unwrap();
    }
    let exec = engine(dir.path()).await;
    // Sach mein WAL nahi tha: Raft se pehle database khaali.
    assert_eq!(ids(&exec), None);
    let node = start(dir.path(), &exec, 5000).await;
    let e = Arc::clone(&exec);
    wait("replay", move || ids(&e) == Some((0..30).collect())).await;
    // Replay ke baad naye writes bhi chalte hain.
    let n = Arc::clone(&node);
    wait("leader", move || n.is_leader()).await;
    propose(&node, "kw_put t ( id ) kw_rows (100);").await;
    assert_eq!(ids(&exec).unwrap().len(), 31);
    node.shutdown().await.unwrap();
}

// Snapshot har 10 entries par aur log mein kuch extra nahi: purge hua hua data SSTables mein hona hi chahiye, warna restart
// par openraft "state machine is behind the purged logs" kehkar ruk jaata.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_log_is_only_purged_up_to_what_has_been_flushed() {
    let dir = TempDir::new().unwrap();
    {
        let exec = engine(dir.path()).await;
        let node = start(dir.path(), &exec, 10).await;
        create_and_fill(&node, 60).await;
        let n = Arc::clone(&node);
        wait("purge", move || {
            let m = n.raft().metrics().borrow_watched().clone();
            m.purged.is_some_and(|p| p.index >= 20)
        })
        .await;
        node.shutdown().await.unwrap();
    }
    let exec = engine(dir.path()).await;
    // Purged hissa disk par hai, Raft ke bina bhi.
    assert!(ids(&exec).is_some_and(|got| got.len() >= 10));
    let node = start(dir.path(), &exec, 10).await;
    let e = Arc::clone(&exec);
    wait("replay", move || ids(&e) == Some((0..60).collect())).await;
    assert!(node.is_healthy(), "{:?}", node.fatal_error());
    node.shutdown().await.unwrap();
}
