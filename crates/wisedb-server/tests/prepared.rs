//! Day 37: `Prepare` + params asli TCP par: injection, binary vector, DDL ke baad, LRU, stream aur cursor.

use std::time::Duration;

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use tonic::Code;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_server::convert::{datum_from_pb, datum_to_pb};
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{
    value::Kind, ErrorCode, ExecuteRequest, ExecuteResponse, OpenCursorRequest, OpenSessionRequest,
    PrepareRequest, Value,
};
use wisedb_server::{serve, ServeConfig, ServiceConfig, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Srv {
    _dir: TempDir,
    c: WiseDbClient<Channel>,
}

async fn start(cfg: ServiceConfig) -> Srv {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(std::sync::Arc::new(
        MvccDb::open(dir.path().join("db")).unwrap(),
    ))
    .unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::with_config(lang, Executor::new(ModelDb::new(mgr)), cfg);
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
    let c = WiseDbClient::connect(addr).await.unwrap();
    Srv { _dir: dir, c }
}

fn p(d: Datum) -> Value {
    datum_to_pb(&d)
}

fn int(i: i64) -> Value {
    p(Datum::Int(i))
}

fn text(s: &str) -> Value {
    p(Datum::Text(s.into()))
}

impl Srv {
    async fn session(&mut self) -> String {
        self.c
            .open_session(OpenSessionRequest {})
            .await
            .unwrap()
            .into_inner()
            .session_id
    }

    async fn exec(&mut self, req: ExecuteRequest) -> ExecuteResponse {
        self.c.execute(req).await.unwrap().into_inner()
    }

    async fn run(&mut self, text: &str) -> ExecuteResponse {
        let r = self
            .exec(ExecuteRequest {
                text: text.into(),
                ..Default::default()
            })
            .await;
        assert_eq!(r.error, "", "{text}");
        r
    }

    async fn prepare(&mut self, session: &str, text: &str) -> (u64, u32) {
        let r = self
            .c
            .prepare(PrepareRequest {
                session_id: session.into(),
                text: text.into(),
            })
            .await
            .unwrap()
            .into_inner();
        (r.statement_id, r.param_count)
    }

    async fn bound(&mut self, session: &str, id: u64, params: Vec<Value>) -> ExecuteResponse {
        self.exec(ExecuteRequest {
            session_id: session.into(),
            statement_id: id,
            params,
            ..Default::default()
        })
        .await
    }
}

fn rows(r: &ExecuteResponse) -> Vec<Vec<Datum>> {
    r.results
        .last()
        .unwrap()
        .rows
        .iter()
        .map(|r| r.values.iter().map(datum_from_pb).collect())
        .collect()
}

// Value mein quote, statement ka ant aur delete command: sirf ek text ban kar store hoti hai; table salamat.
#[tokio::test]
async fn an_injection_attempt_is_stored_as_plain_text() {
    let mut s = start(ServiceConfig::default()).await;
    s.run("kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id ); kw_put t ( id, v ) kw_rows (1, 'safe')")
        .await;
    let sid = s.session().await;
    let (id, n) = s
        .prepare(&sid, "kw_put t ( id, v ) kw_rows (kw_arg, kw_arg)")
        .await;
    assert_eq!(n, 2);
    let evil = "x'); kw_del kw_from t kw_when id == 1; --";
    let r = s.bound(&sid, id, vec![int(2), text(evil)]).await;
    assert_eq!(r.error, "");
    let got = rows(&s.run("kw_get id, v kw_from t").await);
    assert_eq!(
        got,
        vec![
            vec![Datum::Int(1), Datum::Text("safe".into())],
            vec![Datum::Int(2), Datum::Text(evil.into())],
        ]
    );
}

// Vector aur bytes binary jaate hain; ek-baar wala `text + params` bina Prepare ke.
#[tokio::test]
async fn vector_and_bytes_params_and_the_one_shot_form() {
    let mut s = start(ServiceConfig::default()).await;
    s.run("kw_make kw_tbl d ( id t_int, emb t_vec ( 3 ) ) kw_key ( id )")
        .await;
    for (i, v) in [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0]].iter().enumerate() {
        let r = s
            .exec(ExecuteRequest {
                text: "kw_put d ( id, emb ) kw_rows (kw_arg, kw_arg)".into(),
                params: vec![int(i as i64), p(Datum::Vector(v.to_vec()))],
                ..Default::default()
            })
            .await;
        assert_eq!(r.error, "");
    }
    let r = s
        .exec(ExecuteRequest {
            text: "kw_near kw_arg kw_in d . emb kw_to kw_arg".into(),
            params: vec![int(1), p(Datum::Vector(vec![0.1, 0.9, 0.0]))],
            ..Default::default()
        })
        .await;
    assert_eq!(r.error, "");
    assert_eq!(rows(&r)[0][0], Datum::Int(1));
    let blob = vec![0u8, 39, 59, 255];
    let r = s
        .exec(ExecuteRequest {
            text: "kw_kvput 'k' kw_arg; kw_kvget 'k'".into(),
            params: vec![p(Datum::Bytes(blob.clone()))],
            ..Default::default()
        })
        .await;
    assert_eq!(r.error, "");
    assert_eq!(r.results[1].value, blob);
}

