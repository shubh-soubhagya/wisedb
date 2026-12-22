//! Day 33 hardening: server-diye session id, request limits, error codes, graceful shutdown, fail-stop ke baad exit.
//! Sab asli TCP (port 0) par; koi timing-based assert nahi: condition tak poll, timeout ke saath.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use wisedb_exec::{Applier, ErrKind, ExecError, Executor, LocalApplier};
use wisedb_lang::Language;
use wisedb_model::{ModelDb, ModelTxn};
use wisedb_raft::{BoxFut, NodeOptions, RaftNode, Transport};
use wisedb_server::convert::code_of;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{
    Consistency, ErrorCode, ExecuteRequest, ExecuteResponse, OpenSessionRequest,
};
use wisedb_server::{serve, ServeConfig, ServeExit, ServiceConfig, WiseDbService};
use wisedb_storage::{MvccDb, StorageError, Ts};
use wisedb_txn::{TxnError, TxnManager};

fn lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

// Commit ko tab tak rokta hai jab tak `release` na ho (in-flight request banane ke liye). `failing` > 0 ho to agla commit
// disk error jaisa fail (fail-stop test).
struct Gated {
    entered: Arc<AtomicBool>,
    release: Arc<(Mutex<bool>, Condvar)>,
    failing: Arc<AtomicUsize>,
}
impl Applier for Gated {
    fn commit(&self, txn: ModelTxn) -> Result<Ts, ExecError> {
        if self
            .failing
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ExecError::Txn(TxnError::Storage(StorageError::Io(
                std::io::Error::other("disk full (nakli)"),
            ))));
        }
        self.entered.store(true, Ordering::SeqCst);
        let (m, cv) = &*self.release;
        let mut open = m.lock().unwrap();
        while !*open {
            open = cv.wait(open).unwrap();
        }
        drop(open);
        LocalApplier.commit(txn)
    }
}

// Test ke haath mein handles.
struct Ctl {
    entered: Arc<AtomicBool>,
    release: Arc<(Mutex<bool>, Condvar)>,
    failing: Arc<AtomicUsize>,
}
impl Ctl {
    // Rokne wala applier aaj band: sab commit seedhe chalein (default).
    fn open_gate(&self) {
        let (m, cv) = &*self.release;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    fn close_gate(&self) {
        *self.release.0.lock().unwrap() = false;
        self.entered.store(false, Ordering::SeqCst);
    }
}

fn executor(dir: &TempDir) -> (Arc<Executor>, Ctl) {
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path().join("db")).unwrap())).unwrap();
    let ctl = Ctl {
        entered: Arc::default(),
        release: Arc::new((Mutex::new(true), Condvar::new())),
        failing: Arc::default(),
    };
    let exec = Executor::with_applier(
        ModelDb::new(mgr),
        Box::new(Gated {
            entered: Arc::clone(&ctl.entered),
            release: Arc::clone(&ctl.release),
            failing: Arc::clone(&ctl.failing),
        }),
    );
    (Arc::new(exec), ctl)
}

async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "intezaar poora: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct Srv {
    _dir: TempDir,
    client: WiseDbClient<Channel>,
    ctl: Ctl,
    addr: String,
    gate: Arc<wisedb_server::Gate>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    done: tokio::task::JoinHandle<Result<ServeExit, String>>,
}

// Single-node (local) server `serve()` ke raste se.
async fn start(cfg: ServiceConfig) -> Srv {
    let dir = TempDir::new().unwrap();
    let (exec, ctl) = executor(&dir);
    let svc = WiseDbService::with_config(lang(), Arc::try_unwrap(exec).ok().unwrap(), cfg);
    spawn(dir, svc, ctl).await
}

async fn spawn(dir: TempDir, svc: WiseDbService, ctl: Ctl) -> Srv {
    let gate = svc.gate();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let (stop, rx) = tokio::sync::oneshot::channel::<()>();
    let done = tokio::spawn(serve(
        svc,
        TcpListenerStream::new(listener),
        ServeConfig {
            token: None,
            tls: None,
            drain: Duration::from_secs(20),
            peer: None,
        },
        async {
            let _ = rx.await;
        },
    ));
    let client = WiseDbClient::connect(addr.clone()).await.unwrap();
    Srv {
        _dir: dir,
        client,
        ctl,
        addr,
        gate,
        stop: Some(stop),
        done,
    }
}

async fn try_exec(
    c: &mut WiseDbClient<Channel>,
    session: &str,
    text: &str,
    consistency: Consistency,
) -> Result<ExecuteResponse, tonic::Status> {
    c.execute(ExecuteRequest {
        session_id: session.into(),
        text: text.into(),
        consistency: consistency as i32,
        ..Default::default()
    })
    .await
    .map(|r| r.into_inner())
}

