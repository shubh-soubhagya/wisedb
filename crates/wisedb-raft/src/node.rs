//! `RaftNode`: ek cluster ka ek member. Raft + log store + state machine ko jodta hai.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use openraft::async_runtime::watch::WatchReceiver;
use openraft::errors::{ClientWriteError, LinearizableReadError, RaftError};
use openraft::{BasicNode, Config, Raft, SnapshotPolicy};
use wisedb_exec::Executor;
use wisedb_lang::Op;

use crate::network::{handle_rpc, Network, Transport};
use crate::sm::StateMachine;
use crate::store::LogStore;
use crate::types::{Command, CommandResult, TypeConfig};

/// Node ke timing / snapshot options (milliseconds).
#[derive(Clone, Debug)]
pub struct NodeOptions {
    /// Election timeout ka minimum.
    pub election_min_ms: u64,
    /// Election timeout ka maximum.
    pub election_max_ms: u64,
    /// Leader heartbeat ka antar.
    pub heartbeat_ms: u64,
    /// Itni nayi entries ke baad snapshot banao (aur purana log purge ho sakta hai).
    pub snapshot_every: u64,
    /// Snapshot ke baad bhi itni purani entries log mein rakho (peeche rahe follower ko log se hi mil jaaye).
    pub keep_after_snapshot: u64,
}

impl Default for NodeOptions {
    fn default() -> Self {
        Self {
            election_min_ms: 600,
            election_max_ms: 1200,
            heartbeat_ms: 150,
            snapshot_every: 5000,
            keep_after_snapshot: 1000,
        }
    }
}

/// `propose` ki galtiyan.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProposeError {
    /// Ye node leader nahi. Jaanta ho to leader ka id aur address (client wahan dobara bheje).
    #[error("ye node leader nahi hai (leader: {leader_id:?} @ {leader_addr:?})")]
    NotLeader {
        /// Leader ka id.
        leader_id: Option<u64>,
        /// Leader ka address.
        leader_addr: Option<String>,
    },
    /// Raft ya storage ki dikkat.
    #[error("raft error: {0}")]
    Raft(String),
}

/// Cluster ka member.
pub struct RaftNode {
    id: u64,
    raft: Raft<TypeConfig, StateMachine>,
}

