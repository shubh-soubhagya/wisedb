//! `RaftNode`: ek cluster ka ek member. Raft + log store + state machine ko jodta hai.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use openraft::async_runtime::watch::WatchReceiver;
use openraft::errors::{ClientWriteError, LinearizableReadError, RaftError};
use openraft::impls::ChangeMembers;
use openraft::{BasicNode, Config, Raft, SnapshotPolicy};
use tokio::sync::mpsc;
use wisedb_exec::Executor;
use wisedb_lang::Op;
use wisedb_storage::Db;

use crate::network::{handle_rpc, Network, Transport};
use crate::sm::StateMachine;
use crate::snapshot::{SnapshotStats, Snapshots};
use crate::store::{LogStats, LogStore};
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
    /// State machine ek `apply` batch mein adhiktam kitni entries (ek sync). 1 = har entry alag.
    pub apply_batch: usize,
    /// Snapshot ka ek tukda itne bytes ka (1 se 4 MiB tak; default 1 MiB). Bhejne aur lene wale dono RAM mein ek hi tukda
    /// rakhte hain.
    pub snapshot_chunk: usize,
    /// Itni der (ms) koi pragati na ho to aadha snapshot chhoda hua maana jaata hai: files hat jaati hain, aur leader us
    /// peer ke liye log rokna band karta hai. Default 60 s.
    pub snapshot_idle_ms: u64,
}

impl NodeOptions {
    /// In options wala snapshot hisaab, `exec` ke database folder mein.
    pub(crate) fn snapshots(&self, exec: &Executor) -> Arc<Snapshots> {
        Snapshots::new(
            exec.db().manager().engine().inner().dir(),
            self.snapshot_chunk,
            Duration::from_millis(self.snapshot_idle_ms),
            self.keep_after_snapshot,
        )
    }
}

