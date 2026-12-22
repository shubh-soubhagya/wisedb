//! Day 38: bounded queue, BUSY, read/write lanes. Poll with timeout; "itni der so jao" wala koi assert nahi.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Code, Status};
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{Consistency, ErrorCode, ExecuteRequest};
use wisedb_server::{serve, Class, Gate, ServeConfig, ServiceConfig, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn cfg(inflight: usize, queued: usize, timeout: Duration) -> ServiceConfig {
    ServiceConfig {
        max_inflight: inflight,
        max_queued: Some(queued),
        queue_timeout: timeout,
        ..ServiceConfig::default()
    }
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "{what}");
        tokio::task::yield_now().await;
    }
}

fn assert_busy(st: &Status) {
    assert_eq!(st.code(), Code::ResourceExhausted, "{st:?}");
    let meta = |k: &str| st.metadata().get(k).unwrap().to_str().unwrap().to_string();
    assert_eq!(meta("wisedb-code"), (ErrorCode::Busy as i32).to_string());
    assert!(meta("retry-after-ms").parse::<u64>().unwrap() >= 10);
}

// inflight 1 + queue 1: doosri rukti hai, teesri turant BUSY; permit chhootte hi doosri chalti hai.
#[tokio::test]
async fn a_full_queue_is_busy_and_a_queued_request_runs_when_a_permit_frees() {
    let gate = Gate::new(&cfg(1, 1, Duration::from_secs(30)));
    let first = gate.admit(Class::Write).await.unwrap();
    let waiting = tokio::spawn({
        let gate = Arc::clone(&gate);
        async move { gate.admit(Class::Write).await }
    });
    until("doosri queue mein", || gate.stats().queued == 1).await;
    let started = Instant::now();
    assert_busy(&gate.admit(Class::Write).await.unwrap_err());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "turant, bina wait"
    );
    assert_eq!(gate.stats().rejected_busy, 1);
    drop(first);
    let second = waiting.await.unwrap().unwrap();
    assert_eq!((gate.stats().queued, gate.stats().running), (0, 1));
    drop(second);
    assert_eq!(gate.inflight(), 0);
}

// Queue timeout: ruk kar BUSY, aur queue ki jagah wapas.
#[tokio::test]
async fn a_queued_request_times_out_with_busy() {
    let gate = Gate::new(&cfg(1, 4, Duration::from_millis(40)));
    let _held = gate.admit(Class::Write).await.unwrap();
    let started = Instant::now();
    assert_busy(&gate.admit(Class::Write).await.unwrap_err());
    assert!(started.elapsed() >= Duration::from_millis(40));
    let st = gate.stats();
    assert_eq!((st.queued, st.rejected_busy, gate.inflight()), (0, 1, 1));
}

// Client queue mein chhod de (future drop) to jagah aur ginti dono wapas.
#[tokio::test]
async fn a_cancelled_waiter_gives_its_place_back() {
    let gate = Gate::new(&cfg(1, 1, Duration::from_secs(30)));
    let _held = gate.admit(Class::Write).await.unwrap();
    let waiting = tokio::spawn({
        let gate = Arc::clone(&gate);
        async move { gate.admit(Class::Write).await }
    });
    until("queue mein", || gate.stats().queued == 1).await;
    waiting.abort();
    until("jagah wapas", || {
        gate.stats().queued == 0 && gate.inflight() == 1
    })
    .await;
}

// Writes ka lane poora bhara ho tab bhi read chalta hai (aur ulta bhi), aur apni seema alag.
#[tokio::test]
async fn reads_and_writes_have_separate_lanes() {
    let gate = Gate::new(&ServiceConfig {
        max_inflight_reads: Some(2),
        ..cfg(1, 0, Duration::from_millis(10))
    });
    let _w = gate.admit(Class::Write).await.unwrap();
    assert_busy(&gate.admit(Class::Write).await.unwrap_err());
    let _r1 = gate.admit(Class::Read).await.unwrap();
    let _r2 = gate.admit(Class::Read).await.unwrap();
    assert_busy(&gate.admit(Class::Read).await.unwrap_err());
    assert_eq!(gate.stats().running, 3);
}

// Drain: queue wali request bhi "andar" ginti hai (drain uska intezaar karta hai); naye UNAVAILABLE.
#[tokio::test]
async fn drain_waits_for_queued_requests_and_refuses_new_ones() {
    let gate = Gate::new(&cfg(1, 1, Duration::from_secs(30)));
    let held = gate.admit(Class::Write).await.unwrap();
    let waiting = tokio::spawn({
        let gate = Arc::clone(&gate);
        async move { gate.admit(Class::Write).await.map(drop) }
    });
    until("queue mein", || gate.stats().queued == 1).await;
    gate.start_drain();
    assert_eq!(
        gate.admit(Class::Read).await.unwrap_err().code(),
        Code::Unavailable
    );
    assert_eq!(gate.inflight(), 2);
    drop(held);
    waiting.await.unwrap().unwrap();
    gate.wait_idle().await;
}

// Asli server par: write lane bhara ho to EVENTUAL request chalti hai, STRONG/default ko BUSY.
#[tokio::test]
async fn the_server_picks_the_lane_from_the_request_consistency() {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::with_config(
        lang,
        Executor::new(ModelDb::new(mgr)),
        cfg(1, 0, Duration::from_millis(10)),
    );
    let gate = svc.gate();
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
    let mut c = WiseDbClient::connect(addr).await.unwrap();
    let req = |consistency: Consistency| ExecuteRequest {
        text: "kw_kvget 'k'".into(),
        consistency: consistency as i32,
        ..Default::default()
    };
    let _held = gate.admit(Class::Write).await.unwrap();
    assert_busy(&c.execute(req(Consistency::Default)).await.unwrap_err());
    assert_busy(
        &c.execute_stream(req(Consistency::Strong))
            .await
            .unwrap_err(),
    );
    let ok = c.execute(req(Consistency::Eventual)).await.unwrap();
    assert_eq!(ok.into_inner().error, "");
}