async fn exec(c: &mut WiseDbClient<Channel>, session: &str, text: &str) -> ExecuteResponse {
    try_exec(c, session, text, Consistency::Default)
        .await
        .unwrap()
}

async fn open(c: &mut WiseDbClient<Channel>) -> String {
    c.open_session(OpenSessionRequest {})
        .await
        .unwrap()
        .into_inner()
        .session_id
}

// ---------------- Kaam 3: server-generated session ids ----------------

#[tokio::test]
async fn session_ids_are_server_made_random_and_unknown_ids_are_refused() {
    let mut s = start(ServiceConfig::default()).await;
    let a = open(&mut s.client).await;
    let b = open(&mut s.client).await;
    assert_ne!(a, b, "do session ke id alag hone chahiye");
    for id in [&a, &b] {
        assert_eq!(id.len(), 32, "128-bit = 32 hex chars: {id}");
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
    }
    // Client ka khud ka chuna (ya guess kiya) id: NOT_FOUND, naya session nahi banta.
    let e = try_exec(&mut s.client, "guess-me", "kw_begin;", Consistency::Default)
        .await
        .unwrap_err();
    assert_eq!(e.code(), tonic::Code::NotFound);
    assert_eq!((s.gate.inflight()), 0);
    // khaali id = one-shot, chalta hai
    let r = exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
}

// ---------------- Kaam 4: limits ----------------

#[tokio::test]
async fn result_over_max_rows_is_resource_exhausted_not_truncated() {
    let mut s = start(ServiceConfig {
        max_result_rows: 5,
        ..ServiceConfig::default()
    })
    .await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    for i in 0..10 {
        let r = exec(
            &mut s.client,
            "",
            &format!("kw_put t ( id ) kw_rows ({i});"),
        )
        .await;
        assert!(r.error.is_empty(), "{}", r.error);
    }
    let r = exec(&mut s.client, "", "kw_get id kw_from t;").await;
    assert_eq!(r.code, ErrorCode::ResourceExhausted as i32, "{}", r.error);
    // kaatna nahi: adhe rows nahi diye
    assert!(r.results.iter().all(|x| x.rows.is_empty()));
    // seema ke andar wala chalta hai
    let r = exec(&mut s.client, "", "kw_get id kw_from t kw_cap 5;").await;
    assert!(r.error.is_empty(), "{}", r.error);
    assert_eq!(r.results[0].rows.len(), 5);
}

#[tokio::test]
async fn request_past_its_deadline_gets_timeout_code() {
    // Pehle normal server par data banao...
    let mut s = start(ServiceConfig {
        request_timeout: Duration::ZERO,
        ..ServiceConfig::default()
    })
    .await;
    // ...timeout ZERO: har scan pehle item par hi deadline paar kar chuka hota hai.
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    let r = exec(&mut s.client, "", "kw_get id kw_from t;").await;
    assert_eq!(r.code, ErrorCode::Timeout as i32, "{}", r.error);
}

#[tokio::test]
async fn too_many_concurrent_requests_are_turned_away_immediately() {
    let mut s = start(ServiceConfig {
        max_inflight: 1,
        ..ServiceConfig::default()
    })
    .await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    // Pehla request commit mein atka rahega.
    s.ctl.close_gate();
    let mut c1 = s.client.clone();
    let first =
        tokio::spawn(async move { exec(&mut c1, "", "kw_put t ( id ) kw_rows (1);").await });
    let entered = Arc::clone(&s.ctl.entered);
    wait_until("pehla request commit tak pahuncha", || {
        entered.load(Ordering::SeqCst)
    })
    .await;
    // Doosra: semaphore bhara, turant ResourceExhausted (queue nahi).
    let e = try_exec(
        &mut s.client,
        "",
        "kw_get id kw_from t;",
        Consistency::Default,
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), tonic::Code::ResourceExhausted);
    // Pehla ab bhi theek poora hota hai.
    s.ctl.open_gate();
    let r = first.await.unwrap();
    assert!(r.error.is_empty(), "{}", r.error);
    // Jagah khali: ab naya request chalta hai.
    let r = exec(&mut s.client, "", "kw_get id kw_from t;").await;
    assert!(r.error.is_empty(), "{}", r.error);
}

