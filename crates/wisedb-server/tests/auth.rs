//! Auth: sahi token ke bina `Execute` nahi chalta; client port par Raft/admin RPC hain hi nahi.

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
use wisedb_server::pb::wise_db_peer_client::WiseDbPeerClient;
use wisedb_server::pb::{ClusterStatusRequest, ExecuteRequest, RaftMessage};
use wisedb_server::{secured, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const TOKEN: &str = "correct-horse-battery-staple";

async fn start(token: Option<&str>) -> (TempDir, (WiseDbClient<Channel>, Channel)) {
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
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{addr}"))
        .unwrap()
        .connect()
        .await
        .unwrap();
    (dir, (WiseDbClient::new(channel.clone()), channel))
}

fn exec_req(token: Option<&str>) -> Request<ExecuteRequest> {
    let mut r = Request::new(ExecuteRequest {
        session_id: String::new(),
        text: "kw_kvput 'a' 'b'; kw_kvget 'a';".into(),
        consistency: 0,
        ..Default::default()
    });
    attach(&mut r, token).unwrap();
    r
}

#[tokio::test]
async fn execute_needs_the_right_token() {
    let (_d, (mut c, _ch)) = start(Some(TOKEN)).await;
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

// Client port par Raft/admin RPC hain hi nahi (peer service alag port par): sahi client token ke saath bhi Unimplemented.
#[tokio::test]
async fn client_port_has_no_raft_or_admin_rpc() {
    let (_d, (_c, ch)) = start(Some(TOKEN)).await;
    // Wahi channel, par peer service ka client: server ne ye service register hi nahi ki.
    let mut peer = WiseDbPeerClient::new(ch);
    let mut r = Request::new(RaftMessage {
        kind: "vote".into(),
        payload: vec![],
        error: String::new(),
    });
    attach(&mut r, Some(TOKEN)).unwrap();
    let e = peer.raft(r).await.unwrap_err();
    assert_eq!(e.code(), Code::Unimplemented);
    let mut r = Request::new(ClusterStatusRequest {});
    attach(&mut r, Some(TOKEN)).unwrap();
    let e = peer.cluster_status(r).await.unwrap_err();
    assert_eq!(e.code(), Code::Unimplemented);
}

#[tokio::test]
async fn no_token_configured_means_open() {
    let (_d, (mut c, _ch)) = start(None).await;
    let r = c.execute(exec_req(None)).await.unwrap().into_inner();
    assert!(r.error.is_empty(), "{}", r.error);
}