impl Default for NodeOptions {
    fn default() -> Self {
        Self {
            election_min_ms: 600,
            election_max_ms: 1200,
            heartbeat_ms: 150,
            snapshot_every: 5000,
            keep_after_snapshot: 1000,
            apply_batch: crate::sm::DEFAULT_APPLY_BATCH,
            snapshot_chunk: 1 << 20,
            snapshot_idle_ms: 60_000,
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
    /// Entry is node ke log mein ja chuki thi, phir leader badla aur wo yahan se hata di gayi: commit hui ya nahi, **pata
    /// nahi** (doosra leader use commit kar chuka ho sakta hai). Bina jaanche dobara bhejna = write do baar.
    #[error("leader badal gaya, write ka nateeja anjaan hai (commit ho sakta hai): {0}")]
    Unknown(String),
}

/// Ek node ka haal (`RaftNode::status`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeStatus {
    /// Raft id.
    pub id: u64,
    /// Peer address.
    pub addr: String,
    /// "leader" / "voter" / "learner".
    pub role: String,
    /// Leader ke hisaab se is node par pakka hua last log index.
    pub matched: Option<u64>,
    /// Leader ka last log - matched.
    pub lag: Option<u64>,
    /// Is node ka apna last applied index (sirf apne row mein, baaki `None`).
    pub applied: Option<u64>,
}

/// Cluster ka member.
pub struct RaftNode {
    // Apply batch ginti (state machine ke saath saanjha).
    apply_stats: Arc<crate::sm::ApplyStats>,
    // Raft log: group commit ki ginti, aur fsync ginti ke liye engine ka **weak** handle (pakka handle rakhte to
    // `shutdown` khud hi ke intezaar mein atak jaata).
    log_stats: Arc<LogStats>,
    log_db: Weak<Db>,
    // Ek waqt par ek membership badlaav (do admin ek saath chalayein to doosra intezaar kare).
    membership_lock: tokio::sync::Mutex<()>,
    id: u64,
    // State machine wala hi executor: propose par iski ghadi padhte hain.
    exec: Arc<Executor>,
    raft: Raft<TypeConfig, StateMachine>,
    snaps: Arc<Snapshots>,
    // State machine aur log store ki har copy ke paas iska sender hai: `recv` tab lautta hai jab saari copies ja chuki.
    released: tokio::sync::Mutex<mpsc::Receiver<()>>,
}

// `shutdown` itni der tak state machine / log store ke chhootne ka intezaar karta hai.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(30);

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
            // Pre-vote (openraft mein default band): jis node ko kuch der heartbeat na mile wo pehle poochhta hai ki vote
            // milega bhi. Bina iske wo term badha leta hai aur agle heartbeat par achha-bhala leader gaddi chhod deta hai.
            enable_pre_vote: Some(true),
            snapshot_policy: SnapshotPolicy::LogsSinceLast(opts.snapshot_every),
            max_in_snapshot_log_to_keep: opts.keep_after_snapshot,
            ..Default::default()
        }
        .validate()
        .map_err(|e| e.to_string())?;
        let (alive, released) = mpsc::channel::<()>(1);
        let log = LogStore::open(dir.join("raft"))
            .map_err(|e| e.to_string())?
            .tracked(alive.clone());
        let snaps = opts.snapshots(&exec);
        let sm =
            StateMachine::with_snapshots(Arc::clone(&exec), opts.apply_batch, Arc::clone(&snaps))
                .tracked(alive);
        let apply_stats = sm.stats();
        let network = Network::new(transport, Arc::clone(&snaps));
        let log_stats = log.stats();
        let log_db = log.weak_db();
        let raft = Raft::new(id, Arc::new(config), network, log, sm)
            .await
            .map_err(|e| e.to_string())?;
        // Peers ki pragati: catch up karte peer ke liye log rokna isi se tay hota hai.
        let metrics = raft.metrics();
        snaps.watch(move || {
            let m = metrics.borrow_watched();
            let peers = m.replication.iter().flatten();
            (
                m.last_applied.as_ref().map_or(0, |l| l.index),
                peers
                    .map(|(id, at)| (*id, at.as_ref().map(|l| l.index)))
                    .collect(),
            )
        });
        snaps.spawn_reaper();
        Ok(Arc::new(Self {
            apply_stats,
            log_stats,
            log_db,
            membership_lock: tokio::sync::Mutex::new(()),
            id,
            exec,
            raft,
            snaps,
            released: tokio::sync::Mutex::new(released),
        }))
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
        // Leader ki ghadi entry ke saath jaati hai (follower par propose fail hi hota hai).
        let now = self.exec.db().manager().engine().now();
        match self.raft.client_write(Command { ops, now }).await {
            Ok(resp) => Ok(resp.data),
            // Log mein jaane se **pehle** mana: pakka nahi laga, client leader ke paas dobara bhej sakta hai.
            Err(RaftError::APIError(ClientWriteError::ForwardToLeader(f))) => {
                Err(ProposeError::NotLeader {
                    leader_id: f.leader_id,
                    leader_addr: f.leader_node.map(|n| n.addr),
                })
            }
            // Log mein ja chuki thi: `NotLeader` kehna galat hota (client dobara bhejta aur write do baar lag sakta).
            Err(RaftError::APIError(e @ ClientWriteError::LogEntryDiscarded(_))) => {
                Err(ProposeError::Unknown(e.to_string()))
            }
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

    /// `(batches, entries)`: state machine ne ab tak kitne apply batch chalaye aur kul kitni entries apply kin.
    pub fn apply_stats(&self) -> (u64, u64) {
        self.apply_stats.snapshot()
    }

    /// `(entries, append calls, fsyncs)`: Raft log ka group commit. `entries / fsyncs` = proposals per fsync (fsyncs mein
    /// vote / purge wale bhi gine jaate hain).
    pub fn log_stats(&self) -> (u64, u64, u64) {
        let (entries, appends) = self.log_stats.snapshot();
        let syncs = self
            .log_db
            .upgrade()
            .map_or(0, |db| db.metrics().group_syncs);
        (entries, appends, syncs)
    }

    /// Snapshot bhejne / lene ki ginti (is process mein ab tak).
    pub fn snapshot_stats(&self) -> SnapshotStats {
        self.snaps.stats()
    }

    /// Cluster ke har node ka haal (leader se hi poora sahi: replication progress sirf leader jaanta hai).
    /// Har node: id, address, role, `matched` (leader ne us node par kitna log bhej kar pakka kiya), `lag` (leader ka
    /// last log - matched), aur `applied` (sirf is node ka apna `last_applied`; doosron ka applied hum nahi jaante).
    pub fn status(&self) -> Vec<NodeStatus> {
        let m = self.raft.metrics().borrow_watched().clone();
        let membership = m.membership_config.membership().clone();
        let voters: BTreeSet<u64> = membership.voter_ids().collect();
        let leader_last = m.last_log_index;
        let mut out = Vec::new();
        for (id, node) in membership.nodes() {
            let role = if m.current_leader == Some(*id) {
                "leader"
            } else if voters.contains(id) {
                "voter"
            } else {
                "learner"
            };
            // Leader ke paas har peer ki progress hai; apna khud ka last log hi uska matched hai.
            let matched = if *id == self.id {
                m.last_log_index
            } else {
                m.replication
                    .as_ref()
                    .and_then(|r| r.get(id))
                    .and_then(|l| l.as_ref())
                    .map(|l| l.index)
            };
            let lag = match (leader_last, matched) {
                (Some(l), Some(x)) => Some(l.saturating_sub(x)),
                _ => None,
            };
            let applied = if *id == self.id {
                m.last_applied.as_ref().map(|l| l.index)
            } else {
                None
            };
            out.push(NodeStatus {
                id: *id,
                addr: node.addr.clone(),
                role: role.to_string(),
                matched,
                lag,
                applied,
            });
        }
        out
    }

    /// Naya node learner ki tarah jodo aur uske catch-up ka intezaar karo (`blocking = true`). Sirf leader par.
    /// Ek waqt par ek hi membership badlaav: `membership_lock` doosra badlaav tab tak rokta hai.
    pub async fn add_learner(&self, id: u64, addr: String) -> Result<(), ProposeError> {
        let _one_at_a_time = self.membership_lock.lock().await;
        self.raft
            .add_learner(id, BasicNode::new(addr), true)
            .await
            .map(|_| ())
            .map_err(Self::admin_err)
    }

    /// Voters ki poori nayi list lagao (REPLACE: jo list mein nahi wo voter nahi rehta). `retain = false`: jo list mein nahi,
    /// wo poori tarah nikal jaate hain (learner bhi nahi rehte). Sirf leader par; ek waqt par ek badlaav.
    pub async fn change_membership(&self, voters: BTreeSet<u64>) -> Result<(), ProposeError> {
        let _one_at_a_time = self.membership_lock.lock().await;
        self.raft
            .change_membership(voters, false)
            .await
            .map(|_| ())
            .map_err(Self::admin_err)
    }

    /// In nodes ko voters mein **jodo** (incremental: leader maujooda voters ke saath khud milata hai). Poori list bhej kar
    /// badalne se do ek-saath badlaav ek dusre ko mita dete the (lost update); isliye join/add isi se.
    pub async fn add_voters(&self, ids: BTreeSet<u64>) -> Result<(), ProposeError> {
        let _one_at_a_time = self.membership_lock.lock().await;
        self.raft
            .change_membership(ChangeMembers::AddVoterIds(ids), false)
            .await
            .map(|_| ())
            .map_err(Self::admin_err)
    }

    /// Node ko cluster se hatao (incremental `RemoveVoters`, `retain = false`: learner bhi nahi rehta). Aakhri voter ko
    /// hatana mana (cluster khatam ho jaata), aur jo voter hi nahi use bhi.
    pub async fn remove_node(&self, id: u64) -> Result<(), ProposeError> {
        let voters = self.voters();
        if !voters.contains(&id) {
            return Err(ProposeError::Raft(format!("node {id} voter nahi hai")));
        }
        if voters.len() == 1 {
            return Err(ProposeError::Raft(
                "aakhri voter nahi hataya ja sakta".into(),
            ));
        }
        let _one_at_a_time = self.membership_lock.lock().await;
        self.raft
            .change_membership(ChangeMembers::RemoveVoters(BTreeSet::from([id])), false)
            .await
            .map(|_| ())
            .map_err(Self::admin_err)
    }

    /// Maujooda voters ki list (membership badalne se pehle dekhne ke liye).
    pub fn voters(&self) -> BTreeSet<u64> {
        let m = self.raft.metrics().borrow_watched().clone();
        m.membership_config.membership().voter_ids().collect()
    }

    // openraft ka admin error -> `ProposeError` (leader nahi to redirect jaankari). Membership badlaav dobara bhejna
    // nuksaan nahi karta (learner / voter pehle se ho to wahi rehta hai), isliye yahan `LogEntryDiscarded` bhi redirect.
    fn admin_err(e: RaftError<TypeConfig, ClientWriteError<TypeConfig>>) -> ProposeError {
        match e {
            RaftError::APIError(
                ClientWriteError::ForwardToLeader(f) | ClientWriteError::LogEntryDiscarded(f),
            ) => ProposeError::NotLeader {
                leader_id: f.leader_id,
                leader_addr: f.leader_node.map(|n| n.addr),
            },
            other => ProposeError::Raft(other.to_string()),
        }
    }

    /// Doosre node se aaya RPC (server side).
    pub async fn handle_rpc(&self, kind: &str, payload: &[u8]) -> Result<Vec<u8>, String> {
        handle_rpc(&self.raft, &self.exec, &self.snaps, kind, payload).await
    }

    /// Band karo. Lautne tak state machine (yaani `exec` ki is node wali har copy) aur log store chhoot chuke hote hain,
    /// isliye apne `exec` / `RaftNode` handles drop karke wahi directory dobara kholi ja sakti hai.
    ///
    /// Kyun intezaar: openraft ka `shutdown` sirf core task ko join karta hai; state machine worker aur replication tasks
    /// uske baad bhi thodi der database pakde reh sakte hain.
    pub async fn shutdown(&self) -> Result<(), String> {
        self.raft.shutdown().await.map_err(|e| e.to_string())?;
        let mut released = self.released.lock().await;
        // Koi bhejta nahi: `recv` `None` tabhi deta hai jab saare senders drop ho gaye.
        tokio::time::timeout(RELEASE_TIMEOUT, released.recv())
            .await
            .map(|_| ())
            .map_err(|_| "shutdown: raft tasks ne database nahi chhoda".to_string())
    }
}