// DDL ke baad wahi statement_id naye schema par chalta hai.
#[tokio::test]
async fn a_prepared_statement_follows_schema_changes() {
    let mut s = start(ServiceConfig::default()).await;
    s.run("kw_make kw_tbl t ( id t_int ) kw_key ( id ); kw_put t ( id ) kw_rows (1)")
        .await;
    let sid = s.session().await;
    let (id, _) = s.prepare(&sid, "kw_get kw_all kw_from t").await;
    assert_eq!(rows(&s.bound(&sid, id, vec![]).await)[0].len(), 1);
    s.run("kw_drop kw_tbl t; kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id ); kw_put t ( id, v ) kw_rows (7, 'n')")
        .await;
    assert_eq!(
        rows(&s.bound(&sid, id, vec![]).await),
        vec![vec![Datum::Int(7), Datum::Text("n".into())]]
    );
}

// Galat istemaal: ginti, anjaan / doosre session ka id, text + id, kharab JSON, bina session, LRU.
#[tokio::test]
async fn misuse_is_reported_with_the_right_code() {
    let mut s = start(ServiceConfig {
        max_prepared: 2,
        ..ServiceConfig::default()
    })
    .await;
    s.run("kw_make kw_tbl t ( id t_int ) kw_key ( id )").await;
    let sid = s.session().await;
    let other = s.session().await;
    let get = "kw_get id kw_from t kw_when id == kw_arg";
    let (a, _) = s.prepare(&sid, get).await;
    let code = |r: ExecuteResponse| r.code;
    assert_eq!(
        code(s.bound(&sid, a, vec![]).await),
        ErrorCode::Invalid as i32
    );
    assert_eq!(
        code(s.bound(&sid, a + 99, vec![int(1)]).await),
        ErrorCode::NotFound as i32
    );
    assert_eq!(
        code(s.bound(&other, a, vec![int(1)]).await),
        ErrorCode::NotFound as i32
    );
    let both = s
        .exec(ExecuteRequest {
            session_id: sid.clone(),
            text: get.into(),
            statement_id: a,
            params: vec![int(1)],
            ..Default::default()
        })
        .await;
    assert_eq!(code(both), ErrorCode::Invalid as i32);
    let json = Value {
        kind: Some(Kind::Json("{oops".into())),
    };
    let r = s.bound(&sid, a, vec![json]).await;
    assert!(r.error.contains("JSON"), "{}", r.error);
    // LRU: `a` ko taaza karo, phir do naye: beech wala `b` hatta hai.
    let (b, _) = s.prepare(&sid, get).await;
    assert_eq!(s.bound(&sid, a, vec![int(1)]).await.error, "");
    let (c, _) = s.prepare(&sid, get).await;
    assert_eq!(
        code(s.bound(&sid, b, vec![int(1)]).await),
        ErrorCode::NotFound as i32
    );
    assert_eq!(s.bound(&sid, a, vec![int(1)]).await.error, "");
    assert_eq!(s.bound(&sid, c, vec![int(1)]).await.error, "");
    // Bina session aur galat text.
    for (session, text, want) in [
        ("", get, Code::InvalidArgument),
        ("nahi-hai", get, Code::NotFound),
        (sid.as_str(), "bakwaas", Code::InvalidArgument),
    ] {
        let err =
            s.c.prepare(PrepareRequest {
                session_id: session.into(),
                text: text.into(),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code(), want, "{session} {text}");
    }
}

// Streaming aur cursor bhi statement_id + params lete hain.
#[tokio::test]
async fn streams_and_cursors_accept_prepared_statements() {
    let mut s = start(ServiceConfig::default()).await;
    s.run("kw_make kw_tbl t ( id t_int ) kw_key ( id ); kw_put t ( id ) kw_rows (1), (2), (3)")
        .await;
    let sid = s.session().await;
    let (id, _) = s
        .prepare(&sid, "kw_get id kw_from t kw_when id > kw_arg")
        .await;
    let mut stream =
        s.c.execute_stream(ExecuteRequest {
            session_id: sid.clone(),
            statement_id: id,
            params: vec![int(1)],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let mut n = 0;
    while let Some(chunk) = stream.message().await.unwrap() {
        assert_eq!(chunk.error, "");
        n += chunk.result.map_or(0, |r| r.rows.len());
    }
    assert_eq!(n, 2);
    let cur =
        s.c.open_cursor(OpenCursorRequest {
            session_id: sid,
            statement_id: id,
            params: vec![int(2)],
            first_rows: 10,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(cur.error, "");
    assert_eq!(cur.result.map_or(0, |r| r.rows.len()), 1);
}
