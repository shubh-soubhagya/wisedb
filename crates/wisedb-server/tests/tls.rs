//! TLS: sahi CA se connect hota hai; plaintext aur galat CA wale client nahi.

mod common;

use std::sync::Arc;

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity, ServerTlsConfig};
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::ExecuteRequest;
use wisedb_server::{secured, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

async fn start(certs: &common::Certs) -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::new(lang, Executor::new(ModelDb::new(mgr)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let tls = ServerTlsConfig::new().identity(Identity::from_pem(&certs.cert_pem, &certs.key_pem));
    tokio::spawn(
        tonic::transport::Server::builder()
            .tls_config(tls)
            .unwrap()
            .add_service(secured(svc, None))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    (dir, addr.to_string())
}

fn req() -> ExecuteRequest {
    ExecuteRequest {
        session_id: String::new(),
        text: "kw_kvput 'a' 'b'; kw_kvget 'a';".into(),
        consistency: 0,
        ..Default::default()
    }
}

async fn try_connect(
    url: String,
    ca_pem: Option<&str>,
) -> Result<WiseDbClient<tonic::transport::Channel>, tonic::transport::Error> {
    let mut ep = Endpoint::from_shared(url).unwrap();
    if let Some(ca) = ca_pem {
        ep = ep
            .tls_config(ClientTlsConfig::new().ca_certificate(Certificate::from_pem(ca)))
            .unwrap();
    }
    Ok(WiseDbClient::new(ep.connect().await?))
}

#[tokio::test]
async fn client_with_the_right_ca_talks_over_tls() {
    let certs = common::gen_certs();
    let (_d, addr) = start(&certs).await;
    let mut c = try_connect(format!("https://{addr}"), Some(&certs.ca_pem))
        .await
        .unwrap();
    let r = c.execute(req()).await.unwrap().into_inner();
    assert!(r.error.is_empty(), "{}", r.error);
}

#[tokio::test]
async fn plaintext_client_cannot_use_a_tls_server() {
    let certs = common::gen_certs();
    let (_d, addr) = start(&certs).await;
    // `http://` se: ya connect hi fail, ya pehli RPC fail; kaam nahi karna chahiye.
    let worked = match try_connect(format!("http://{addr}"), None).await {
        Ok(mut c) => c.execute(req()).await.is_ok(),
        Err(_) => false,
    };
    assert!(!worked, "plaintext client TLS server se baat kar paaya");
}

#[tokio::test]
async fn client_trusting_a_different_ca_is_refused() {
    let certs = common::gen_certs();
    let other = common::gen_certs();
    let (_d, addr) = start(&certs).await;
    let worked = match try_connect(format!("https://{addr}"), Some(&other.ca_pem)).await {
        Ok(mut c) => c.execute(req()).await.is_ok(),
        Err(_) => false,
    };
    assert!(!worked, "galat CA wala client server par bharosa kar gaya");
}
