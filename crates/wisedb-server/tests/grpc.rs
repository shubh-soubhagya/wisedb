//! gRPC end-to-end: asli TCP socket (127.0.0.1, free port) par server, generated client se baat.

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_server::convert::datum_from_pb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{result_set::Kind, Consistency, ExecuteRequest, ExecuteResponse};
use wisedb_server::{SessionLimits, WiseDbServer, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Srv {
    _dir: TempDir,
    client: WiseDbClient<Channel>,
}

async fn start() -> Srv {
    start_with(SessionLimits::default()).await
}

async fn start_with(limits: SessionLimits) -> Srv {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::with_limits(lang, Executor::new(ModelDb::new(mgr)), limits);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(WiseDbServer::new(svc))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let client = WiseDbClient::connect(format!("http://{addr}"))
        .await
        .unwrap();
    Srv { _dir: dir, client }
}

async fn exec(c: &mut WiseDbClient<Channel>, session: &str, text: &str) -> ExecuteResponse {
    c.execute(ExecuteRequest {
        session_id: session.into(),
        text: text.into(),
        consistency: Consistency::Default as i32,
    })
    .await
    .unwrap()
    .into_inner()
}

fn int_col(r: &ExecuteResponse, col: usize) -> Vec<i64> {
    r.results
        .last()
        .unwrap()
        .rows
        .iter()
        .map(|row| match datum_from_pb(&row.values[col]) {
            Datum::Int(i) => i,
            d => panic!("{d:?}"),
        })
        .collect()
}

#[tokio::test]
async fn script_over_the_wire() {
    let mut s = start().await;
    let r = exec(
        &mut s.client,
        "",
        "kw_make kw_tbl items ( id t_int, name t_text, emb t_vec(2) ) kw_key ( id ); \
         kw_put items ( id, name, emb ) kw_rows (1,'a',[1,0]), (2,'b',[0,1]), (3,'c',[1,1]); \
         kw_get id kw_from items kw_when id > 1;",
    )
    .await;
    assert_eq!(r.error, "");
    assert_eq!(r.results.len(), 3);
    assert_eq!(r.results[1].kind, Kind::Affected as i32);
    assert_eq!(r.results[1].affected, 3);
    assert_eq!(int_col(&r, 0), vec![2, 3]);
    // nearest: distance saath aati hai
    let n = exec(
        &mut s.client,
        "",
        "kw_near 2 kw_in items.emb kw_to [1,0.2];",
    )
    .await;
    let res = &n.results[0];
    assert_eq!(res.kind, Kind::Scored as i32);
    assert_eq!(res.columns, vec!["id", "name", "emb"]);
    assert_eq!(int_col(&n, 0), vec![1, 3]); // Cosine (default metric): disha se nazdeeki
    assert!(res.rows[0].distance.unwrap() <= res.rows[1].distance.unwrap());
    // kv + value
    let k = exec(
        &mut s.client,
        "",
        "kw_kvput 'a' 'b'; kw_kvget 'a'; kw_kvget 'zz';",
    )
    .await;
    assert_eq!(k.results[1].value, b"b");
    assert!(k.results[1].has_value && !k.results[2].has_value);
}

#[tokio::test]
async fn errors_are_reported_with_partial_results() {
    let mut s = start().await;
    // syntax galti: kuch bhi nahi chalta (pehla statement bhi nahi)
    let r = exec(
        &mut s.client,
        "",
        "kw_make kw_tbl a ( id t_int ) kw_key ( id ); kw_get ???",
    )
    .await;
    assert!(!r.error.is_empty() && r.results.is_empty());
    let r = exec(&mut s.client, "", "kw_get kw_all kw_from a;").await;
    assert!(r.error.contains("a"), "{}", r.error); // table nahi bani
                                                   // runtime galti: pehle ka nateeja milta hai, phir error
    let r = exec(
        &mut s.client,
        "",
        "kw_make kw_tbl b ( id t_int ) kw_key ( id ); kw_get kw_all kw_from nope; kw_get kw_all kw_from b;",
    )
    .await;
    assert_eq!(r.results.len(), 1);
    assert!(!r.error.is_empty());
}

#[tokio::test]
async fn sessions_keep_transactions_across_calls_and_are_isolated() {
    let mut s = start().await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    assert_eq!(exec(&mut s.client, "A", "kw_begin;").await.error, "");
    exec(&mut s.client, "A", "kw_put t ( id ) kw_rows (1);").await;
    // A ko apni likhi dikhti hai, B ko (commit se pehle) nahi
    assert_eq!(
        int_col(&exec(&mut s.client, "A", "kw_get id kw_from t;").await, 0),
        vec![1]
    );
    assert!(int_col(&exec(&mut s.client, "B", "kw_get id kw_from t;").await, 0).is_empty());
    assert_eq!(exec(&mut s.client, "A", "kw_commit;").await.error, "");
    assert_eq!(
        int_col(&exec(&mut s.client, "B", "kw_get id kw_from t;").await, 0),
        vec![1]
    );
    // rollback
    exec(
        &mut s.client,
        "A",
        "kw_begin; kw_put t ( id ) kw_rows (2); kw_rollback;",
    )
    .await;
    assert_eq!(
        int_col(&exec(&mut s.client, "B", "kw_get id kw_from t;").await, 0),
        vec![1]
    );
    // khaali session_id = har baar naya: Commit bina Begin ke error
    assert!(!exec(&mut s.client, "", "kw_commit;").await.error.is_empty());
}

#[tokio::test]
async fn consistency_field_is_accepted_and_hidden() {
    let mut s = start().await;
    let r = s
        .client
        .execute(ExecuteRequest {
            session_id: "c".into(),
            text: "kw_kvput 'k' 'v';".into(),
            consistency: Consistency::Eventual as i32,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r.error, "");
    assert_eq!(r.results.len(), 1); // request ka level nateeje mein nahi
    let bad = s
        .client
        .execute(ExecuteRequest {
            session_id: "c".into(),
            text: String::new(),
            consistency: 99,
        })
        .await;
    assert!(bad.is_err());
}

#[tokio::test]
async fn many_concurrent_clients() {
    let s = start().await;
    let mut c0 = s.client.clone();
    exec(
        &mut c0,
        "",
        "kw_make kw_tbl t ( id t_int, who t_int ) kw_key ( id );",
    )
    .await;
    let mut tasks = Vec::new();
    for w in 0..8i64 {
        let mut c = s.client.clone();
        tasks.push(tokio::spawn(async move {
            for n in 0..25i64 {
                let id = w * 100 + n;
                let r = exec(
                    &mut c,
                    &format!("w{w}"),
                    &format!("kw_put t ( id, who ) kw_rows ({id}, {w});"),
                )
                .await;
                assert_eq!(r.error, "");
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let r = exec(&mut c0, "", "kw_get id kw_from t;").await;
    assert_eq!(int_col(&r, 0).len(), 200);
}

// ---- Session expiry: gayab client ki khuli transaction ko server khud rollback karta hai.

#[tokio::test]
async fn idle_session_with_open_txn_is_expired_and_rolled_back() {
    let mut s = start_with(SessionLimits {
        idle_ttl: Duration::from_millis(200),
        max_txn_age: Duration::from_secs(60),
    })
    .await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    let r = exec(
        &mut s.client,
        "gayab",
        "kw_begin; kw_put t ( id ) kw_rows (1);",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    // client gayab: koi request nahi; reaper ko session hatane ka waqt do
    tokio::time::sleep(Duration::from_millis(900)).await;
    // session ab naya/khaali: purani txn nahi, to Commit error deta hai
    let r = exec(&mut s.client, "gayab", "kw_commit;").await;
    assert!(
        !r.error.is_empty(),
        "expire hue session ka commit chal gaya"
    );
    // aur uska adha likha hissa kahin nahi pahuncha
    let r = exec(&mut s.client, "", "kw_get id kw_from t;").await;
    assert!(r.error.is_empty());
    assert!(r.results[0].rows.is_empty(), "rollback nahi hua");
}

#[tokio::test]
async fn active_client_cannot_hold_a_transaction_open_forever() {
    let mut s = start_with(SessionLimits {
        idle_ttl: Duration::from_secs(60),
        max_txn_age: Duration::from_millis(300),
    })
    .await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    let r = exec(
        &mut s.client,
        "busy",
        "kw_begin; kw_put t ( id ) kw_rows (1);",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    // session active rehta hai (idle nahi), par txn ki umar seema paar kar leti hai
    for _ in 0..16 {
        tokio::time::sleep(Duration::from_millis(60)).await;
        exec(&mut s.client, "busy", "kw_kvget 'x';").await;
    }
    let r = exec(&mut s.client, "busy", "kw_commit;").await;
    assert!(!r.error.is_empty(), "purani txn commit ho gayi");
    let r = exec(&mut s.client, "", "kw_get id kw_from t;").await;
    assert!(r.results[0].rows.is_empty(), "rollback nahi hua");
}

#[tokio::test]
async fn quick_transaction_within_limits_still_commits() {
    let mut s = start_with(SessionLimits {
        idle_ttl: Duration::from_millis(500),
        max_txn_age: Duration::from_secs(60),
    })
    .await;
    exec(
        &mut s.client,
        "",
        "kw_make kw_tbl t ( id t_int ) kw_key ( id );",
    )
    .await;
    let r = exec(
        &mut s.client,
        "ok",
        "kw_begin; kw_put t ( id ) kw_rows (1); kw_commit;",
    )
    .await;
    assert!(r.error.is_empty(), "{}", r.error);
    let r = exec(&mut s.client, "", "kw_get id kw_from t;").await;
    assert_eq!(r.results[0].rows.len(), 1);
}
