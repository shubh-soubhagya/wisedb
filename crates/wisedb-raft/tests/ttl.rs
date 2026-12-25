//! Day 51: ek-node cluster par TTL. Leader apni ghadi entry mein likhta hai; state machine ki ghadi peeche nahi jaati.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_raft::{BoxFut, NodeOptions, RaftNode, Transport};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct NoNet;
impl Transport for NoNet {
    fn call(&self, addr: String, _k: &'static str, _p: Vec<u8>) -> BoxFut<Result<Vec<u8>, String>> {
        Box::pin(async move { Err(format!("{addr}: network nahi")) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn leader_stamps_its_clock_and_it_never_goes_back() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Arc::new(MvccDb::open(dir.path().join("db")).unwrap());
    let clock = Arc::new(AtomicU64::new(1000));
    let c = Arc::clone(&clock);
    engine.set_clock(Arc::new(move || c.load(Ordering::SeqCst)));
    let exec = Arc::new(Executor::new(ModelDb::new(
        TxnManager::open(engine).unwrap(),
    )));
    let node = RaftNode::start(
        1,
        dir.path(),
        Arc::clone(&exec),
        Arc::new(NoNet),
        NodeOptions::default(),
    )
    .await
    .unwrap();
    node.initialize(BTreeMap::from([(1, "n1".to_string())]))
        .await
        .unwrap();
    // Leader banne ka intezaar (deadline ke saath).
    let end = Instant::now() + Duration::from_secs(20);
    while !node.is_leader() {
        assert!(Instant::now() < end, "leader nahi bana");
        tokio::task::yield_now().await;
    }
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let run = |text: &str| {
        let op = lang.parse(text).unwrap();
        let node = Arc::clone(&node);
        async move { node.propose(vec![op]).await.unwrap().error }
    };
    assert_eq!(
        run("kw_make kw_tbl t ( id t_int ) kw_key ( id )").await,
        None
    );
    assert_eq!(run("kw_put t ( id ) kw_rows ( 1 ) kw_ttl 10").await, None);
    assert!(run("kw_put t ( id ) kw_rows ( 1 )").await.is_some());
    // Cluster ghadi aage badhao, phir leader ki ghadi peeche (jaise naya leader): waqt wapas nahi aata.
    clock.store(2000, Ordering::SeqCst);
    assert_eq!(run("kw_put t ( id ) kw_rows ( 2 )").await, None);
    clock.store(1000, Ordering::SeqCst);
    assert_eq!(run("kw_put t ( id ) kw_rows ( 1 )").await, None);
    assert_eq!(exec.db().manager().engine().expiry_ceiling(), 2000);
}
