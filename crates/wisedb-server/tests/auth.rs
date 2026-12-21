//! Auth: sahi token ke bina na `Execute` chalta na `Raft`; sahi token se chalta hai.

use std::sync::Arc;

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use tonic::{Code, Request};
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::auth::attach;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{ExecuteRequest, RaftMessage};
use wisedb_server::{secured, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const TOKEN: &str = "correct-horse-battery-staple";

async fn start(token: Option<&str>) -> (TempDir, WiseDbClient<Channel>) {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::new(lang, Executor::new(ModelDb::new(mgr)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let token: Option<Arc<str>> = token.map(Into::into);
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(secured(svc, token))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let c = WiseDbClient::connect(format!("http://{addr}"))
        .await
        .unwrap();
    (dir, c)
}

fn exec_req(token: Option<&str>) -> Request<ExecuteRequest> {
    let mut r = Request::new(ExecuteRequest {
        session_id: String::new(),
        text: "kw_kvput 'a' 'b'; kw_kvget 'a';".into(),
        consistency: 0,
    });
    attach(&mut r, token).unwrap();
    r
}

#[tokio::test]
async fn execute_needs_the_right_token() {
    let (_d, mut c) = start(Some(TOKEN)).await;
    // token nahi
    let e = c.execute(exec_req(None)).await.unwrap_err();
    assert_eq!(e.code(), Code::Unauthenticated);
    // galat token (same lambai bhi, alag lambai bhi)
    for bad in ["correct-horse-battery-stapl3", "x"] {
        let e = c.execute(exec_req(Some(bad))).await.unwrap_err();
        assert_eq!(e.code(), Code::Unauthenticated, "{bad}");
    }
    // sahi token
    let r = c.execute(exec_req(Some(TOKEN))).await.unwrap().into_inner();
    assert!(r.error.is_empty(), "{}", r.error);
}

#[tokio::test]
async fn raft_rpc_is_protected_too() {
    let (_d, mut c) = start(Some(TOKEN)).await;
    let msg = || RaftMessage {
        kind: "vote".into(),
        payload: vec![],
        error: String::new(),
    };
    // bina token: auth se hi mana (Raft handler tak pahunchta hi nahi)
    let e = c.raft(Request::new(msg())).await.unwrap_err();
    assert_eq!(e.code(), Code::Unauthenticated);
    // galat token bhi mana
    let mut r = Request::new(msg());
    attach(&mut r, Some("wrong-token-wrong-token")).unwrap();
    let e = c.raft(r).await.unwrap_err();
    assert_eq!(e.code(), Code::Unauthenticated);
    // sahi token: auth paar, par ye server cluster mode mein nahi (alag error = handler tak pahunche)
    let mut r = Request::new(msg());
    attach(&mut r, Some(TOKEN)).unwrap();
    let e = c.raft(r).await.unwrap_err();
    assert_eq!(e.code(), Code::FailedPrecondition);
}

#[tokio::test]
async fn no_token_configured_means_open() {
    let (_d, mut c) = start(None).await;
    let r = c.execute(exec_req(None)).await.unwrap().into_inner();
    assert!(r.error.is_empty(), "{}", r.error);
}
