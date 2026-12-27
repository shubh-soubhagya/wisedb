//! Raft network: nodes ke beech messages. Asli transport (gRPC) bahar se `Transport` trait ke zariye aata hai, taaki
//! ye crate gRPC par nirbhar na ho aur tests in-process channels se chal sakein.
//!
//! Snapshot tukdon mein jaata hai (`snap_begin` / `snap_chunk` / `snap_end`, dekho snapshot.rs); jo peer ye nahi jaanta use
//! purana `snapshot` (poora JSON).
//!
//! Wire: `kind` ("append" / "vote" / "pre_vote" / "snapshot") + JSON payload (bincode nahi: openraft ke types mein
//! `skip_serializing_if` jaise attributes non-self-describing formats ko tod dete hain; JSON surakshit aur debug
//! karne mein aasaan hai).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use futures_util::future::Either;
use openraft::async_runtime::watch::WatchReceiver;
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
use wisedb_exec::Executor;

use crate::sm::StateMachine;
use crate::snapshot::{
    Begin, BeginReply, End, FileReader, Outgoing, SnapshotData, Snapshots, CHUNK_HEADER,
};
use crate::types::TypeConfig;

/// Boxed future (async trait ke bina `dyn` ke liye).
pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Doosre node tak bytes pahunchane wala. `Err` = node tak nahi pahunche / jawab nahi aaya.
pub trait Transport: Send + Sync + 'static {
    /// `addr` par `kind` ka RPC bhejo, jawab ke bytes lautao. [`is_bulk`] wale kinds bade hain: unhe alag connection par
    /// bhejo, warna heartbeats unke peeche line mein lagte hain.
    fn call(
        &self,
        addr: String,
        kind: &'static str,
        payload: Vec<u8>,
    ) -> BoxFut<Result<Vec<u8>, String>>;
}

/// Kya ye kind snapshot ka (bada, dheema) data le jaata hai?
pub fn is_bulk(kind: &str) -> bool {
    kind.starts_with("snap")
}

/// Network factory: har peer ke liye ek `Client`.
#[derive(Clone)]
pub struct Network {
    transport: Arc<dyn Transport>,
    snaps: Arc<Snapshots>,
}

impl Network {
    /// `transport` ke upar.
    pub fn new(transport: Arc<dyn Transport>, snaps: Arc<Snapshots>) -> Self {
        Self { transport, snaps }
    }
}

/// Ek peer se baat karne wala.
pub struct Client {
    peer: u64,
    addr: String,
    transport: Arc<dyn Transport>,
    snaps: Arc<Snapshots>,
}

impl RaftNetworkFactory<TypeConfig> for Network {
    type Network = Client;

