//! Raft messages ko gRPC (`Raft` RPC) se bhejne wala `Transport`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tonic::transport::{Channel, Endpoint};
use wisedb_raft::network::is_bulk;
use wisedb_raft::{BoxFut, Transport};

use crate::pb::wise_db_peer_client::WiseDbPeerClient;
use crate::pb::RaftMessage;

/// Snapshot ke ek RPC ka adhiktam waqt: aakhri `snap_end` mein lene wala poora checkpoint kholta aur lagata hai.
const BULK_TIMEOUT: Duration = Duration::from_secs(300);
/// Baaki RPC ka.
const RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Har peer ke liye do (lazy) gRPC channels: ek Raft/admin ka, ek snapshot ka. Alag TCP connection isliye ki snapshot ka
/// data ek hi connection par heartbeats ke aage line mein lag kar election kara sakta tha. TLS aur token dono par wahi.
#[derive(Default)]
pub struct GrpcTransport {
    clients: Mutex<HashMap<(String, bool), WiseDbPeerClient<Channel>>>,
    // Cluster ka shared token: har Raft RPC par lagta hai (peer ke interceptor ko chahiye).
    token: Option<std::sync::Arc<str>>,
    // `Some` = peers `https://` hain aur server cert is CA se verify hoga.
    tls: Option<tonic::transport::ClientTlsConfig>,
}

impl GrpcTransport {
    /// Naya, bina token ke (auth band cluster).
    pub fn new() -> Self {
        Self::default()
    }

    /// Token ke saath: har RPC par `authorization: Bearer ...`.
    pub fn with_token(token: Option<std::sync::Arc<str>>) -> Self {
        Self {
            token,
            ..Self::default()
        }
    }

    /// Token aur TLS dono ke saath (peer addresses `https://...` hone chahiye).
    pub fn with_security(
        token: Option<std::sync::Arc<str>>,
        tls: Option<tonic::transport::ClientTlsConfig>,
    ) -> Self {
        Self {
            token,
            tls,
            ..Self::default()
        }
    }

    /// Request par is transport ka token lagao (mTLS ho to token hota hi nahi, kuch nahi lagta).
    pub fn attach<T>(&self, req: &mut tonic::Request<T>) -> Result<(), String> {
        crate::auth::attach(req, self.token.as_deref())
    }

    /// Peer port ka client (har address ke liye ek lazy channel, cache mein). Raft aur admin dono isi se.
    pub fn peer_client(&self, addr: &str) -> Result<WiseDbPeerClient<Channel>, String> {
        self.client(addr, false)
    }

    // `bulk` = snapshot wala alag connection.
    fn client(&self, addr: &str, bulk: bool) -> Result<WiseDbPeerClient<Channel>, String> {
        let mut map = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        let key = (addr.to_string(), bulk);
        if let Some(c) = map.get(&key) {
            return Ok(c.clone());
        }
        // Lazy: abhi connect nahi, pehle RPC par; peer band ho to har call alag fail hoti hai (Raft backoff karta hai).
        let mut endpoint = Endpoint::from_shared(addr.to_string()).map_err(|e| e.to_string())?;
        if let Some(tls) = &self.tls {
            endpoint = endpoint
                .tls_config(tls.clone())
                .map_err(|e| e.to_string())?;
        }
        let channel = endpoint
            .connect_timeout(Duration::from_secs(2))
            .timeout(if bulk { BULK_TIMEOUT } else { RPC_TIMEOUT })
            // Mare hue peer connection ko pakadne ke liye: TCP aur HTTP/2 keepalive (idle mein bhi), 10 s mein jawab nahi to band.
            .tcp_keepalive(Some(Duration::from_secs(60)))
            .http2_keep_alive_interval(Duration::from_secs(30))
            .keep_alive_timeout(Duration::from_secs(10))
            .keep_alive_while_idle(true)
            .connect_lazy();
        let c = WiseDbPeerClient::new(channel)
            .max_decoding_message_size(256 << 20)
            .max_encoding_message_size(256 << 20);
        map.insert(key, c.clone());
        Ok(c)
    }
}

impl Transport for GrpcTransport {
    fn call(
        &self,
        addr: String,
        kind: &'static str,
        payload: Vec<u8>,
    ) -> BoxFut<Result<Vec<u8>, String>> {
        let client = self.client(&addr, is_bulk(kind));
        let token = self.token.clone();
        Box::pin(async move {
            let mut client = client?;
            let mut req = tonic::Request::new(RaftMessage {
                kind: kind.to_string(),
                payload,
                error: String::new(),
            });
            crate::auth::attach(&mut req, token.as_deref())?;
            let resp = client
                .raft(req)
                .await
                .map_err(|e| format!("{addr}: {}", e.message()))?
                .into_inner();
            if resp.error.is_empty() {
                Ok(resp.payload)
            } else {
                Err(resp.error)
            }
        })
    }
}