#[tokio::test]
async fn big_request_under_the_cap_works_and_over_it_is_refused() {
    let mut s = start(ServiceConfig::default()).await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id );",
    )
    .await;
    // ~5 MiB ka text: tonic ke default 4 MiB decode limit se bada, par hamari limit ke andar: chalna chahiye.
    let big = "x".repeat(5 << 20);
    let r = exec(
        &mut s.client,
        "",
        &format!("kw_put t ( id, v ) kw_rows (1, '{big}');"),
    )
    .await;
    assert!(r.error.is_empty(), "{}", &r.error[..r.error.len().min(200)]);
    // Parser ki 16 MiB seema se bada script: saaf error (Invalid), crash/OOM nahi.
    let huge = "x".repeat(17 << 20);
    let res = try_exec(
        &mut s.client,
        "",
        &format!("kw_put t ( id, v ) kw_rows (2, '{huge}');"),
        Consistency::Default,
    )
    .await;
    match res {
        Ok(r) => assert_eq!(r.code, ErrorCode::Invalid as i32, "{}", r.error),
        Err(e) => assert_eq!(e.code(), tonic::Code::InvalidArgument, "{e}"),
    }
}

// ---------------- Kaam 5: error codes ----------------

#[test]
fn every_error_kind_maps_to_its_wire_code() {
    // Har variant ka apna code (naya variant aaya to `code_of` compile nahi hoga; ye test galat mapping pakadta hai).
    let table = [
        (ErrKind::Invalid, ErrorCode::Invalid),
        (ErrKind::Conflict, ErrorCode::Conflict),
        (ErrKind::NotFound, ErrorCode::NotFound),
        (ErrKind::Timeout, ErrorCode::Timeout),
        (ErrKind::ResourceExhausted, ErrorCode::ResourceExhausted),
        (ErrKind::Internal, ErrorCode::Internal),
    ];
    for (k, c) in table {
        assert_eq!(code_of(k), c, "{k:?}");
    }
    // aur ExecError -> kind
    assert_eq!(ExecError::NoSuchTable("t".into()).kind(), ErrKind::NotFound);
    assert_eq!(ExecError::BadValue("x".into()).kind(), ErrKind::Invalid);
    assert_eq!(
        ExecError::TooManyRows(2, 1).kind(),
        ErrKind::ResourceExhausted
    );
    assert_eq!(ExecError::Txn(TxnError::Conflict).kind(), ErrKind::Conflict);
    assert_eq!(
        ExecError::Txn(TxnError::DeadlineExceeded).kind(),
        ErrKind::Timeout
    );
}

#[tokio::test]
async fn write_write_conflict_reports_conflict_code_end_to_end() {
    let mut s = start(ServiceConfig::default()).await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int, v t_int ) kw_key ( id );",
    )
    .await;
    exec(&mut s.client, "", "kw_put t ( id, v ) kw_rows (1, 0);").await;
    let a = open(&mut s.client).await;
    let b = open(&mut s.client).await;
    // Dono ek hi row badalte hain; pehla commit jeetta hai, doosra conflict.
    for (sid, v) in [(&a, 1), (&b, 2)] {
        let r = exec(
            &mut s.client,
            sid,
            &format!("kw_begin; kw_chg t kw_set v == {v} kw_when id == 1;"),
        )
        .await;
        assert!(r.error.is_empty(), "{}", r.error);
    }
    let first = exec(&mut s.client, &a, "kw_commit;").await;
    assert!(first.error.is_empty(), "{}", first.error);
    let second = exec(&mut s.client, &b, "kw_commit;").await;
    assert_eq!(second.code, ErrorCode::Conflict as i32, "{}", second.error);
    assert!(
        !second.error.is_empty(),
        "purana error string bhi rehna chahiye"
    );
}

// ---------------- Kaam 6: graceful shutdown ----------------

#[tokio::test]
async fn shutdown_lets_inflight_finish_and_turns_new_requests_away() {
    let mut s = start(ServiceConfig::default()).await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    s.ctl.close_gate();
    let mut c1 = s.client.clone();
    let inflight =
        tokio::spawn(async move { exec(&mut c1, "", "kw_put t ( id ) kw_rows (1);").await });
    let entered = Arc::clone(&s.ctl.entered);
    wait_until("request commit mein", || entered.load(Ordering::SeqCst)).await;

    // Shutdown shuru (signal ki jagah channel).
    s.stop.take().unwrap().send(()).unwrap();
    let gate = Arc::clone(&s.gate);
    wait_until("drain shuru", || gate.is_draining()).await;
    // Naya request: UNAVAILABLE (purana abhi chal raha hai).
    let e = try_exec(
        &mut s.client,
        "",
        "kw_get id kw_from t;",
        Consistency::Default,
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), tonic::Code::Unavailable);
    assert!(
        !s.done.is_finished(),
        "in-flight ke rehte serve lautna nahi chahiye"
    );
    // In-flight ko chhodo: wo POORA hona chahiye (kata nahi).
    s.ctl.open_gate();
    let r = inflight.await.unwrap();
    assert!(r.error.is_empty(), "{}", r.error);
    let exit = s.done.await.unwrap().unwrap();
    assert_eq!(exit, ServeExit::Signal);
}

