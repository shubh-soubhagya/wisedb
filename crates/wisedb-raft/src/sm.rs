//! State machine: Raft ki committed entries ko `Executor` par chalata hai.
//!
//! "Ye entry apply ho chuki" ka marker (`applied` meta key) **usi transaction mein** likha jaata hai jisme entry ka
//! asar hota hai (`Executor::execute_atomic`). Isse crash ke baad na entry do baar chalti hai, na adhi: ya dono
//! hue, ya koi nahi.

use std::io;
use std::sync::Arc;

use futures_util::{FutureExt, StreamExt};
use openraft::storage::{RaftSnapshotBuilder, RaftStateMachine};
use openraft::type_config::alias::{LogIdOf, SnapshotMetaOf, SnapshotOf, StoredMembershipOf};
use openraft::{EntryPayload, OptionalSend, SnapshotMeta, StoredMembership};
use serde::{Deserialize, Serialize};
use wisedb_exec::Executor;

use crate::types::{CommandResult, TypeConfig};

/// Marker ki meta key ka naam.
const APPLIED: &[u8] = b"raft.applied";

fn io_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

// Marker ka content: kaun si entry tak apply hua aur tab ka membership.
#[derive(Serialize, Deserialize)]
struct Applied {
    log_id: Option<LogIdOf<TypeConfig>>,
    membership: StoredMembershipOf<TypeConfig>,
}

// Snapshot ka data: poora model data + marker.
#[derive(Serialize, Deserialize)]
struct SnapshotData {
    entries: Vec<(Vec<u8>, Vec<u8>)>,
}

fn marker(a: &Applied) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
    Ok(vec![(
        APPLIED.to_vec(),
        serde_json::to_vec(a).map_err(io_err)?,
    )])
}

/// Ek `apply` call mein adhiktam kitni entries ek batch mein (ek sync) chalein.
pub const DEFAULT_APPLY_BATCH: usize = 256;

/// Replicated state machine.
#[derive(Clone)]
pub struct StateMachine {
    exec: Arc<Executor>,
    // Ek batch mein adhiktam entries.
    max_batch: usize,
    // (batches, entries): kitne `apply` batch chale aur unmein kul kitni entries (monitoring/tests).
    stats: Arc<ApplyStats>,
}

/// State machine ke apply batches ki ginti.
#[derive(Debug, Default)]
pub struct ApplyStats {
    batches: std::sync::atomic::AtomicU64,
    entries: std::sync::atomic::AtomicU64,
}

impl ApplyStats {
    /// `(batches, entries)`: kitne batch chale aur kul kitni entries apply hui.
    pub fn snapshot(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.batches.load(Relaxed), self.entries.load(Relaxed))
    }
}

impl StateMachine {
    /// `exec` ke database par (batch = `DEFAULT_APPLY_BATCH`).
    pub fn new(exec: Arc<Executor>) -> Self {
        Self::with_batch(exec, DEFAULT_APPLY_BATCH)
    }

    /// `new`, par batch ka size alag (kam se kam 1; 1 = purana "har entry alag" bartaav).
    pub fn with_batch(exec: Arc<Executor>, max_batch: usize) -> Self {
        Self {
            exec,
            max_batch: max_batch.max(1),
            stats: Arc::default(),
        }
    }

    /// Apply batches ki ginti ka handle.
    pub fn stats(&self) -> Arc<ApplyStats> {
        Arc::clone(&self.stats)
    }

    // Ek entry apply: command ho to `execute_atomic` (data + marker ek txn), warna sirf marker. Logical error par kuch
    // nahi likha jaata, marker alag likhte hain (entry "apply" maani jaati hai); node-local error par `Err` (fail-stop).
    fn apply_one(
        exec: &Executor,
        applied: &Applied,
        cmd: Option<crate::types::Command>,
    ) -> io::Result<CommandResult> {
        let meta = marker(applied)?;
        match cmd {
            // Entry ka koi asar nahi (blank/membership): bas marker.
            None => {
                exec.write_meta(&meta).map_err(io_err)?;
                Ok(CommandResult {
                    results: vec![],
                    error: None,
                    kind: None,
                })
            }
            Some(cmd) => match exec.execute_atomic(cmd.ops, &meta) {
                Ok(results) => Ok(CommandResult {
                    results,
                    error: None,
                    kind: None,
                }),
                // Op fail hua: kuch nahi likha, par entry "apply" maani jaati hai (sab nodes par wahi galti).
                // Marker alag likho. Ye bhi fail ho to asli IO error: Raft ko batao.
                Err(e) => {
                    // Disk/IO/node-local error command ki galti nahi: "fail" maan kar aage badhne se ye node
                    // write chhod deta aur replicas alag ho jaate. Raft ko Err do: node ruk jaaye (fail-stop),
                    // restart par wahi entry dobara apply hogi (marker aage nahi badha).
                    if e.is_node_local() {
                        return Err(io_err(e));
                    }
                    exec.write_meta(&meta).map_err(io_err)?;
                    Ok(CommandResult {
                        results: vec![],
                        error: Some(e.to_string()),
                        kind: Some(e.kind()),
                    })
                }
            },
        }
    }

    // Storage se applied marker; na ho to (None, khaali membership).
    fn read_applied(exec: &Executor) -> io::Result<Applied> {
        let txn = exec.db().begin();
        match txn.meta_get(APPLIED).map_err(io_err)? {
            Some(b) => serde_json::from_slice(&b).map_err(io_err),
            None => Ok(Applied {
                log_id: None,
                membership: StoredMembership::default(),
            }),
        }
    }

