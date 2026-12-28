//! Cluster mode gRPC par: 3 servers (asli sockets), writes Raft se (alag peer port par), redirect, atomic transaction,
//! EVENTUAL reads, node join/remove (membership), mTLS peer port.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openraft::async_runtime::watch::WatchReceiver;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_raft::addr::join_addr;
use wisedb_raft::{NodeOptions, RaftNode, Transport};
use wisedb_server::auth::{attach, attach_admin};
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{
    Consistency, ErrorCode, ExecuteRequest, ExecuteResponse, FetchMoreRequest, OpenCursorRequest,
    OpenSessionRequest, ResultChunk,
};
use wisedb_server::{
    serve, GrpcTransport, PeerListener, ServeConfig, ServeExit, ServiceConfig, WiseDbService,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

// Ek chalta node: do addresses, uska Raft handle, aur band karne ka raasta.
struct Node {
    client: String,
    peer: String,
    raft: Arc<RaftNode>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    done: Option<tokio::task::JoinHandle<Result<ServeExit, String>>>,
}

// Cluster ke sab nodes ke liye saanjhi suraksha settings.
#[derive(Clone, Default)]
struct Opts {
    // Shared token (client port par; peer port par sirf jab peer mTLS na ho).
    token: Option<Arc<str>>,
    // Client port ka TLS (clients `https://` se jaate hain).
    client_tls: Option<common::Certs>,
    // Peer port ka mTLS (cert + key + CA): server client-cert maangta hai, peers apna cert dikhate hain.
    peer_mtls: Option<common::Certs>,
    // Client port par admin commands ka token.
    admin_token: Option<Arc<str>>,
    // Service ki seemayein (default = `ServiceConfig::default()`).
    service: ServiceConfig,
    // Jaldi snapshot + log purge aur chhote tukde: naya node sirf snapshot se hi barabari kar sake.
    small_snapshots: bool,
}

struct Cluster {
    _root: TempDir,
    opts: Opts,
    // Har node ka client address (`http(s)://...`).
    addrs: Vec<String>,
    nodes: Vec<Node>,
    // Client TLS ho to clients ke liye CA.
    ca_pem: Option<String>,
    // Cluster ka shared token (None = auth band).
    token: Option<Arc<str>>,
}

fn scheme(tls: bool) -> &'static str {
    if tls {
        "https"
    } else {
        "http"
    }
}

fn peer_server_tls(c: &common::Certs) -> tonic::transport::ServerTlsConfig {
    wisedb_server::tls::mtls_server_from_pem(
        c.cert_pem.as_bytes(),
        c.key_pem.as_bytes(),
        c.ca_pem.as_bytes(),
    )
}

fn peer_client_tls(c: &common::Certs) -> tonic::transport::ClientTlsConfig {
    wisedb_server::tls::mtls_client_from_pem(
        c.cert_pem.as_bytes(),
        c.key_pem.as_bytes(),
        c.ca_pem.as_bytes(),
    )
}

// Ek node banao aur `serve()` se chalao. `init = Some(members)` to (pehli baar) cluster initialize bhi karta hai; `None` =
// naya node jo `join` se aayega (khaali, kisi cluster ka hissa nahi).
async fn spawn_node(
    root: &Path,
    id: u64,
    opts: &Opts,
    init: Option<BTreeMap<u64, String>>,
    client_l: TcpListener,
    peer_l: TcpListener,
) -> Node {
    let lang = Arc::new(Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap());
    let dir = root.join(format!("n{id}"));
    std::fs::create_dir_all(dir.join("db")).unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.join("db")).unwrap())).unwrap();
    let exec = Arc::new(Executor::new(ModelDb::new(mgr)));
    let peer_tok = if opts.peer_mtls.is_some() {
        None
    } else {
        opts.token.clone()
    };
    let transport: Arc<dyn Transport> = Arc::new(GrpcTransport::with_security(
        peer_tok.clone(),
        opts.peer_mtls.as_ref().map(peer_client_tls),
    ));
    let mut node_opts = NodeOptions {
        election_min_ms: 300,
        election_max_ms: 600,
        heartbeat_ms: 80,
        ..NodeOptions::default()
    };
    if opts.small_snapshots {
        node_opts.snapshot_every = 10;
        node_opts.keep_after_snapshot = 2;
        node_opts.snapshot_chunk = 256;
    }
    let raft = RaftNode::start(id, &dir, Arc::clone(&exec), transport, node_opts)
        .await
        .unwrap();
    if let Some(members) = init {
        raft.initialize(members).await.unwrap();
    }
    let client = format!(
        "{}://{}",
        scheme(opts.client_tls.is_some()),
        client_l.local_addr().unwrap()
    );
    let peer = format!(
        "{}://{}",
        scheme(opts.peer_mtls.is_some()),
        peer_l.local_addr().unwrap()
    );
    let svc = WiseDbService::clustered_with_config(lang, exec, Arc::clone(&raft), opts.service)
        .with_admin_token(opts.admin_token.clone());
    let (stop, rx) = tokio::sync::oneshot::channel::<()>();
    let cfg = ServeConfig {
        token: opts.token.clone(),
        tls: opts.client_tls.as_ref().map(|c| {
            tonic::transport::ServerTlsConfig::new().identity(tonic::transport::Identity::from_pem(
                &c.cert_pem,
                &c.key_pem,
            ))
        }),
        drain: Duration::from_secs(5),
        peer: Some(PeerListener {
            incoming: TcpListenerStream::new(peer_l),
            tls: opts.peer_mtls.as_ref().map(peer_server_tls),
            token: peer_tok,
        }),
    };
    let done = tokio::spawn(serve(svc, TcpListenerStream::new(client_l), cfg, async {
        let _ = rx.await;
    }));
    Node {
        client,
        peer,
        raft,
        stop: Some(stop),
        done: Some(done),
    }
}

async fn two_listeners() -> (TcpListener, TcpListener) {
    (
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
    )
}

async fn start(n: u64) -> Cluster {
    start_full(n, Opts::default()).await
}

async fn start_with(n: u64, token: Option<&str>) -> Cluster {
    start_full(
        n,
        Opts {
            token: token.map(Into::into),
            ..Opts::default()
        },
    )
    .await
}

async fn start_full(n: u64, opts: Opts) -> Cluster {
    let root = TempDir::new().unwrap();
    // Pehle saare ports le lo (members map ke liye), phir nodes banao.
    let mut ls = Vec::new();
    for _ in 0..n {
        ls.push(two_listeners().await);
    }
    let members: BTreeMap<u64, String> = ls
        .iter()
        .enumerate()
        .map(|(i, (c, p))| {
            (
                i as u64 + 1,
                join_addr(
                    &format!(
                        "{}://{}",
                        scheme(opts.peer_mtls.is_some()),
                        p.local_addr().unwrap()
                    ),
                    &format!(
                        "{}://{}",
                        scheme(opts.client_tls.is_some()),
                        c.local_addr().unwrap()
                    ),
                ),
            )
        })
        .collect();
    let mut nodes = Vec::new();
    for (i, (c, p)) in ls.into_iter().enumerate() {
        let id = i as u64 + 1;
        let init = (id == 1).then(|| members.clone());
        nodes.push(spawn_node(root.path(), id, &opts, init, c, p).await);
    }
    Cluster {
        _root: root,
        addrs: nodes.iter().map(|n| n.client.clone()).collect(),
        ca_pem: opts.client_tls.as_ref().map(|c| c.ca_pem.clone()),
        token: opts.token.clone(),
        opts,
        nodes,
    }
}

