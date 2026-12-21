//! Fail-stop: disk/IO error replicated apply mein "command fail" nahi maana jaata; node ruk jaata hai aur data/marker aage nahi
//! badhta. Logical error (duplicate pk) pehle ki tarah command-fail hi hai.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_exec::{Applier, ExecError, Executor, LocalApplier, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{ModelDb, ModelTxn};
use wisedb_raft::{BoxFut, NodeOptions, ProposeError, RaftNode, Transport};
use wisedb_storage::{MvccDb, StorageError, Ts};
use wisedb_txn::{TxnError, TxnManager};

// Ek node ka cluster: network kabhi use nahi hota.
struct NoNet;
impl Transport for NoNet {
    fn call(&self, addr: String, _k: &'static str, _p: Vec<u8>) -> BoxFut<Result<Vec<u8>, String>> {
        Box::pin(async move { Err(format!("{addr}: network nahi")) })
    }
}

// Commit asli applier se, par agle `fail` commits disk error jaisa Err dete hain (phir theek). Sirf EK commit fail
// hona zaroori hai: asli disk-full par bada data batch fail hota hai par chhota marker write chal sakta hai, aur
// purana code tab marker aage badha kar write ko hamesha ke liye chhod deta tha.
struct Flaky {
    fail: Arc<AtomicUsize>,
}
impl Applier for Flaky {
    fn commit(&self, txn: ModelTxn) -> Result<Ts, ExecError> {
        let failing = self
            .fail
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        if failing {
            return Err(ExecError::Txn(TxnError::Storage(StorageError::Io(
                std::io::Error::other("disk full (nakli)"),
            ))));
        }
        LocalApplier.commit(txn)
    }
}

fn lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

#[test]
fn only_storage_and_conflict_errors_are_node_local() {
    let io = || StorageError::Io(std::io::Error::other("x"));
    assert!(ExecError::Txn(TxnError::Storage(io())).is_node_local());
    assert!(ExecError::Txn(TxnError::Conflict).is_node_local());
    assert!(
        ExecError::Model(wisedb_model::ModelError::Txn(TxnError::Storage(io()))).is_node_local()
    );
    // command ki apni galtiyan: har node par wahi, node-local nahi
    assert!(!ExecError::NoSuchTable("t".into()).is_node_local());
    assert!(!ExecError::BadValue("x".into()).is_node_local());
    assert!(!ExecError::Txn(TxnError::ReservedKey).is_node_local());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disk_error_in_apply_stops_the_node_instead_of_skipping_the_write() {
    let dir = TempDir::new().unwrap();
    let engine = MvccDb::open(dir.path().join("data")).unwrap();
    let mgr = TxnManager::open(Arc::new(engine)).unwrap();
    let fail = Arc::new(AtomicUsize::new(0));
    let exec = Arc::new(Executor::with_applier(
        ModelDb::new(mgr),
        Box::new(Flaky {
            fail: Arc::clone(&fail),
        }),
    ));
    let opts = NodeOptions {
        election_min_ms: 200,
        election_max_ms: 400,
        heartbeat_ms: 60,
        snapshot_every: 5000,
        keep_after_snapshot: 1000,
        ..NodeOptions::default()
    };
    let node = RaftNode::start(1, dir.path(), Arc::clone(&exec), Arc::new(NoNet), opts)
        .await
        .unwrap();
    node.initialize([(1u64, "node1".to_string())].into())
        .await
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !node.is_leader() {
        assert!(Instant::now() < end, "leader nahi bana");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let l = lang();
    let ops = |t: &str| l.parse_script(t).unwrap();

    // 1. normal command theek
    let r = node
        .propose(ops("kw_make kw_tbl t ( id t_int ) kw_key ( id );"))
        .await
        .unwrap();
    assert!(r.error.is_none());
    // 2. logical galti (duplicate pk) abhi bhi "command fail": Ok(CommandResult{error: Some}), node chalta rehta hai
    node.propose(ops("kw_put t ( id ) kw_rows (1);"))
        .await
        .unwrap();
    let dup = node
        .propose(ops("kw_put t ( id ) kw_rows (1);"))
        .await
        .unwrap();
    assert!(
        dup.error.is_some(),
        "duplicate pk command-fail hona chahiye"
    );

    // Fail-stop se pehle node theek hai.
    assert!(node.is_healthy() && node.fatal_error().is_none());

    // 3. disk error: ye command-fail NAHI, propose Err (node ruka)
    fail.store(1, Ordering::SeqCst); // sirf agla commit fail
    let res = tokio::time::timeout(
        Duration::from_secs(15),
        node.propose(ops("kw_put t ( id ) kw_rows (2);")),
    )
    .await
    .expect("propose atak gaya");
    assert!(
        matches!(res, Err(ProposeError::Raft(_))),
        "disk error par propose Err(Raft) chahiye tha, mila {res:?}"
    );
    // 3b. Node ab "zombie" nahi: health check fatal batata hai (server isi se process band karta hai). Metrics async update
    // hote hain, isliye condition ka intezaar (timeout ke saath), sleep ke bharose assert nahi.
    let end = Instant::now() + Duration::from_secs(15);
    while node.is_healthy() {
        assert!(
            Instant::now() < end,
            "fail-stop ke baad bhi node healthy dikhta hai"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(node.fatal_error().is_some());
    // 4. write kahin nahi hua
    let rows = match exec
        .execute(
            &mut Session::new(),
            l.parse("kw_get id kw_from t;").unwrap(),
        )
        .unwrap()
    {
        QueryResult::Rows { rows, .. } => rows.len(),
        o => panic!("{o:?}"),
    };
    assert_eq!(rows, 1, "fail hua write dikh raha hai");
}