    // Snapshot banao (data + marker ek hi storage-snapshot se).
    fn build(exec: &Executor) -> io::Result<SnapshotOf<TypeConfig, Vec<u8>>> {
        let (entries, meta) = exec.db().dump_data(APPLIED).map_err(io_err)?;
        let applied: Applied = match meta {
            Some(b) => serde_json::from_slice(&b).map_err(io_err)?,
            None => Applied {
                log_id: None,
                membership: StoredMembership::default(),
            },
        };
        let data = serde_json::to_vec(&SnapshotData { entries }).map_err(io_err)?;
        Ok(SnapshotOf::<TypeConfig, Vec<u8>> {
            meta: SnapshotMeta {
                last_log_id: applied.log_id,
                last_membership: applied.membership,
            },
            snapshot: data,
        })
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(io_err)?
}

impl RaftSnapshotBuilder<TypeConfig> for StateMachine {
    type SnapshotData = Vec<u8>;

    async fn build_snapshot(&mut self) -> Result<SnapshotOf<TypeConfig, Vec<u8>>, io::Error> {
        let exec = Arc::clone(&self.exec);
        blocking(move || Self::build(&exec)).await
    }
}

impl RaftStateMachine<TypeConfig> for StateMachine {
    type SnapshotData = Vec<u8>;
    type SnapshotBuilder = StateMachine;

    async fn applied_state(
        &mut self,
    ) -> Result<(Option<LogIdOf<TypeConfig>>, StoredMembershipOf<TypeConfig>), io::Error> {
        let exec = Arc::clone(&self.exec);
        let a = blocking(move || Self::read_applied(&exec)).await?;
        Ok((a.log_id, a.membership))
    }

    async fn apply<Strm>(&mut self, mut entries: Strm) -> Result<(), io::Error>
    where
        Strm: futures_util::Stream<
                Item = Result<openraft::storage::EntryResponder<TypeConfig>, io::Error>,
            > + Unpin
            + OptionalSend,
    {
        // Membership alag se yaad rakhna padta hai: marker mein har entry ke saath "abhi ka membership" jaata hai.
        let exec0 = Arc::clone(&self.exec);
        let mut membership = blocking(move || Self::read_applied(&exec0))
            .await?
            .membership;
        // Batch loop: pehli entry ka intezaar, phir jitni **abhi taiyaar** hain (max `max_batch`) unhe saath uthao.
        // Ek batch = ek blocking call + ek sync (har entry par alag fsync nahi). Entries ab bhi ek-ek apne atomic
        // transaction (data + marker ek batch mein) mein chalti hain, isliye crash par har entry poori ya bilkul nahi.
        while let Some(first) = entries.next().await {
            let mut batch = vec![first?];
            while batch.len() < self.max_batch {
                match entries.next().now_or_never() {
                    Some(Some(item)) => batch.push(item?),
                    // Stream abhi khaali (ya khatam): jo mila use chalao.
                    _ => break,
                }
            }
            // Har entry ka (marker, command) pehle se taiyaar (membership entries order mein badalti hain).
            let mut work = Vec::with_capacity(batch.len());
            let mut responders = Vec::with_capacity(batch.len());
            for (entry, responder) in batch {
                let log_id = entry.log_id;
                let cmd = match entry.payload {
                    EntryPayload::Blank => None,
                    EntryPayload::Normal(cmd) => Some(cmd),
                    EntryPayload::Membership(m) => {
                        membership = StoredMembership::new(Some(log_id), m);
                        None
                    }
                };
                work.push((
                    Applied {
                        log_id: Some(log_id),
                        membership: membership.clone(),
                    },
                    cmd,
                ));
                responders.push(responder);
            }
            let exec = Arc::clone(&self.exec);
            self.stats
                .batches
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.stats
                .entries
                .fetch_add(work.len() as u64, std::sync::atomic::Ordering::Relaxed);
            let results = blocking(move || {
                let mut out = Vec::with_capacity(work.len());
                for (applied, cmd) in work {
                    out.push(Self::apply_one(&exec, &applied, cmd)?);
                }
                // Poore batch ke baad ek hi sync: `SyncMode::OsDecides` engine par ye batch ki durability hai (EveryWrite par
                // pehle se durable, ye sasta no-op). Jawab (ack) isi ke baad jaate hain.
                exec.db()
                    .manager()
                    .engine()
                    .inner()
                    .sync()
                    .map_err(io_err)?;
                Ok(out)
            })
            .await?;
            for (responder, result) in responders.into_iter().zip(results) {
                if let Some(r) = responder {
                    r.send(result);
                }
            }
        }
        Ok(())
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        self.clone()
    }

    async fn install_snapshot(
        &mut self,
        meta: &SnapshotMetaOf<TypeConfig>,
        snapshot: Self::SnapshotData,
    ) -> Result<(), io::Error> {
        let exec = Arc::clone(&self.exec);
        let applied = Applied {
            log_id: meta.last_log_id,
            membership: meta.last_membership.clone(),
        };
        blocking(move || {
            let data: SnapshotData = serde_json::from_slice(&snapshot).map_err(io_err)?;
            exec.db()
                .restore_data(&data.entries, &marker(&applied)?)
                .map_err(io_err)
        })
        .await
    }

    async fn get_current_snapshot(
        &mut self,
    ) -> Result<Option<SnapshotOf<TypeConfig, Self::SnapshotData>>, io::Error> {
        // Alag se store nahi karte: maang par abhi ke data se banate hain. Kuch apply nahi hua to None.
        let exec = Arc::clone(&self.exec);
        let snap = blocking(move || Self::build(&exec)).await?;
        Ok(snap.meta.last_log_id.is_some().then_some(snap))
    }
}