async fn connect(addr: &str, ca_pem: Option<&str>) -> WiseDbClient<Channel> {
    let mut ep = tonic::transport::Endpoint::from_shared(addr.to_string()).unwrap();
    if let Some(ca) = ca_pem {
        ep = ep
            .tls_config(
                tonic::transport::ClientTlsConfig::new()
                    .ca_certificate(tonic::transport::Certificate::from_pem(ca)),
            )
            .unwrap();
    }
    WiseDbClient::new(ep.connect().await.unwrap())
}

// Text bhejo; `leader_addr` aaye (aur kuch chala nahi) to wahan dobara; election chal rahi ho to thoda ruk kar.
async fn exec(c: &Cluster, via: usize, session: &str, text: &str) -> ExecuteResponse {
    exec_as(c, via, session, text, None).await
}

// `exec`, par `x-admin-token` ke saath (admin commands).
async fn exec_as(
    c: &Cluster,
    via: usize,
    session: &str,
    text: &str,
    admin: Option<&str>,
) -> ExecuteResponse {
    let mut addr = c.addrs[via].clone();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let mut req = tonic::Request::new(ExecuteRequest {
            session_id: session.into(),
            text: text.into(),
            consistency: 0,
            ..Default::default()
        });
        attach(&mut req, c.token.as_deref()).unwrap();
        attach_admin(&mut req, admin).unwrap();
        let resp = connect(&addr, c.ca_pem.as_deref())
            .await
            .execute(req)
            .await
            .unwrap()
            .into_inner();
        if resp.error.is_empty() || !resp.results.is_empty() {
            return resp;
        }
        assert!(Instant::now() < end, "kabhi theek nahi hua: {}", resp.error);
        if !resp.leader_addr.is_empty() {
            addr = resp.leader_addr;
        } else if resp.error.contains("leader") || resp.error.contains("raft") {
            tokio::time::sleep(Duration::from_millis(150)).await; // abhi leader chuna ja raha hai
        } else {
            return resp;
        }
    }
}

// Request par cluster ka token lagao (auth ho to).
fn with_token(c: &Cluster, r: ExecuteRequest) -> tonic::Request<ExecuteRequest> {
    let mut req = tonic::Request::new(r);
    attach(&mut req, c.token.as_deref()).unwrap();
    req
}

