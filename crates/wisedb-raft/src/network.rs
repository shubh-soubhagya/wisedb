//! Raft network: nodes ke beech messages. Asli transport (gRPC) bahar se `Transport` trait ke zariye aata hai, taaki
//! ye crate gRPC par nirbhar na ho aur tests in-process channels se chal sakein.
//!
//! Wire: `kind` ("append" / "vote" / "pre_vote" / "snapshot") + JSON payload (bincode nahi: openraft ke types mein
//! `skip_serializing_if` jaise attributes non-self-describing formats ko tod dete hain; JSON surakshit aur debug
//! karne mein aasaan hai).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use openraft::errors::{RPCError, ReplicationClosed, StreamingError, Unreachable};
use openraft::network::v2::RaftNetworkV2;
use openraft::network::{RPCOption, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendResult, SnapshotResponse, VoteRequest, VoteResponse,
};
use openraft::raft::{AppendError, ConflictHint};
use openraft::type_config::alias::{LogIdOf, SnapshotMetaOf, SnapshotOf, VoteOf};
use openraft::{BasicNode, Raft};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::sm::StateMachine;
use crate::types::TypeConfig;

/// Boxed future (async trait ke bina `dyn` ke liye).
pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Doosre node tak bytes pahunchane wala. `Err` = node tak nahi pahunche / jawab nahi aaya.
pub trait Transport: Send + Sync + 'static {
    /// `addr` par `kind` ka RPC bhejo, jawab ke bytes lautao.
    fn call(
        &self,
        addr: String,
        kind: &'static str,
        payload: Vec<u8>,
    ) -> BoxFut<Result<Vec<u8>, String>>;
}

/// Network factory: har peer ke liye ek `Client`.
#[derive(Clone)]
pub struct Network {
    transport: Arc<dyn Transport>,
}

impl Network {
    /// `transport` ke upar.
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Self { transport }
    }
}

/// Ek peer se baat karne wala.
pub struct Client {
    addr: String,
    transport: Arc<dyn Transport>,
}

impl RaftNetworkFactory<TypeConfig> for Network {
    type Network = Client;

    async fn new_client(&mut self, _target: u64, node: &BasicNode) -> Client {
        Client {
            // Membership string `peer#client` ho sakti hai: Raft sirf peer port par baat karta hai.
            addr: crate::addr::peer_of(&node.addr).to_string(),
            transport: Arc::clone(&self.transport),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SnapshotRpc {
    vote: VoteOf<TypeConfig>,
    meta: SnapshotMetaOf<TypeConfig>,
    data: Vec<u8>,
}

// `AppendResult` serde nahi hai (uska error type), to apna wire roop.
#[derive(Serialize, Deserialize)]
enum AppendWire {
    Ok(Option<LogIdOf<TypeConfig>>),
    Conflict {
        log_id: LogIdOf<TypeConfig>,
        hint: Option<Vec<LogIdOf<TypeConfig>>>,
    },
    HigherVote(VoteOf<TypeConfig>),
}

impl From<AppendResult<TypeConfig>> for AppendWire {
    fn from(r: AppendResult<TypeConfig>) -> Self {
        match r {
            Ok(l) => AppendWire::Ok(l),
            Err(AppendError::Conflict { log_id, hint }) => AppendWire::Conflict {
                log_id,
                hint: hint.map(|h| h.log_ids),
            },
            Err(AppendError::HigherVote(v)) => AppendWire::HigherVote(v),
        }
    }
}

impl From<AppendWire> for AppendResult<TypeConfig> {
    fn from(w: AppendWire) -> Self {
        match w {
            AppendWire::Ok(l) => Ok(l),
            AppendWire::Conflict { log_id, hint } => Err(AppendError::Conflict {
                log_id,
                hint: hint.map(ConflictHint::new),
            }),
            AppendWire::HigherVote(v) => Err(AppendError::HigherVote(v)),
        }
    }
}

impl Client {
    // Request bhejo, jawab decode karo. Koi bhi dikkat = `Unreachable` (Raft backoff karke dobara koshish karta hai).
    async fn rpc<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        kind: &'static str,
        req: &Req,
    ) -> Result<Resp, Unreachable<TypeConfig>> {
        let payload = serde_json::to_vec(req).map_err(Unreachable::from_string)?;
        let bytes = self
            .transport
            .call(self.addr.clone(), kind, payload)
            .await
            .map_err(Unreachable::from_string)?;
        serde_json::from_slice(&bytes).map_err(Unreachable::from_string)
    }
}

impl RaftNetworkV2<TypeConfig> for Client {
    type SnapshotData = Vec<u8>;

    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<AppendResult<TypeConfig>, RPCError<TypeConfig>> {
        let w: AppendWire = self.rpc("append", &rpc).await?;
        Ok(w.into())
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<VoteResponse<TypeConfig>, RPCError<TypeConfig>> {
        Ok(self.rpc("vote", &rpc).await?)
    }

    async fn pre_vote(
        &mut self,
        rpc: VoteRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<VoteResponse<TypeConfig>, RPCError<TypeConfig>> {
        Ok(self.rpc("pre_vote", &rpc).await?)
    }

    async fn full_snapshot(
        &mut self,
        vote: VoteOf<TypeConfig>,
        snapshot: SnapshotOf<TypeConfig, Vec<u8>>,
        _cancel: impl Future<Output = ReplicationClosed> + openraft::OptionalSend + 'static,
        _option: RPCOption,
    ) -> Result<SnapshotResponse<TypeConfig>, StreamingError<TypeConfig>> {
        let rpc = SnapshotRpc {
            vote,
            meta: snapshot.meta,
            data: snapshot.snapshot,
        };
        Ok(self.rpc("snapshot", &rpc).await?)
    }
}

fn decode<T: DeserializeOwned>(payload: &[u8]) -> Result<T, String> {
    serde_json::from_slice(payload).map_err(|e| format!("bad rpc payload: {e}"))
}
fn encode<T: Serialize>(v: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(v).map_err(|e| e.to_string())
}

/// Aaya hua RPC apne Raft par chalao (server side). `Err` = Raft ne manaa kiya ya payload kharab.
pub async fn handle_rpc(
    raft: &Raft<TypeConfig, StateMachine>,
    kind: &str,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    match kind {
        "append" => {
            let r = raft
                .append_entries(decode(payload)?)
                .await
                .map_err(|e| e.to_string())?;
            encode(&AppendWire::from(r))
        }
        "vote" => {
            let r = raft
                .vote(decode(payload)?)
                .await
                .map_err(|e| e.to_string())?;
            encode(&r)
        }
        "pre_vote" => {
            let r = raft
                .pre_vote(decode(payload)?)
                .await
                .map_err(|e| e.to_string())?;
            encode(&r)
        }
        "snapshot" => {
            let s: SnapshotRpc = decode(payload)?;
            let snap = SnapshotOf::<TypeConfig, Vec<u8>> {
                meta: s.meta,
                snapshot: s.data,
            };
            let r = raft
                .install_full_snapshot(s.vote, snap)
                .await
                .map_err(|e| e.to_string())?;
            encode(&r)
        }
        other => Err(format!("anjaana rpc kind `{other}`")),
    }
}
