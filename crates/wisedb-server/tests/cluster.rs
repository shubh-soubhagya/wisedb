//! Cluster mode gRPC par: 3 servers (asli sockets), writes Raft se, redirect, atomic transaction, EVENTUAL reads.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_raft::{NodeOptions, RaftNode, Transport};
use wisedb_server::auth::attach;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{ExecuteRequest, ExecuteResponse, OpenSessionRequest};
use wisedb_server::{secured, GrpcTransport, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Cluster {
    _root: TempDir,
    addrs: Vec<String>,
    // Cluster ka shared token (None = auth band).
    token: Option<Arc<str>>,
    // TLS ho to client ke liye CA.
    ca_pem: Option<String>,
}

async fn start(n: u64) -> Cluster {
    start_with(n, None).await
}

async fn start_with(n: u64, token: Option<&str>) -> Cluster {
    start_full(n, token, None).await
}

async fn start_full(n: u64, token: Option<&str>, certs: Option<&common::Certs>) -> Cluster {
    let token: Option<Arc<str>> = token.map(Into::into);
    let scheme = if certs.is_some() { "https" } else { "http" };
    let root = TempDir::new().unwrap();
    let lang = Arc::new(Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap());
    // Pehle saare ports le lo (peers map ke liye), phir nodes banao.
    let mut listeners = Vec::new();
    for _ in 0..n {
        listeners.push(TcpListener::bind("127.0.0.1:0").await.unwrap());
    }
    let addrs: Vec<String> = listeners
        .iter()
        .map(|l| format!("{scheme}://{}", l.local_addr().unwrap()))
        .collect();
    let members: BTreeMap<u64, String> = addrs
        .iter()
        .enumerate()
        .map(|(i, a)| (i as u64 + 1, a.clone()))
        .collect();
    for (i, listener) in listeners.into_iter().enumerate() {
        let id = i as u64 + 1;
        let dir = root.path().join(format!("n{id}"));
        std::fs::create_dir_all(dir.join("db")).unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.join("db")).unwrap())).unwrap();
        let exec = Arc::new(Executor::new(ModelDb::new(mgr)));
        let transport: Arc<dyn Transport> = Arc::new(GrpcTransport::with_security(
            token.clone(),
            certs.map(|c| {
                tonic::transport::ClientTlsConfig::new()
                    .ca_certificate(tonic::transport::Certificate::from_pem(&c.ca_pem))
            }),
        ));
        let opts = NodeOptions {
            election_min_ms: 300,
            election_max_ms: 600,
            heartbeat_ms: 80,
            ..NodeOptions::default()
        };
        let node = RaftNode::start(id, &dir, Arc::clone(&exec), transport, opts)
            .await
            .unwrap();
        if id == 1 {
            node.initialize(members.clone()).await.unwrap();
        }
        let svc = WiseDbService::clustered(Arc::clone(&lang), exec, node);
        let mut builder = tonic::transport::Server::builder();
        if let Some(c) = certs {
            builder = builder
                .tls_config(tonic::transport::ServerTlsConfig::new().identity(
                    tonic::transport::Identity::from_pem(&c.cert_pem, &c.key_pem),
                ))
                .unwrap();
        }
        tokio::spawn(
            builder
                .add_service(secured(svc, token.clone()))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
    }
    Cluster {
        _root: root,
        addrs,
        token,
        ca_pem: certs.map(|c| c.ca_pem.clone()),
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
    let mut addr = c.addrs[via].clone();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let mut req = tonic::Request::new(ExecuteRequest {
            session_id: session.into(),
            text: text.into(),
            consistency: 0,
        });
        attach(&mut req, c.token.as_deref()).unwrap();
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
    // transaction ke andar read: mana
    cl.execute(send("kw_begin;")).await.unwrap();
    let r = cl
        .execute(send("kw_get id kw_from t;"))
        .await
        .unwrap()
        .into_inner();
    assert!(r.error.contains("transaction ke andar read"), "{}", r.error);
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
    let c = start_full(3, Some("cluster-shared-secret-123"), Some(&certs)).await;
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