// Leader ka address: jis node par STRONG read seedha chale (follower redirect/error deta hai). Election ke liye poll.
async fn find_leader(c: &Cluster) -> String {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        for a in &c.addrs {
            let r = connect(a, c.ca_pem.as_deref())
                .await
                .execute(with_token(
                    c,
                    ExecuteRequest {
                        session_id: String::new(),
                        text: "kw_get id kw_from t;".into(),
                        consistency: 0,
                        ..Default::default()
                    },
                ))
                .await;
            if let Ok(r) = r {
                if r.into_inner().error.is_empty() {
                    return a.clone();
                }
            }
        }
        assert!(Instant::now() < end, "leader nahi mila");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// Is node par naya session (server random id deta hai).
async fn open_session_on(c: &Cluster, addr: &str) -> String {
    let mut req = tonic::Request::new(OpenSessionRequest {});
    attach(&mut req, c.token.as_deref()).unwrap();
    connect(addr, c.ca_pem.as_deref())
        .await
        .open_session(req)
        .await
        .unwrap()
        .into_inner()
        .session_id
}

fn rows(r: &ExecuteResponse) -> usize {
    r.results.last().map_or(0, |x| x.rows.len())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writes_go_through_raft_and_reads_follow_the_rules() {
    let c = start(3).await;
    // koi bhi node se bhejo: follower ho to leader par redirect
    let r = exec(
        &c,
        2,
        "",
        "kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id );",
    )
    .await;
    assert_eq!(r.error, "");
    let r = exec(
        &c,
        1,
        "",
        "kw_put t ( id, v ) kw_rows (1,'a'), (2,'b'); kw_put t ( id, v ) kw_rows (3,'c');",
    )
    .await;
    assert_eq!(r.error, "");
    assert_eq!(r.results.len(), 2);
    // leader par seedha read (strong default)
    assert_eq!(rows(&exec(&c, 0, "", "kw_get id kw_from t;").await), 3);

    // Har node par EVENTUAL level se local read: dheere dheere teeno mein 3 rows.
    let end = Instant::now() + Duration::from_secs(20);
    for (i, addr) in c.addrs.iter().enumerate() {
        loop {
            let r = connect(addr, None)
                .await
                .execute(ExecuteRequest {
                    session_id: "".into(),
                    text: "kw_get id kw_from t;".into(),
                    consistency: wisedb_server::pb::Consistency::Eventual as i32,
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner();
            if rows(&r) == 3 {
                break;
            }
            assert!(
                Instant::now() < end,
                "node {i} mein data nahi aaya: {}",
                r.error
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    // Follower par default level ka read: mana, leader ka pata ke saath.
    let mut redirected = 0;
    for addr in &c.addrs {
        let r = connect(addr, None)
            .await
            .execute(ExecuteRequest {
                session_id: "".into(),
                text: "kw_get id kw_from t;".into(),
                consistency: 0,
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();
        if !r.leader_addr.is_empty() {
            redirected += 1;
            assert!(r.results.is_empty() && !r.error.is_empty());
            assert!(c.addrs.contains(&r.leader_addr));
        }
    }
    assert_eq!(redirected, 2, "do followers ko mana karna chahiye");
}

// Day 42: cluster mode mein row lock saaf mana (chupchap "ho gaya" nahi), transaction ke andar bhi.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row_locks_are_refused_in_cluster_mode() {
    let c = start(1).await;
    exec(&c, 0, "", "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    let r = exec(&c, 0, "", "kw_begin; kw_hold id kw_from t;").await;
    assert!(r.error.contains("row lock cluster mode"), "{}", r.error);
    assert_eq!(r.code, ErrorCode::Invalid as i32);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transaction_is_one_atomic_replicated_command() {
    let c = start(3).await;
    exec(&c, 0, "", "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    exec(&c, 0, "", "kw_put t ( id ) kw_rows (1);").await;
    // Session sirf usi node par rehta hai jahan bana: leader dhoondo (STRONG read wahi deta hai), wahin OpenSession.
    let leader = find_leader(&c).await;
    let tx = open_session_on(&c, &leader).await;
    let begin = connect(&leader, c.ca_pem.as_deref())
        .await
        .execute(with_token(
            &c,
            ExecuteRequest {
                session_id: tx.clone(),
                text: "kw_begin;".into(),
                consistency: 0,
                ..Default::default()
            },
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(begin.error, "");
    // duplicate pk (1 pehle se hai): Commit poora rad, (2) bhi nahi likha jaana chahiye
    let mut cl = connect(&leader, c.ca_pem.as_deref()).await;
    let send = |text: &str| {
        with_token(
            &c,
            ExecuteRequest {
                session_id: tx.clone(),
                text: text.into(),
                consistency: 0,
                ..Default::default()
            },
        )
    };
    cl.execute(send("kw_put t ( id ) kw_rows (1);"))
        .await
        .unwrap();
    let commit = cl.execute(send("kw_commit;")).await.unwrap().into_inner();
    assert!(
        !commit.error.is_empty(),
        "duplicate par commit fail hona chahiye"
    );
    let all = exec(&c, 0, "", "kw_get id kw_from t;").await;
    assert_eq!(rows(&all), 1, "adhi transaction nahi likhni chahiye");

    // theek transaction: dono rows ek saath
    cl.execute(send(
        "kw_begin; kw_put t ( id ) kw_rows (5); kw_put t ( id ) kw_rows (6);",
    ))
    .await
    .unwrap();
    let ok = cl.execute(send("kw_commit;")).await.unwrap().into_inner();
    assert_eq!(ok.error, "");
    assert_eq!(rows(&exec(&c, 0, "", "kw_get id kw_from t;").await), 3);
    // transaction ke andar read (writes se pehle) committed data dikhata hai (decision 0057)
    cl.execute(send("kw_begin;")).await.unwrap();
    let r = cl
        .execute(send("kw_get id kw_from t;"))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(rows(&r), 3, "{}", r.error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_with_auth_forms_and_serves_only_authenticated_clients() {
    // Peers ke beech Raft RPC bhi token ke saath jaate hain: warna leader hi nahi chuna jaata.
    let c = start_with(3, Some("cluster-shared-secret-123")).await;
    let r = exec(
        &c,
        1,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id ); kw_put t ( id ) kw_rows (1), (2);",
    )
    .await;
    assert_eq!(r.error, "");
    assert_eq!(rows(&exec(&c, 0, "", "kw_get id kw_from t;").await), 2);
    // bina token wala client har node par mana
    for addr in &c.addrs {
        let e = connect(addr, None)
            .await
            .execute(ExecuteRequest {
                session_id: String::new(),
                text: "kw_get id kw_from t;".into(),
                consistency: 0,
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(e.code(), tonic::Code::Unauthenticated);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_over_tls_with_token_replicates() {
    // Peers `https://` par aur CA se verify karte hain; clients bhi.
    let certs = common::gen_certs();
    let c = start_full(
        3,
        Opts {
            token: Some("cluster-shared-secret-123".into()),
            client_tls: Some(certs.clone()),
            peer_mtls: Some(certs),
            ..Opts::default()
        },
    )
    .await;
    let r = exec(
        &c,
        2,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id ); kw_put t ( id ) kw_rows (1), (2), (3);",
    )
    .await;
    assert_eq!(r.error, "");
    assert_eq!(rows(&exec(&c, 0, "", "kw_get id kw_from t;").await), 3);
}

// ---------------- Membership: node jodna / hatana, mTLS peer port ----------------

const ADMIN: &str = "admin-secret-token-12345";

fn admin_opts() -> Opts {
    Opts {
        admin_token: Some(ADMIN.into()),
        ..Opts::default()
    }
}

// Is address ke node ki LOCAL (EVENTUAL) state se `t` ke saare ids, sorted.
async fn local_ids(c: &Cluster, addr: &str) -> Vec<i64> {
    let mut req = tonic::Request::new(ExecuteRequest {
        session_id: String::new(),
        text: "kw_get id kw_from t;".into(),
        consistency: wisedb_server::pb::Consistency::Eventual as i32,
        ..Default::default()
    });
    attach(&mut req, c.token.as_deref()).unwrap();
    let r = connect(addr, c.ca_pem.as_deref())
        .await
        .execute(req)
        .await
        .unwrap()
        .into_inner();
    let mut ids: Vec<i64> = r
        .results
        .last()
        .map(|x| {
            x.rows
                .iter()
                .filter_map(
                    |row| match wisedb_server::convert::datum_from_pb(&row.values[0]) {
                        wisedb_model::Datum::Int(i) => Some(i),
                        _ => None,
                    },
                )
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

// `AdminStatus` ki rows: (id, role) sorted by id.
async fn status(c: &Cluster, via: usize) -> Vec<(i64, String)> {
    let r = exec_as(c, via, "", "kw_node_status;", Some(ADMIN)).await;
    assert!(r.error.is_empty(), "{}", r.error);
    let mut out: Vec<(i64, String)> = r.results[0]
        .rows
        .iter()
        .map(|row| {
            let id = match wisedb_server::convert::datum_from_pb(&row.values[0]) {
                wisedb_model::Datum::Int(i) => i,
                d => panic!("{d:?}"),
            };
            let role = match wisedb_server::convert::datum_from_pb(&row.values[2]) {
                wisedb_model::Datum::Text(t) => t,
                d => panic!("{d:?}"),
            };
            (id, role)
        })
        .collect();
    out.sort();
    out
}

async fn fill(c: &Cluster, from: i64, to: i64) {
    exec(c, 0, "", "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    for i in from..=to {
        let r = exec(c, 0, "", &format!("kw_put t ( id ) kw_rows ({i});")).await;
        assert!(r.error.is_empty(), "{}", r.error);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fourth_node_joins_as_learner_then_voter_and_data_is_identical() {
    let mut c = start_full(3, admin_opts()).await;
    fill(&c, 1, 20).await;
    // Naya khaali node: kisi cluster ka hissa nahi.
    let (cl, pl) = two_listeners().await;
    let new = spawn_node(c._root.path(), 4, &c.opts, None, cl, pl).await;
    let me = join_addr(&new.peer, &new.client);
    // Join ek FOLLOWER ke peer address se shuru: redirect follow hona chahiye.
    let follower = c.nodes.iter().position(|n| !n.raft.is_leader()).unwrap();
    wisedb_server::join_cluster(&GrpcTransport::new(), &c.nodes[follower].peer, 4, &me)
        .await
        .unwrap();
    c.addrs.push(new.client.clone());
    c.nodes.push(new);
    // 4 voters (1 leader + 3 voter), koi learner nahi bacha.
    let st = status(&c, 0).await;
    assert_eq!(st.len(), 4, "{st:?}");
    assert!(
        st.iter().all(|(_, r)| r == "leader" || r == "voter"),
        "{st:?}"
    );
    // Naye node par purana data (catch-up) aur naya write dono, aur teeno... chaaron nodes mein identical.
    exec(&c, 0, "", "kw_put t ( id ) kw_rows (21);").await;
    let want: Vec<i64> = (1..=21).collect();
    for (i, addr) in c.addrs.clone().iter().enumerate() {
        let mut got = Vec::new();
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            got = local_ids(&c, addr).await;
            if got == want {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(got, want, "node index {i} ka data alag");
    }
}

// Naya node asli gRPC peer port se snapshot le kar judta hai: `opts` ki suraksha (token ya mTLS) snapshot wale alag
// connection par bhi chalni chahiye.
async fn joins_by_snapshot(opts: Opts) {
    let mut c = start_full(
        3,
        Opts {
            small_snapshots: true,
            ..opts
        },
    )
    .await;
    fill(&c, 1, 40).await;
    // Har node ka log aage se kat chuka ho: tab koi bhi leader ho, naye node ko snapshot hi milega.
    let end = Instant::now() + Duration::from_secs(30);
    while !c.nodes.iter().all(|n| {
        let m = n.raft.raft().metrics().borrow_watched().clone();
        m.purged.is_some_and(|p| p.index >= 10)
    }) {
        assert!(Instant::now() < end, "log kabhi purge nahi hua");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (cl, pl) = two_listeners().await;
    let new = spawn_node(c._root.path(), 4, &c.opts, None, cl, pl).await;
    let me = join_addr(&new.peer, &new.client);
    let peer_token = match c.opts.peer_mtls {
        Some(_) => None,
        None => c.opts.token.clone(),
    };
    let t =
        GrpcTransport::with_security(peer_token, c.opts.peer_mtls.as_ref().map(peer_client_tls));
    wisedb_server::join_cluster(&t, &c.nodes[0].peer, 4, &me)
        .await
        .unwrap();
    let got = new.raft.snapshot_stats();
    assert!(
        got.installed >= 1 && got.chunks_received > 1,
        "snapshot se nahi juda: {got:?}"
    );
    assert!(c
        .nodes
        .iter()
        .all(|n| n.raft.snapshot_stats().json_sent == 0));
    c.addrs.push(new.client.clone());
    c.nodes.push(new);
    exec(&c, 0, "", "kw_put t ( id ) kw_rows (41);").await;
    let want: Vec<i64> = (1..=41).collect();
    for addr in c.addrs.clone() {
        let end = Instant::now() + Duration::from_secs(30);
        let mut ids = local_ids(&c, &addr).await;
        while ids != want && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(100)).await;
            ids = local_ids(&c, &addr).await;
        }
        assert_eq!(ids, want, "{addr} ka data alag");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_node_joins_by_snapshot_over_grpc_with_a_token() {
    joins_by_snapshot(Opts {
        token: Some("cluster-shared-secret-123".into()),
        ..Opts::default()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_node_joins_by_snapshot_over_mutual_tls() {
    let certs = common::gen_certs();
    joins_by_snapshot(Opts {
        client_tls: Some(certs.clone()),
        peer_mtls: Some(certs),
        ..Opts::default()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn admin_commands_over_execute_add_remove_and_need_the_admin_token() {
    let mut c = start_full(3, admin_opts()).await;
    fill(&c, 1, 5).await;
    let (cl, pl) = two_listeners().await;
    let new = spawn_node(c._root.path(), 4, &c.opts, None, cl, pl).await;
    let me = join_addr(&new.peer, &new.client);
    let cmd = format!("kw_node_add 4 '{me}';");
    // Admin token ke bina: mana, aur node nahi judta.
    let r = exec(&c, 0, "", &cmd).await;
    assert_eq!(
        r.code,
        wisedb_server::pb::ErrorCode::PermissionDenied as i32,
        "{}",
        r.error
    );
    // Galat token bhi mana.
    let r = exec_as(&c, 0, "", &cmd, Some("wrong-admin-token-123")).await;
    assert_eq!(
        r.code,
        wisedb_server::pb::ErrorCode::PermissionDenied as i32
    );
    assert_eq!(status(&c, 0).await.len(), 3);
    // Address mein `#` nahi: saaf error.
    let r = exec_as(
        &c,
        0,
        "",
        "kw_node_add 9 'http://127.0.0.1:1';",
        Some(ADMIN),
    )
    .await;
    assert!(!r.error.is_empty() && r.results.is_empty(), "{r:?}");
    // Sahi token (follower se bhejo: leader par redirect).
    let follower = c.nodes.iter().position(|n| !n.raft.is_leader()).unwrap();
    let r = exec_as(&c, follower, "", &cmd, Some(ADMIN)).await;
    assert!(r.error.is_empty(), "{}", r.error);
    c.addrs.push(new.client.clone());
    c.nodes.push(new);
    assert_eq!(status(&c, 0).await.len(), 4);
    // Ab node 3 hatao: baaki (1, 2, 4) par writes chalte rehte hain.
    let r = exec_as(&c, 0, "", "kw_node_drop 3;", Some(ADMIN)).await;
    assert!(r.error.is_empty(), "{}", r.error);
    let st = status(&c, 0).await;
    assert_eq!(
        st.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
        vec![1, 2, 4],
        "{st:?}"
    );
    // Hataya hua node band bhi kar do (machine hata di): baaki 3 par writes phir bhi chalte hain.
    if let Some(stop) = c.nodes[2].stop.take() {
        let _ = stop.send(());
    }
    if let Some(done) = c.nodes[2].done.take() {
        assert_eq!(done.await.unwrap().unwrap(), ServeExit::Signal);
    }
    let r = exec(&c, 0, "", "kw_put t ( id ) kw_rows (6);").await;
    assert!(r.error.is_empty(), "{}", r.error);
    let want: Vec<i64> = (1..=6).collect();
    let addr4 = c.addrs[3].clone();
    let mut got = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end && got != want {
        got = local_ids(&c, &addr4).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(got, want);
    // Aakhri bacha voter / anjaana node hatana mana.
    let r = exec_as(&c, 0, "", "kw_node_drop 77;", Some(ADMIN)).await;
    assert!(!r.error.is_empty(), "anjaana node hat nahi sakta");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_simultaneous_membership_changes_are_serialized_and_both_succeed() {
    let mut c = start_full(3, admin_opts()).await;
    fill(&c, 1, 3).await;
    let mut cmds = Vec::new();
    for id in [4u64, 5] {
        let (cl, pl) = two_listeners().await;
        let n = spawn_node(c._root.path(), id, &c.opts, None, cl, pl).await;
        cmds.push(format!(
            "kw_node_add {id} '{}';",
            join_addr(&n.peer, &n.client)
        ));
        c.addrs.push(n.client.clone());
        c.nodes.push(n);
    }
    // Dono ek saath: ek waqt par ek badlaav (lock), isliye dono poore hone chahiye.
    let (a, b) = tokio::join!(
        exec_as(&c, 0, "", &cmds[0], Some(ADMIN)),
        exec_as(&c, 0, "", &cmds[1], Some(ADMIN))
    );
    assert!(a.error.is_empty(), "{}", a.error);
    assert!(b.error.is_empty(), "{}", b.error);
    assert_eq!(status(&c, 0).await.len(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peer_port_demands_a_client_certificate() {
    use wisedb_server::pb::wise_db_peer_client::WiseDbPeerClient;
    use wisedb_server::pb::ClusterStatusRequest;
    let certs = common::gen_certs();
    let c = start_full(
        3,
        Opts {
            peer_mtls: Some(certs.clone()),
            ..Opts::default()
        },
    )
    .await;
    // mTLS peer port par bhi cluster bana (peers ek dusre ko certificate dikhate hain) aur data replicate hota hai.
    fill(&c, 1, 3).await;
    let peer = c.nodes[0].peer.clone();
    let call = |tls: tonic::transport::ClientTlsConfig, addr: String| async move {
        let ep = tonic::transport::Endpoint::from_shared(addr)
            .unwrap()
            .tls_config(tls)
            .unwrap();
        let ch = ep.connect().await.map_err(|e| e.to_string())?;
        WiseDbPeerClient::new(ch)
            .cluster_status(ClusterStatusRequest {})
            .await
            .map(|r| r.into_inner().nodes.len())
            .map_err(|e| e.to_string())
    };
    // Sahi cert: chalta hai.
    assert_eq!(call(peer_client_tls(&certs), peer.clone()).await, Ok(3));
    // Server ko verify kare par apna cert na dikhaye: mana.
    let no_cert = tonic::transport::ClientTlsConfig::new()
        .ca_certificate(tonic::transport::Certificate::from_pem(&certs.ca_pem));
    assert!(
        call(no_cert, peer.clone()).await.is_err(),
        "bina client cert ke peer port khula hai"
    );
    // Kisi aur CA ka cert: mana.
    let other = common::gen_certs();
    let wrong = tonic::transport::ClientTlsConfig::new()
        .ca_certificate(tonic::transport::Certificate::from_pem(&certs.ca_pem))
        .identity(tonic::transport::Identity::from_pem(
            &other.cert_pem,
            &other.key_pem,
        ));
    assert!(
        call(wrong, peer).await.is_err(),
        "galat CA ka cert chal gaya"
    );
}

// ---------------- Day 43: cluster mode mein streaming aur cursors ----------------

// Ek node se stream karke saare chunks.
async fn stream_from(
    c: &Cluster,
    addr: &str,
    session: &str,
    text: &str,
    level: i32,
) -> Vec<ResultChunk> {
    let mut st = connect(addr, c.ca_pem.as_deref())
        .await
        .execute_stream(with_token(
            c,
            ExecuteRequest {
                session_id: session.into(),
                text: text.into(),
                consistency: level,
                ..Default::default()
            },
        ))
        .await
        .unwrap()
        .into_inner();
    let mut out = Vec::new();
    while let Some(chunk) = st.message().await.unwrap() {
        out.push(chunk);
    }
    out
}

fn streamed_rows(chunks: &[ResultChunk]) -> usize {
    chunks
        .iter()
        .filter_map(|c| c.result.as_ref())
        .map(|r| r.rows.len())
        .sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streaming_and_cursors_follow_the_cluster_read_rules() {
    let c = start(3).await;
    let r = exec(&c, 0, "", "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    assert!(r.error.is_empty(), "{}", r.error);
    fill(&c, 0, 30).await; // inclusive: 31 rows
    let leader = find_leader(&c).await;
    let follower = c.addrs.iter().find(|a| **a != leader).unwrap().clone();

    // Leader par STRONG stream: saari rows aur ek hi `end_of_stream`.
    let got = stream_from(&c, &leader, "", "kw_get id kw_from t;", 0).await;
    assert_eq!(streamed_rows(&got), 31);
    assert!(got.last().unwrap().end_of_stream, "{got:?}");

    // Follower par STRONG stream: redirect (leader ka client address), koi row nahi.
    let got = stream_from(&c, &follower, "", "kw_get id kw_from t;", 0).await;
    assert_eq!(streamed_rows(&got), 0);
    let last = got.last().unwrap();
    assert_eq!(last.code, ErrorCode::NotLeader as i32, "{}", last.error);
    assert_eq!(last.leader_addr, leader);

    // Follower par EVENTUAL stream: local data (apply hone tak poll).
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let got = stream_from(
            &c,
            &follower,
            "",
            "kw_get id kw_from t;",
            Consistency::Eventual as i32,
        )
        .await;
        if streamed_rows(&got) == 31 && got.last().unwrap().end_of_stream {
            break;
        }
        assert!(Instant::now() < end, "follower par rows nahi aayi: {got:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Stream ke andar write statement bhi Raft se jaata hai.
    let got = stream_from(
        &c,
        &leader,
        "",
        "kw_put t ( id ) kw_rows (100); kw_get id kw_from t;",
        0,
    )
    .await;
    assert!(got.iter().all(|x| x.error.is_empty()), "{got:?}");
    assert_eq!(streamed_rows(&got), 32);

    // Cursor: leader par khulta hai, snapshot par tika rehta hai.
    let session = open_session_on(&c, &leader).await;
    let mut client = connect(&leader, c.ca_pem.as_deref()).await;
    let open = |session: &str| OpenCursorRequest {
        session_id: session.into(),
        text: "kw_get id kw_from t;".into(),
        consistency: 0,
        first_rows: 10,
        ..Default::default()
    };
    let first = client
        .open_cursor(open(&session))
        .await
        .unwrap()
        .into_inner();
    assert!(first.error.is_empty(), "{}", first.error);
    let mut n = first.result.as_ref().unwrap().rows.len();
    assert_eq!(n, 10);
    fill(&c, 200, 210).await; // cursor ke baad ki likhaai uske snapshot mein nahi
    loop {
        let r = client
            .fetch_more(FetchMoreRequest {
                session_id: session.clone(),
                cursor_id: first.cursor_id,
                rows: 8,
            })
            .await
            .unwrap()
            .into_inner();
        assert!(r.error.is_empty(), "{}", r.error);
        n += r.result.as_ref().unwrap().rows.len();
        if r.done {
            break;
        }
    }
    assert_eq!(n, 32);

    // Follower par STRONG cursor: redirect.
    let fs = open_session_on(&c, &follower).await;
    let r = connect(&follower, c.ca_pem.as_deref())
        .await
        .open_cursor(open(&fs))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r.code, ErrorCode::NotLeader as i32, "{}", r.error);
    assert_eq!(r.leader_addr, leader);
}

// Prepared statement cluster mein: write Raft se (bound `Op` propose hota hai), follower redirect deta hai.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prepared_statements_replicate_through_raft() {
    let c = start(3).await;
    let r = exec(&c, 0, "", "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    assert!(r.error.is_empty(), "{}", r.error);
    let leader = find_leader(&c).await;
    let follower = c.addrs.iter().find(|a| **a != leader).unwrap().clone();
    for (addr, want) in [(&leader, ErrorCode::Ok), (&follower, ErrorCode::NotLeader)] {
        let session = open_session_on(&c, addr).await;
        let mut client = connect(addr, c.ca_pem.as_deref()).await;
        let id = client
            .prepare(wisedb_server::pb::PrepareRequest {
                session_id: session.clone(),
                text: "kw_put t ( id ) kw_rows (kw_arg)".into(),
            })
            .await
            .unwrap()
            .into_inner()
            .statement_id;
        let resp = client
            .execute(ExecuteRequest {
                session_id: session,
                statement_id: id,
                params: vec![wisedb_server::convert::datum_to_pb(
                    &wisedb_model::Datum::Int(7),
                )],
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(resp.code, want as i32, "{}", resp.error);
    }
    assert_eq!(rows(&exec(&c, 0, "", "kw_get id kw_from t;").await), 1);
}

// Day 44: cluster mode mein txn buffer / write ki seema leader par, propose se pehle; fail hone par txn rollback.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_oversized_transaction_is_refused_before_raft() {
    let c = start_full(
        1,
        Opts {
            service: ServiceConfig {
                max_txn_bytes: 20_000,
                ..ServiceConfig::default()
            },
            ..Opts::default()
        },
    )
    .await;
    let r = exec(
        &c,
        0,
        "",
        "kw_make kw_tbl t ( id t_int, pad t_text ) kw_key ( id );",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    let leader = find_leader(&c).await;
    let sid = open_session_on(&c, &leader).await;
    let put = |ids: std::ops::Range<i64>| {
        let pad = "x".repeat(200);
        let rows: Vec<String> = ids.map(|i| format!("({i},'{pad}')")).collect();
        format!("kw_put t ( id, pad ) kw_rows {};", rows.join(","))
    };
    // Har insert seema ke andar, dono milkar bahar.
    let r = exec(&c, 0, &sid, &format!("kw_begin; {}", put(0..40))).await;
    assert!(r.error.is_empty(), "{}", r.error);
    let r = exec(&c, 0, &sid, &put(40..80)).await;
    assert_eq!(r.code, ErrorCode::ResourceExhausted as i32, "{r:?}");
    assert!(r.error.contains("transaction bahut badi"), "{}", r.error);
    let r = exec(&c, 0, &sid, "kw_commit;").await;
    assert!(!r.error.is_empty(), "txn rollback ho chuki honi chahiye");
    // Auto-commit write bhi.
    let r = exec(&c, 0, "", &put(0..200)).await;
    assert_eq!(r.code, ErrorCode::ResourceExhausted as i32, "{r:?}");
    let r = exec(&c, 0, "", "kw_get id kw_from t;").await;
    assert_eq!(rows(&r), 0, "{r:?}");
}

// Day 41: merge ops Raft se normal Op ki tarah jaate hain; teeno nodes par ek hi jod (fold order = log order).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn merges_converge_to_the_same_sum_on_every_node() {
    let c = start(3).await;
    let r = exec(
        &c,
        0,
        "",
        "kw_make kw_tbl t ( id t_int, n t_int ) kw_key ( id ); kw_put t ( id, n ) kw_rows (1, 0);",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    for _ in 0..40 {
        let r = exec(&c, 0, "", "kw_chg t kw_set n kw_add 1 kw_when id == 1;").await;
        assert!(r.error.is_empty(), "{}", r.error);
    }
    let end = Instant::now() + Duration::from_secs(30);
    for addr in &c.addrs {
        loop {
            // Eventual read: isi node ka apna data.
            let session = open_session_on(&c, addr).await;
            let mut client = connect(addr, c.ca_pem.as_deref()).await;
            let resp = client
                .execute(with_token(
                    &c,
                    ExecuteRequest {
                        session_id: session,
                        text: "kw_level lv_eventual; kw_get n kw_from t kw_when id == 1;".into(),
                        ..Default::default()
                    },
                ))
                .await
                .unwrap()
                .into_inner();
            let got = resp
                .results
                .last()
                .and_then(|r| r.rows.first())
                .map(|row| format!("{row:?}"));
            if got.as_ref().is_some_and(|g| g.contains("Int(40)")) {
                break;
            }
            assert!(Instant::now() < end, "{addr}: {got:?} {}", resp.error);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

// Day 54: partial update Raft se jaata hai aur har node par wahi document banta hai.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn partial_updates_give_the_same_document_on_every_node() {
    let c = start(3).await;
    let r = exec(
        &c,
        0,
        "",
        r#"kw_make kw_doc d; kw_put d ( id, doc ) kw_rows (1, '{"a":{"b":1},"tags":["x"]}');"#,
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    // follower (node 2) se bhejo: write hai, to leader par jaana chahiye
    let r = exec(
        &c,
        2,
        "",
        "kw_chg d kw_set a.c == 'pune', tags kw_push 'y', n kw_add 5 kw_when id == 1;",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    let end = Instant::now() + Duration::from_secs(30);
    for addr in &c.addrs {
        loop {
            // Eventual read: isi node ka apna data.
            let session = open_session_on(&c, addr).await;
            let mut client = connect(addr, c.ca_pem.as_deref()).await;
            let resp = client
                .execute(with_token(
                    &c,
                    ExecuteRequest {
                        session_id: session,
                        text: "kw_level lv_eventual; kw_get id kw_from d kw_when a.c == 'pune' kw_and tags kw_has 'y' kw_and n == 5 kw_and a.b == 1;".into(),
                        ..Default::default()
                    },
                ))
                .await
                .unwrap()
                .into_inner();
            if rows(&resp) == 1 {
                break;
            }
            assert!(Instant::now() < end, "{addr}: {}", resp.error);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

// Day 55: inverted index Raft se banta hai; har node ka apna index usi data se wahi jawab deta hai.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_inverted_index_answers_the_same_on_every_node() {
    let c = start(3).await;
    let r = exec(
        &c,
        0,
        "",
        r#"kw_make kw_doc d; kw_put d ( id, doc ) kw_rows (1, '{"tags":["x"]}'), (2, '{"tags":["y"]}');"#,
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    let r = exec(
        &c,
        2,
        "",
        "kw_make kw_inv d . tags; kw_chg d kw_set tags kw_push 'y' kw_when id == 1;",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    let end = Instant::now() + Duration::from_secs(30);
    for addr in &c.addrs {
        loop {
            // Eventual read: isi node ka apna data aur apna index.
            let session = open_session_on(&c, addr).await;
            let mut client = connect(addr, c.ca_pem.as_deref()).await;
            let resp = client
                .execute(with_token(
                    &c,
                    ExecuteRequest {
                        session_id: session,
                        text: "kw_level lv_eventual; kw_get id kw_from d kw_when tags kw_has 'y';"
                            .into(),
                        ..Default::default()
                    },
                ))
                .await
                .unwrap()
                .into_inner();
            if rows(&resp) == 2 {
                break;
            }
            assert!(Instant::now() < end, "{addr}: {}", resp.error);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

// Day 57: aggregate read hai: STRONG har raaste se wahi jawab, stream bhi, aur follower par redirect.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn strong_aggregates_follow_the_read_rules() {
    let c = start(3).await;
    let r = exec(&c, 0, "", "kw_make kw_tbl t ( id t_int ) kw_key ( id );").await;
    assert!(r.error.is_empty(), "{}", r.error);
    fill(&c, 0, 30).await; // inclusive: 31 rows
    let q = "kw_get f_count(kw_all), f_sum(id) kw_from t;";
    let values = |r: &ExecuteResponse| format!("{:?}", r.results.last().map(|x| &x.rows));
    let leader = find_leader(&c).await;
    let first = exec(&c, 0, "", q).await;
    assert!(first.error.is_empty(), "{}", first.error);
    assert_eq!(rows(&first), 1);
    for via in 1..3 {
        assert_eq!(values(&exec(&c, via, "", q).await), values(&first));
    }
    let got = stream_from(&c, &leader, "", q, 0).await;
    assert_eq!(streamed_rows(&got), 1);
    let follower = c.addrs.iter().find(|a| **a != leader).unwrap().clone();
    let got = stream_from(&c, &follower, "", q, 0).await;
    let last = got.last().unwrap();
    assert_eq!(last.code, ErrorCode::NotLeader as i32, "{}", last.error);
}

// ---- Decision 0057: cluster transaction mein read + commit par conflict check ----

// Ek request seedha `addr` par (redirect follow nahi: test ko jawab jaisa hai waisa chahiye).
async fn send_to(c: &Cluster, addr: &str, session: &str, text: &str) -> ExecuteResponse {
    connect(addr, c.ca_pem.as_deref())
        .await
        .execute(with_token(
            c,
            ExecuteRequest {
                session_id: session.into(),
                text: text.into(),
                consistency: 0,
                ..Default::default()
            },
        ))
        .await
        .unwrap()
        .into_inner()
}

// `send_to`, jise safal hona hi hai.
async fn must(c: &Cluster, addr: &str, session: &str, text: &str) -> ExecuteResponse {
    let r = send_to(c, addr, session, text).await;
    assert_eq!(r.error, "", "`{text}`");
    r
}

// Aakhri nateeje ka pehla column (int).
fn ints(r: &ExecuteResponse) -> Vec<i64> {
    let last = r.results.last().unwrap();
    last.rows
        .iter()
        .map(|row| match row.values[0].kind {
            Some(wisedb_server::pb::value::Kind::Int(i)) => i,
            ref other => panic!("{other:?}"),
        })
        .collect()
}

// Table `t (id, n)` mein ek row (1, 0). Leader ka address lautata hai.
async fn counter_cluster(c: &Cluster) -> String {
    exec(
        c,
        0,
        "",
        "kw_make kw_tbl t ( id t_int, n t_int ) kw_key ( id );",
    )
    .await;
    exec(c, 0, "", "kw_put t ( id, n ) kw_rows (1, 0);").await;
    find_leader(c).await
}

const READ_N: &str = "kw_get n kw_from t kw_when id == 1;";

fn set_n(n: i64) -> String {
    format!("kw_chg t kw_set n == {n} kw_when id == 1;")
}

// Har node ki local state mein `n` yahi ho (dheere-dheere pahunchta hai).
async fn every_node_has_n(c: &Cluster, n: i64) {
    let end = Instant::now() + Duration::from_secs(20);
    for addr in &c.addrs {
        loop {
            let r = connect(addr, c.ca_pem.as_deref())
                .await
                .execute(with_token(
                    c,
                    ExecuteRequest {
                        text: READ_N.into(),
                        consistency: Consistency::Eventual as i32,
                        ..Default::default()
                    },
                ))
                .await
                .unwrap()
                .into_inner();
            if ints(&r) == vec![n] {
                break;
            }
            assert!(
                Instant::now() < end,
                "{addr}: n = {:?}, chahiye {n}",
                ints(&r)
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

// Padhi value commit se pehle badal gayi: Conflict, aur kisi node par kuch nahi likha jaata.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_read_aborts_the_commit_on_every_node() {
    let c = start(3).await;
    let leader = counter_cluster(&c).await;
    let tx = open_session_on(&c, &leader).await;
    must(&c, &leader, &tx, "kw_begin;").await;
    assert_eq!(ints(&must(&c, &leader, &tx, READ_N).await), vec![0]);
    must(&c, &leader, "", &set_n(10)).await;
    must(&c, &leader, &tx, &set_n(1)).await;
    let r = send_to(&c, &leader, &tx, "kw_commit;").await;
    assert_eq!(r.code, ErrorCode::Conflict as i32, "{}", r.error);
    every_node_has_n(&c, 10).await;

    // Bina badlaav ke wahi transaction commit hoti hai; doosri table / row ka write beech mein ho to bhi.
    must(&c, &leader, &tx, "kw_begin;").await;
    assert_eq!(ints(&must(&c, &leader, &tx, READ_N).await), vec![10]);
    must(&c, &leader, "", "kw_put t ( id, n ) kw_rows (2, 5);").await;
    must(&c, &leader, &tx, &set_n(11)).await;
    let r = must(&c, &leader, &tx, "kw_commit;").await;
    // Sirf likhne wala statement aur `Ok`: andar ka check client ko nahi dikhta.
    assert_eq!(r.results.len(), 2);
    every_node_has_n(&c, 11).await;
}

// Read-only transaction, phantom (nayi matching row), DDL aur index se padhi rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_checks_cover_read_only_phantoms_and_index_reads() {
    let c = start(1).await;
    let leader = counter_cluster(&c).await;
    let tx = open_session_on(&c, &leader).await;
    let commit = |want_conflict: bool| {
        let (c, leader, tx) = (&c, &leader, &tx);
        async move {
            let r = send_to(c, leader, tx, "kw_commit;").await;
            let want = if want_conflict {
                ErrorCode::Conflict
            } else {
                ErrorCode::Ok
            };
            assert_eq!(r.code, want as i32, "{}", r.error);
        }
    };

    // Sirf padhne wali: beech mein badli to Conflict, warna Ok.
    must(&c, &leader, &tx, "kw_begin;").await;
    must(&c, &leader, &tx, READ_N).await;
    commit(false).await;
    must(&c, &leader, &tx, "kw_begin;").await;
    must(&c, &leader, &tx, READ_N).await;
    must(&c, &leader, "", &set_n(3)).await;
    commit(true).await;

    // Phantom: filter se koi row nahi mili, phir ek match karne wali aa gayi.
    must(&c, &leader, &tx, "kw_begin;").await;
    let r = must(&c, &leader, &tx, "kw_get id kw_from t kw_when n == 50;").await;
    assert_eq!(rows(&r), 0);
    must(&c, &leader, "", "kw_put t ( id, n ) kw_rows (7, 50);").await;
    must(&c, &leader, &tx, &set_n(4)).await;
    commit(true).await;

    // Index se padha: match karne wali nayi row phir bhi pakdi jaati hai.
    must(&c, &leader, "", "kw_make kw_idx t . n;").await;
    must(&c, &leader, &tx, "kw_begin;").await;
    let r = must(&c, &leader, &tx, "kw_get id kw_from t kw_when n == 50;").await;
    assert_eq!(rows(&r), 1);
    must(&c, &leader, "", "kw_put t ( id, n ) kw_rows (8, 50);").await;
    must(&c, &leader, &tx, &set_n(4)).await;
    commit(true).await;

    // Write ke baad read: buffered write nahi dikhta, isliye saaf mana; transaction khuli rehti hai.
    must(&c, &leader, &tx, "kw_begin;").await;
    must(&c, &leader, &tx, &set_n(9)).await;
    let r = send_to(&c, &leader, &tx, READ_N).await;
    assert_eq!(r.code, ErrorCode::Invalid as i32, "{}", r.error);
    commit(false).await;
    assert_eq!(ints(&must(&c, &leader, "", READ_N).await), vec![9]);
}

// Ek transaction: counter padho, +1 likho. `Err` = jis statement ne mana kiya uska jawab.
async fn add_one(c: &Cluster, leader: &str, tx: &str) -> Result<(), ExecuteResponse> {
    let run = |text: String| async move {
        let r = send_to(c, leader, tx, &text).await;
        if r.error.is_empty() {
            Ok(r)
        } else {
            Err(r)
        }
    };
    run("kw_begin;".into()).await?;
    let n = ints(&run(READ_N.into()).await?)[0];
    run(set_n(n + 1)).await?;
    run("kw_commit;".into()).await?;
    Ok(())
}

// Kai clients ek hi counter badhate hain (padho, +1 likho, Conflict par dobara): koi update nahi khota.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_read_modify_write_loses_no_updates() {
    const CLIENTS: i64 = 6;
    const EACH: i64 = 5;
    let c = Arc::new(start(3).await);
    let leader = counter_cluster(&c).await;
    let mut tasks = Vec::new();
    for _ in 0..CLIENTS {
        let (c, mut leader) = (Arc::clone(&c), leader.clone());
        tasks.push(tokio::spawn(async move {
            let mut tx = open_session_on(&c, &leader).await;
            let mut done = 0;
            while done < EACH {
                match add_one(&c, &leader, &tx).await {
                    Ok(()) => done += 1,
                    Err(r) if r.code == ErrorCode::Conflict as i32 => {}
                    // Bhaari load mein election ho sakti hai. `NotLeader` = pakka kuch nahi likha, isliye asli client ki
                    // tarah naye leader par poori transaction dobara. Aakhri ginti phir bhi bilkul sahi honi chahiye.
                    // `Timeout` (nateeja anjaan) yahan nahi: us par test fail hi hona chahiye.
                    Err(r) if r.code == ErrorCode::NotLeader as i32 => {
                        leader = find_leader(&c).await;
                        tx = open_session_on(&c, &leader).await;
                    }
                    Err(r) => panic!("{}: {}", r.code, r.error),
                }
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    every_node_has_n(&c, CLIENTS * EACH).await;
}

// Node `i` ko leader banao (election trigger karte raho jab tak ho na jaaye).
async fn make_leader(c: &Cluster, i: usize) {
    let end = Instant::now() + Duration::from_secs(30);
    while !c.nodes[i].raft.is_leader() {
        assert!(Instant::now() < end, "node {i} leader nahi ban saka");
        c.nodes[i].raft.raft().trigger().elect(false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    // Baaki nodes bhi naye leader ko maan lein, aur wo STRONG read de sake.
    while find_leader(c).await != c.addrs[i] {
        assert!(Instant::now() < end, "cluster ne node {i} ko nahi maana");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leader_change_never_lets_a_stale_transaction_commit() {
    let c = start(3).await;
    let first = counter_cluster(&c).await;
    let old = c.addrs.iter().position(|a| *a == first).unwrap();
    let new = (old + 1) % 3;
    let tx = open_session_on(&c, &first).await;
    let tx2 = open_session_on(&c, &first).await;
    for s in [&tx, &tx2] {
        must(&c, &first, s, "kw_begin;").await;
        assert_eq!(ints(&must(&c, &first, s, READ_N).await), vec![0]);
        must(&c, &first, s, &set_n(1)).await;
    }

    make_leader(&c, new).await;
    // Purane leader par commit: NotLeader, kuch nahi likha; wahan naya read bhi nahi.
    let r = send_to(&c, &first, &tx, "kw_commit;").await;
    assert_eq!(r.code, ErrorCode::NotLeader as i32, "{}", r.error);
    // Commit ne buffer le liya tha: transaction khatam.
    let r = send_to(&c, &first, &tx, "kw_rollback;").await;
    assert_eq!(r.code, ErrorCode::Invalid as i32, "{}", r.error);
    must(&c, &c.addrs[new], "", &set_n(42)).await;

    // Leadership wapas: `tx2` ka read ab bhi purana hai, to Conflict.
    make_leader(&c, old).await;
    let r = send_to(&c, &first, &tx2, "kw_commit;").await;
    assert_eq!(r.code, ErrorCode::Conflict as i32, "{}", r.error);
    every_node_has_n(&c, 42).await;
}

// Transaction ke reads ki bhi seema (`max_txn_bytes`), aur jo dobara jaancha nahi ja sakta wo padhne par mana.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transaction_reads_are_bounded_and_limited_to_checkable_ops() {
    let c = start_full(
        1,
        Opts {
            service: ServiceConfig {
                max_txn_bytes: 20_000,
                ..ServiceConfig::default()
            },
            ..Opts::default()
        },
    )
    .await;
    exec(
        &c,
        0,
        "",
        "kw_make kw_tbl t ( id t_int, pad t_text ) kw_key ( id );",
    )
    .await;
    let leader = find_leader(&c).await;
    let pad = "x".repeat(200);
    for id in 0..150 {
        must(
            &c,
            &leader,
            "",
            &format!("kw_put t ( id, pad ) kw_rows ({id},'{pad}');"),
        )
        .await;
    }
    let tx = open_session_on(&c, &leader).await;
    must(&c, &leader, &tx, "kw_begin;").await;
    let r = send_to(&c, &leader, &tx, "kw_get id kw_from t;").await;
    assert_eq!(r.code, ErrorCode::ResourceExhausted as i32, "{}", r.error);
    // Ek row ka read seema ke andar hai.
    must(&c, &leader, &tx, "kw_get id kw_from t kw_when id == 1;").await;
    let r = send_to(&c, &leader, &tx, "kw_explain kw_get id kw_from t;").await;
    assert_eq!(r.code, ErrorCode::Invalid as i32, "{}", r.error);
    must(&c, &leader, &tx, "kw_rollback;").await;
}
