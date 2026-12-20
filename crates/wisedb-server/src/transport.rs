//! Raft messages ko gRPC (`Raft` RPC) se bhejne wala `Transport`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tonic::transport::{Channel, Endpoint};
use wisedb_raft::{BoxFut, Transport};

use crate::pb::wise_db_client::WiseDbClient;
use crate::pb::RaftMessage;

/// Har peer ke liye ek (lazy) gRPC channel.
#[derive(Default)]
pub struct GrpcTransport {
    clients: Mutex<HashMap<String, WiseDbClient<Channel>>>,
}

impl GrpcTransport {
    /// Naya, khaali.
    pub fn new() -> Self {
        Self::default()
    }

    fn client(&self, addr: &str) -> Result<WiseDbClient<Channel>, String> {
        let mut map = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = map.get(addr) {
            return Ok(c.clone());
        }
        // Lazy: abhi connect nahi, pehle RPC par; peer band ho to har call alag fail hoti hai (Raft backoff karta hai).
        let channel = Endpoint::from_shared(addr.to_string())
            .map_err(|e| e.to_string())?
            .connect_timeout(Duration::from_secs(2))
            // Snapshot jaise bade payload ke liye bhi kaafi.
            .timeout(Duration::from_secs(30))
            .connect_lazy();
        let c = WiseDbClient::new(channel)
            .max_decoding_message_size(256 << 20)
            .max_encoding_message_size(256 << 20);
        map.insert(addr.to_string(), c.clone());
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
        let client = self.client(&addr);
        Box::pin(async move {
            let mut client = client?;
            let resp = client
                .raft(RaftMessage {
                    kind: kind.to_string(),
                    payload,
                    error: String::new(),
                })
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
