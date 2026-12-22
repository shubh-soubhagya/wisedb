//! Day 44: memory budget par load shedding, work_mem aur max txn size, asli gRPC (port 0) par.

use std::sync::Arc;

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use tonic::{Code, Status};
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{
    ErrorCode, ExecuteRequest, ExecuteResponse, OpenCursorRequest, OpenSessionRequest,
};
use wisedb_server::{serve, Gate, ServeConfig, ServiceConfig, WiseDbService};
use wisedb_storage::{Component, MemoryAccountant, MvccDb};
use wisedb_txn::TxnManager;

struct Srv {
    _dir: TempDir,
    client: WiseDbClient<Channel>,
    gate: Arc<Gate>,
    acc: Arc<MemoryAccountant>,
    stop: tokio::sync::oneshot::Sender<()>,
}

// `budget` (0 = nahi) aur `cfg` ke saath single-node server.
async fn start(budget: usize, cfg: ServiceConfig) -> Srv {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let acc = Arc::new(MemoryAccountant::new(budget));
    let exec = Executor::new(ModelDb::new(mgr)).with_memory(Arc::clone(&acc));
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::with_config(lang, exec, cfg);
    let gate = svc.gate();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let (stop, rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(serve(
        svc,
        TcpListenerStream::new(listener),
        ServeConfig {
            token: None,
            tls: None,
            drain: std::time::Duration::from_secs(5),
            peer: None,
        },
        async {
            let _ = rx.await;
        },
    ));
    Srv {
        _dir: dir,
        client: WiseDbClient::connect(addr).await.unwrap(),
        gate,
        acc,
        stop,
    }
}

impl Srv {
    async fn try_exec(&mut self, session: &str, text: &str) -> Result<ExecuteResponse, Status> {
        self.client
            .execute(ExecuteRequest {
                session_id: session.into(),
                text: text.into(),
                ..Default::default()
            })
            .await
            .map(|r| r.into_inner())
    }
    async fn ok(&mut self, session: &str, text: &str) -> ExecuteResponse {
        let r = self.try_exec(session, text).await.unwrap();
        assert!(r.error.is_empty(), "{text}: {}", r.error);
        r
    }
    async fn open(&mut self) -> String {
        self.client
            .open_session(OpenSessionRequest {})
            .await
            .unwrap()
            .into_inner()
            .session_id
    }
}

fn put(ids: std::ops::Range<usize>) -> String {
    let pad = "x".repeat(200);
    let rows: Vec<String> = ids.map(|i| format!("({i},'{pad}')")).collect();
    format!("kw_put t ( id, pad ) kw_rows {};", rows.join(","))
}

const MAKE: &str = "kw_make kw_tbl t ( id t_int, pad t_text ) kw_key ( id );";

#[tokio::test]
async fn txn_and_work_mem_limits_report_resource_exhausted() {
    let mut s = start(
        0,
        ServiceConfig {
            work_mem: 20_000,
            max_txn_bytes: 50_000,
            ..ServiceConfig::default()
        },
    )
    .await;
    s.ok("", MAKE).await;
    let sid = s.open().await;
    s.ok(&sid, "kw_begin;").await;
    s.ok(&sid, &put(0..100)).await;
    let r = s.try_exec(&sid, &put(100..400)).await.unwrap();
    assert_eq!(r.code, ErrorCode::ResourceExhausted as i32, "{r:?}");
    assert!(r.error.contains("transaction bahut badi"), "{}", r.error);
    // Rollback ho chuki: commit ke liye kuch nahi.
    let r = s.try_exec(&sid, "kw_commit;").await.unwrap();
    assert!(!r.error.is_empty());
    let r = s.ok("", "kw_get id kw_from t;").await;
    assert_eq!(r.results[0].rows.len(), 0);

    // work_mem: 200 rows insert (txn seema ke andar), poora padhna seema paar.
    s.ok("", &put(0..100)).await;
    s.ok("", &put(100..200)).await;
    let r = s.try_exec("", "kw_get kw_all kw_from t;").await.unwrap();
    assert_eq!(r.code, ErrorCode::ResourceExhausted as i32, "{r:?}");
    assert!(r.error.contains("work_mem"), "{}", r.error);
    s.ok("", "kw_get kw_all kw_from t kw_cap 10;").await;
    // Cursor page par bhi wahi seema.
    let c = s
        .client
        .open_cursor(OpenCursorRequest {
            session_id: sid.clone(),
            text: "kw_get kw_all kw_from t;".into(),
            first_rows: 200,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(c.code, ErrorCode::ResourceExhausted as i32, "{c:?}");
    assert!(c.error.contains("work_mem"), "{}", c.error);
    // Stats statement wire par.
    let r = s.ok("", "kw_memstats;").await;
    assert_eq!(r.results[0].rows.len(), 8);
    let _ = s.stop.send(());
}

// Budget ke paas: naye requests `resource_exhausted`; khuli txn wali session Rollback kar sakti hai, phir sab chalta hai.
#[tokio::test]
async fn near_the_budget_new_requests_are_shed_but_open_transactions_can_finish() {
    let mut s = start(200_000, ServiceConfig::default()).await;
    s.ok("", MAKE).await;
    let holder = s.open().await;
    let other = s.open().await;
    s.ok(&holder, "kw_begin;").await;
    // Write set budget ke 90% ke upar.
    s.ok(&holder, &put(0..700)).await;
    assert!(s.acc.usage().get(Component::TxnBuffers) > 180_000);
    for session in ["", other.as_str()] {
        let err = s
            .try_exec(session, "kw_get id kw_from t;")
            .await
            .unwrap_err();
        assert_eq!(err.code(), Code::ResourceExhausted, "{err:?}");
        assert_eq!(
            err.metadata().get("wisedb-code").unwrap().to_str().unwrap(),
            (ErrorCode::ResourceExhausted as i32).to_string()
        );
        assert!(err.metadata().get("retry-after-ms").is_some());
    }
    assert_eq!(s.gate.stats().rejected_memory, 2);
    // Khuli txn wala andar aa sakta hai aur memory chhod sakta hai.
    s.ok(&holder, "kw_rollback;").await;
    assert_eq!(s.acc.usage().get(Component::TxnBuffers), 0);
    s.ok(&other, "kw_get id kw_from t;").await;
    let _ = s.stop.send(());
}