impl RaftNode {
    /// Node shuru karo: `dir/raft` mein log, `exec` ke database par state machine.
    pub async fn start(
        id: u64,
        dir: &Path,
        exec: Arc<Executor>,
        transport: Arc<dyn Transport>,
        opts: NodeOptions,
    ) -> Result<Arc<Self>, String> {
        let config = Config {
            cluster_name: "wisedb".into(),
            election_timeout_min: opts.election_min_ms,
            election_timeout_max: opts.election_max_ms,
            heartbeat_interval: opts.heartbeat_ms,
            snapshot_policy: SnapshotPolicy::LogsSinceLast(opts.snapshot_every),
            max_in_snapshot_log_to_keep: opts.keep_after_snapshot,
            ..Default::default()
        }
        .validate()
        .map_err(|e| e.to_string())?;
        let log = LogStore::open(dir.join("raft")).map_err(|e| e.to_string())?;
        let raft = Raft::new(
            id,
            Arc::new(config),
            Network::new(transport),
            log,
            StateMachine::new(exec),
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(Arc::new(Self { id, raft }))
    }

    /// Is node ka id.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Neeche ka `Raft` handle (metrics wagairah ke liye).
    pub fn raft(&self) -> &Raft<TypeConfig, StateMachine> {
        &self.raft
    }

    /// Naya cluster banao: `members` = id -> address. Sirf ek node par, ek baar (dobara karna harmless nahi: error).
    pub async fn initialize(&self, members: BTreeMap<u64, String>) -> Result<(), String> {
        let m: BTreeMap<u64, BasicNode> = members
            .into_iter()
            .map(|(id, addr)| (id, BasicNode::new(addr)))
            .collect();
        self.raft.initialize(m).await.map_err(|e| e.to_string())
    }

    /// Kya cluster pehle se initialize hai?
    pub async fn is_initialized(&self) -> Result<bool, String> {
        self.raft.is_initialized().await.map_err(|e| e.to_string())
    }

    /// Agar Raft core ruk gaya hai (storage error ya panic: fail-stop, ya band ho chuka) to uski wajah, warna `None`.
    ///
    /// Kyun: apply mein disk error par openraft ruk jaata hai, par PROCESS chalta rehta hai. Bina is check ke server request
    /// leta rehta, EVENTUAL reads hamesha ke liye purana data dete, aur koi supervisor (systemd/Docker) use restart nahi
    /// karta kyunki process zinda hai. Isse server fail-stop par poora band ho sakta hai.
    pub fn fatal_error(&self) -> Option<String> {
        let m = self.raft.metrics().borrow_watched().clone();
        m.running_state.err().map(|e| e.to_string())
    }

    /// Raft core chal raha hai (fatal/band nahi)?
    pub fn is_healthy(&self) -> bool {
        self.fatal_error().is_none()
    }

    /// Jo leader is node ko abhi maloom hai: (id, address).
    pub fn leader(&self) -> Option<(u64, String)> {
        let m = self.raft.metrics().borrow_watched().clone();
        let id = m.current_leader?;
        let addr = m.membership_config.membership().get_node(&id)?.addr.clone();
        Some((id, addr))
    }

    /// Kya ye node abhi leader hai?
    pub fn is_leader(&self) -> bool {
        self.raft.metrics().borrow_watched().current_leader == Some(self.id)
    }

    /// `ops` ko ek atomic Command ki tarah replicate karo; majority commit + apply ke baad nateeja.
    /// Leader na ho to `NotLeader` (client leader ke paas dobara bheje).
    pub async fn propose(&self, ops: Vec<Op>) -> Result<CommandResult, ProposeError> {
        match self.raft.client_write(Command { ops }).await {
            Ok(resp) => Ok(resp.data),
            Err(RaftError::APIError(
                ClientWriteError::ForwardToLeader(f) | ClientWriteError::LogEntryDiscarded(f),
            )) => Err(ProposeError::NotLeader {
                leader_id: f.leader_id,
                leader_addr: f.leader_node.map(|n| n.addr),
            }),
            Err(e) => Err(ProposeError::Raft(e.to_string())),
        }
    }

    /// **Linearizable read barrier** (STRONG reads ke liye). Leader majority se (ReadIndex) confirm karta hai ki wo
    /// abhi bhi leader hai, aur apna state machine `read_log_id` tak apply hone tak rukta hai. Iske BAAD ki local
    /// read woh har write dekhegi jo is call se pehle acknowledge ho chuka tha.
    /// WHY: sirf `is_leader()` kaafi nahi, partition mein phasa purana leader khud ko leader maanta rahta hai.
    /// Leader nahi / quorum nahi mila to `Err`.
    pub async fn read_barrier(&self) -> Result<(), ProposeError> {
        match self
            .raft
            .ensure_linearizable(openraft::ReadPolicy::ReadIndex)
            .await
        {
            Ok(_) => Ok(()),
            Err(RaftError::APIError(LinearizableReadError::ForwardToLeader(f))) => {
                Err(ProposeError::NotLeader {
                    leader_id: f.leader_id,
                    leader_addr: f.leader_node.map(|n| n.addr),
                })
            }
            Err(e) => Err(ProposeError::Raft(e.to_string())),
        }
    }

    /// Doosre node se aaya RPC (server side).
    pub async fn handle_rpc(&self, kind: &str, payload: &[u8]) -> Result<Vec<u8>, String> {
        handle_rpc(&self.raft, kind, payload).await
    }

    /// Band karo.
    pub async fn shutdown(&self) -> Result<(), String> {
        self.raft.shutdown().await.map_err(|e| e.to_string())
    }
}
