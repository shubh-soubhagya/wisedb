//! gRPC `Execute` ke andar kai statements: commits pipeline hote hain (Day 39), fsync statements se bahut kam.

use std::sync::Arc;

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{Consistency, ErrorCode, ExecuteRequest};
use wisedb_server::{WiseDbServer, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

#[tokio::test]
async fn one_execute_with_many_statements_pipelines_commits() {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::new(lang, Executor::new(ModelDb::new(Arc::clone(&mgr))));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(WiseDbServer::new(svc))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let mut client = WiseDbClient::connect(format!("http://{addr}"))
        .await
        .unwrap();
    let mut text = vec!["kw_make kw_tbl t ( id t_int, v t_int ) kw_key ( id )".to_string()];
    text.extend((0..50).map(|i| format!("kw_put t ( id, v ) kw_rows ({i}, 1)")));
    let before = mgr.engine().inner().metrics().group_syncs;
    // Consistency level diya hua: uska nateeja response mein nahi aana chahiye.
    let response = client
        .execute(ExecuteRequest {
            text: text.join(" ; "),
            consistency: Consistency::Strong as i32,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response.code, ErrorCode::Ok as i32, "{}", response.error);
    assert_eq!(response.results.len(), 51);
    assert_eq!(mgr.last_committed().0, 51);
    let used = mgr.engine().inner().metrics().group_syncs - before;
    assert!(used <= 5, "51 statements ke liye {used} fsyncs");
}
