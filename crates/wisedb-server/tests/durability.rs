//! Day 40 (gRPC): `ExecuteRequest.durability` sirf us request ke commits par lagta hai.

use std::sync::Arc;

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{Durability, ErrorCode, ExecuteRequest};
use wisedb_server::{WiseDbServer, WiseDbService};
use wisedb_storage::{Db, DbOptions, MvccDb};
use wisedb_txn::TxnManager;

#[tokio::test]
async fn request_durability_applies_to_execute_and_stream_for_that_request_only() {
    let dir = TempDir::new().unwrap();
    // Ek ghante ki window: fsync sirf Strict commit se.
    let db = Db::open_with_options(
        dir.path(),
        DbOptions {
            async_sync_ms: 3_600_000,
            ..DbOptions::default()
        },
    )
    .unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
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
    let session_id = client
        .open_session(wisedb_server::pb::OpenSessionRequest {})
        .await
        .unwrap()
        .into_inner()
        .session_id;
    let request = |text: &str, durability: Durability| ExecuteRequest {
        session_id: session_id.clone(),
        text: text.to_string(),
        durability: durability as i32,
        ..Default::default()
    };
    let syncs = || mgr.engine().inner().metrics().group_syncs;

    let made = client
        .execute(request(
            "kw_make kw_tbl t ( id t_int ) kw_key ( id )",
            Durability::Default,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(made.code, ErrorCode::Ok as i32, "{}", made.error);

    // Async request: koi fsync nahi.
    let before = syncs();
    let r = client
        .execute(request("kw_put t ( id ) kw_rows (1)", Durability::Async))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r.code, ErrorCode::Ok as i32, "{}", r.error);
    assert_eq!(syncs(), before);
    // Usi session ki agli (default) request par pichhla level nahi chipakta.
    client
        .execute(request("kw_put t ( id ) kw_rows (2)", Durability::Default))
        .await
        .unwrap();
    assert!(syncs() > before);

    // Streaming raasta bhi wahi field maanta hai.
    let before = syncs();
    let mut stream = client
        .execute_stream(request("kw_put t ( id ) kw_rows (3)", Durability::Async))
        .await
        .unwrap()
        .into_inner();
    while let Some(chunk) = stream.message().await.unwrap() {
        assert!(chunk.error.is_empty(), "{}", chunk.error);
    }
    assert_eq!(syncs(), before);
    let mut stream = client
        .execute_stream(request("kw_put t ( id ) kw_rows (4)", Durability::Default))
        .await
        .unwrap()
        .into_inner();
    while stream.message().await.unwrap().is_some() {}
    assert!(syncs() > before);

    // Anjaana level: saaf galti.
    let mut bad = request("kw_put t ( id ) kw_rows (5)", Durability::Default);
    bad.durability = 99;
    let status = client.execute(bad).await.unwrap_err();
    assert_eq!(status.code(), tonic::Code::InvalidArgument);
}