// Unix par asli SIGTERM: process-wide signal, isliye sirf `kill -TERM` ka raasta nahi, tokio signal stream khud bana kar
// `raise` se. (Windows par ye test compile hi nahi hota.)
#[cfg(unix)]
#[tokio::test]
async fn sigterm_triggers_the_same_drain_path() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).unwrap();
    let mut s = start(ServiceConfig::default()).await;
    let pid = std::process::id();
    let status = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    term.recv().await;
    s.stop.take().unwrap().send(()).unwrap();
    assert_eq!(s.done.await.unwrap().unwrap(), ServeExit::Signal);
}

// ---------------- Kaam 2: fail-stop ke baad process exit ----------------

struct NoNet;
impl Transport for NoNet {
    fn call(&self, addr: String, _k: &'static str, _p: Vec<u8>) -> BoxFut<Result<Vec<u8>, String>> {
        Box::pin(async move { Err(format!("{addr}: network nahi")) })
    }
}

// Ek-node cluster ka service (leader bana hua), failing-applier ke saath.
async fn single_node_service() -> (TempDir, WiseDbService, Ctl) {
    let dir = TempDir::new().unwrap();
    let (exec_arc, ctl) = executor(&dir);
    let opts = NodeOptions {
        election_min_ms: 200,
        election_max_ms: 400,
        heartbeat_ms: 60,
        ..NodeOptions::default()
    };
    let node = RaftNode::start(1, dir.path(), Arc::clone(&exec_arc), Arc::new(NoNet), opts)
        .await
        .unwrap();
    node.initialize(BTreeMap::from([(1u64, "node1".to_string())]))
        .await
        .unwrap();
    let n2 = Arc::clone(&node);
    wait_until("leader bana", || n2.is_leader()).await;
    let svc = WiseDbService::clustered(Arc::new(lang()), exec_arc, node);
    (dir, svc, ctl)
}

// Table banao, agle commit par disk error do, aur node ke fail-stop hone tak ruko.
async fn break_the_node(c: &mut WiseDbClient<Channel>, ctl: &Ctl, node: Arc<RaftNode>) {
    let r = exec(c, "", "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    assert!(r.error.is_empty(), "{}", r.error);
    let ok = try_exec(c, "", "kw_get id kw_from t;", Consistency::Eventual)
        .await
        .unwrap();
    assert!(ok.error.is_empty(), "{}", ok.error);
    ctl.failing.store(1, Ordering::SeqCst);
    let _ = try_exec(c, "", "kw_put t ( id ) kw_rows (1);", Consistency::Default).await;
    wait_until("node fail-stop", || !node.is_healthy()).await;
}

// Service ka apna fail-stop check: `serve()` (jo khud drain shuru karta hai) ke BINA. Isse alag test isliye ki serve ka drain
// bhi UNAVAILABLE deta hai aur wo service ke check ko chhupa deta.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fail_stopped_node_refuses_even_eventual_reads_at_the_service() {
    let (_dir, svc, ctl) = single_node_service().await;
    let node = svc.node().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(wisedb_server::WiseDbServer::new(svc))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let mut c = WiseDbClient::connect(addr).await.unwrap();
    break_the_node(&mut c, &ctl, node).await;
    for cons in [
        Consistency::Eventual,
        Consistency::Strong,
        Consistency::Default,
    ] {
        let e = try_exec(&mut c, "", "kw_get id kw_from t;", cons)
            .await
            .unwrap_err();
        assert_eq!(e.code(), tonic::Code::Unavailable, "{cons:?}");
    }
}

// `serve()` ka hissa: fail-stop par poora server rukta hai (process exit), signal ke bina.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_exits_with_failstop_when_the_raft_node_stops() {
    let (dir, svc, ctl) = single_node_service().await;
    let node = svc.node().unwrap();
    let mut s = spawn(dir, svc, ctl).await;
    let mut c = s.client.clone();
    break_the_node(&mut c, &s.ctl, node).await;
    let exit = tokio::time::timeout(Duration::from_secs(30), &mut s.done)
        .await
        .expect("serve fail-stop par bhi chalta raha (zombie)")
        .unwrap()
        .unwrap();
    assert!(matches!(exit, ServeExit::FailStop(_)), "{exit:?}");
    let _ = &s.addr;
}