    async fn new_client(&mut self, target: u64, node: &BasicNode) -> Client {
        Client {
            peer: target,
            snaps: Arc::clone(&self.snaps),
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

// `snapshot` kind ka purane binary jaisa jawab: unhe hi pata chalta hai ki peer naya format nahi jaanta.
const UNKNOWN_KIND: &str = "anjaana rpc kind";

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

impl Client {
    async fn call(&self, kind: &'static str, payload: Vec<u8>) -> Result<Vec<u8>, String> {
        self.transport.call(self.addr.clone(), kind, payload).await
    }

    // Poora snapshot bhejo. `Err` = is koshish mein nahi hua (peer band, crc, disk...): Raft backoff ke baad dobara, aur jo
    // files poori pahunch chuki wo dobara nahi jaati.
    async fn send_snapshot(
        &self,
        vote: VoteOf<TypeConfig>,
        o: &Arc<Outgoing>,
    ) -> Result<SnapshotResponse<TypeConfig>, String> {
        let source = Arc::clone(o);
        let files = blocking(move || {
            source
                .materialize()
                .map(<[_]>::to_vec)
                .map_err(|e| format!("snapshot ki files nahi bani: {e}"))
        })
        .await?;
        let begin = encode(&Begin::new(vote, o, &files))?;
        let reply: BeginReply = match self.call("snap_begin", begin).await {
            Ok(bytes) => decode(&bytes)?,
            Err(e) if e.contains(UNKNOWN_KIND) => return self.send_json(vote, o).await,
            Err(e) => return Err(e),
        };
        if let Some(done) = reply.done {
            self.snaps.sent(self.peer, o, 0);
            return Ok(done);
        }
        self.snaps.sending(self.peer, o);
        let mut position = 0;
        let chunk = self.snaps.chunk_size();
        for (n, file) in files.into_iter().enumerate() {
            let n = n as u32;
            if reply.have.contains(&n) {
                position += file.size;
                continue;
            }
            let mut reader =
                blocking(move || FileReader::open(&file).map_err(|e| e.to_string())).await?;
            loop {
                // Ek waqt mein RAM mein ek hi tukda; padhna async threads par nahi.
                let session = reply.session;
                let (next, back) = blocking(move || {
                    let next = reader.next(session, n, chunk).map_err(|e| e.to_string())?;
                    Ok((next, reader))
                })
                .await?;
                reader = back;
                let Some(message) = next else {
                    break;
                };
                position += (message.len() - CHUNK_HEADER) as u64;
                self.call("snap_chunk", message).await?;
                self.snaps.sent_chunk(self.peer, o, position);
            }
        }
        let end = encode(&End {
            session: reply.session,
        })?;
        let done = decode(&self.call("snap_end", end).await?)?;
        self.snaps.sent(self.peer, o, reply.have.len());
        Ok(done)
    }

    // Peer purana hai: poora data ek JSON mein (chhote database par hi).
    async fn send_json(
        &self,
        vote: VoteOf<TypeConfig>,
        o: &Arc<Outgoing>,
    ) -> Result<SnapshotResponse<TypeConfig>, String> {
        let source = Arc::clone(o);
        let data = blocking(move || source.to_json()).await?;
        let rpc = encode(&SnapshotRpc {
            vote,
            meta: o.meta().clone(),
            data,
        })?;
        let done = decode(&self.call("snapshot", rpc).await?)?;
        self.snaps.note_json();
        self.snaps.sent(self.peer, o, 0);
        Ok(done)
    }
}

impl RaftNetworkV2<TypeConfig> for Client {
    type SnapshotData = SnapshotData;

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
        snapshot: SnapshotOf<TypeConfig, SnapshotData>,
        cancel: impl Future<Output = ReplicationClosed> + openraft::OptionalSend + 'static,
        _option: RPCOption,
    ) -> Result<SnapshotResponse<TypeConfig>, StreamingError<TypeConfig>> {
        let SnapshotData::Outgoing(o) = snapshot.snapshot else {
            return Err(Unreachable::from_string("ye snapshot bhejne layak nahi").into());
        };
        let send = std::pin::pin!(self.send_snapshot(vote, &o));
        let cancel = std::pin::pin!(cancel);
        match futures_util::future::select(send, cancel).await {
            Either::Left((Ok(done), _)) => Ok(done),
            Either::Left((Err(why), _)) => {
                tracing::warn!(peer = self.peer, error = %why, "snapshot nahi pahuncha, dobara koshish hogi");
                Err(Unreachable::from_string(why).into())
            }
            // Raft ko ab ye peer / leadership nahi chahiye: adhoori koshish wahin chhodo.
            Either::Right((closed, _)) => Err(StreamingError::Closed(closed)),
        }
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
    exec: &Arc<Executor>,
    snaps: &Arc<Snapshots>,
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
            let snap = SnapshotOf::<TypeConfig, SnapshotData> {
                meta: s.meta,
                snapshot: SnapshotData::Json(s.data),
            };
            let r = raft
                .install_full_snapshot(s.vote, snap)
                .await
                .map_err(|e| e.to_string())?;
            encode(&r)
        }
        "snap_begin" => {
            let own = raft.metrics().borrow_watched().vote;
            let (exec, snaps, payload) = (Arc::clone(exec), Arc::clone(snaps), payload.to_vec());
            encode(&blocking(move || snaps.begin(&exec, own, &payload)).await?)
        }
        "snap_chunk" => {
            let (snaps, payload) = (Arc::clone(snaps), payload.to_vec());
            blocking(move || snaps.chunk(&payload)).await?;
            Ok(Vec::new())
        }
        "snap_end" => {
            let end: End = decode(payload)?;
            let (exec, snaps) = (Arc::clone(exec), Arc::clone(snaps));
            let (vote, snap) = blocking(move || snaps.finish(&exec, end.session)).await?;
            let r = raft
                .install_full_snapshot(vote, snap)
                .await
                .map_err(|e| e.to_string())?;
            encode(&r)
        }
        other => Err(format!("{UNKNOWN_KIND} `{other}`")),
    }
}
