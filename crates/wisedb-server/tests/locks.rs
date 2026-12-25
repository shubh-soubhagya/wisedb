//! Day 42: row lock gRPC server par. Lock ke waiters admission ki saari jagah gher lein tab bhi holder ka Commit chalta hai.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{ErrorCode, ExecuteRequest, ExecuteResponse, OpenSessionRequest};
use wisedb_server::{serve, ServeConfig, ServiceConfig, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

async fn run(c: &mut WiseDbClient<Channel>, session: &str, text: &str) -> ExecuteResponse {
    c.execute(ExecuteRequest {
        session_id: session.into(),
        text: text.into(),
        ..Default::default()
    })
    .await
    .unwrap()
    .into_inner()
}

async fn ok(c: &mut WiseDbClient<Channel>, session: &str, text: &str) -> ExecuteResponse {
    let r = run(c, session, text).await;
    assert_eq!(r.error, "", "{text}");
    r
}

async fn session(c: &mut WiseDbClient<Channel>) -> String {
    c.open_session(OpenSessionRequest {})
        .await
        .unwrap()
        .into_inner()
        .session_id
}

// Ek hi in-flight permit: B ka lock wait use ghere hai. A (holder) phir bhi modify + commit kar sakta hai, dono raaston
// (Execute aur ExecuteStream) se.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lock_holder_is_not_starved_by_its_own_waiters() {
    for stream_commit in [false, true] {
        let dir = TempDir::new().unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
        // Starve hua to holder ke aane se pehle waiter timeout nahi hona chahiye: lamba wait.
        mgr.set_lock_wait(Duration::from_secs(25));
        let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
        let svc = WiseDbService::with_config(
            lang,
            Executor::new(ModelDb::new(Arc::clone(&mgr))),
            ServiceConfig {
                max_inflight: 1,
                max_queued: Some(0),
                ..ServiceConfig::default()
            },
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(serve(
            svc,
            TcpListenerStream::new(listener),
            ServeConfig {
                token: None,
                tls: None,
                drain: Duration::from_secs(5),
                peer: None,
            },
            std::future::pending(),
        ));
        let mut a = WiseDbClient::connect(addr.clone()).await.unwrap();
        let mut b = WiseDbClient::connect(addr).await.unwrap();
        ok(
            &mut a,
            "",
            "kw_make kw_tbl t ( id t_int, n t_int ) kw_key ( id )",
        )
        .await;
        ok(&mut a, "", "kw_put t ( id, n ) kw_rows (1, 0)").await;
        let (sa, sb) = (session(&mut a).await, session(&mut b).await);
        let hold = "kw_begin; kw_hold n kw_from t kw_when id == 1;";
        ok(&mut a, &sa, hold).await;
        let waiter = tokio::spawn(async move { run(&mut b, &sb, hold).await });
        let end = Instant::now() + Duration::from_secs(20);
        while mgr.lock_stats().waiting != 1 {
            assert!(Instant::now() < end, "{:?}", mgr.lock_stats());
            tokio::task::yield_now().await;
        }
        let finish = "kw_chg t kw_set n == 1 kw_when id == 1; kw_commit;";
        if stream_commit {
            let mut chunks = a
                .execute_stream(ExecuteRequest {
                    session_id: sa.clone(),
                    text: finish.into(),
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner();
            while let Some(chunk) = chunks.message().await.unwrap() {
                assert_eq!(chunk.error, "");
            }
        } else {
            ok(&mut a, &sa, finish).await;
        }
        let got = waiter.await.unwrap();
        assert_eq!(got.code, ErrorCode::Ok as i32, "{}", got.error);
    }
}
