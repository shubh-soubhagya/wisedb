//! State machine: Raft ki committed entries ko `Executor` par chalata hai.
//!
//! "Ye entry apply ho chuki" ka marker (`applied` meta key) **usi transaction mein** likha jaata hai jisme entry ka
//! asar hota hai (`Executor::execute_atomic`). Isse crash ke baad na entry do baar chalti hai, na adhi: ya dono
//! hue, ya koi nahi.
//!
//! # WAL ke bina (Day 69, decision 0068)
//! Engine `wal_disabled` ho to Raft log hi WAL hai: restart par disk ka marker aakhri flush tak peeche hota hai aur
//! openraft wahan se entries dobara apply karta hai. Do niyam: (1) log purge sirf flush ho chuke marker tak
//! (`build_snapshot` pehle flush karta hai); (2) compaction ki expiry seema bhi flush ho chuke marker ki ghadi tak, warna
//! dobara apply hoti purani entry ko wo row na milti jo pehli baar mili thi.

use std::io;
use std::sync::Arc;

use futures_util::{FutureExt, StreamExt};
use openraft::storage::{RaftSnapshotBuilder, RaftStateMachine};
use openraft::type_config::alias::{LogIdOf, SnapshotMetaOf, SnapshotOf, StoredMembershipOf};
use openraft::{EntryPayload, OptionalSend, SnapshotMeta, StoredMembership};
use serde::{Deserialize, Serialize};
use wisedb_exec::Executor;
use wisedb_model::ModelDb;

use crate::snapshot::{SnapshotData, Snapshots};
use crate::types::{CommandResult, TypeConfig};

/// Marker ki meta key ka naam.
pub(crate) const APPLIED: &[u8] = b"raft.applied";

fn io_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

// Marker ka content: kaun si entry tak apply hua aur tab ka membership.
#[derive(Serialize, Deserialize)]
pub(crate) struct Applied {
    pub(crate) log_id: Option<LogIdOf<TypeConfig>>,
    membership: StoredMembershipOf<TypeConfig>,
    // Ab tak apply hui entries ka sabse bada `Command::now` (cluster ki TTL ghadi; kabhi peeche nahi jaati).
    #[serde(default)]
    pub(crate) now: u64,
}

impl Applied {
    pub(crate) fn into_meta(self) -> SnapshotMetaOf<TypeConfig> {
        SnapshotMeta {
            last_log_id: self.log_id,
            last_membership: self.membership,
        }
    }

    // Kuch bhi apply nahi hua.
    fn nothing() -> Self {
        Self {
            log_id: None,
            membership: StoredMembership::default(),
            now: 0,
        }
    }
}

// JSON snapshot ka format. 0 = purana (bina expiry), 1 = `expiries` ke saath (Day 51). Day 68 se snapshot files mein jaata
// hai (snapshot.rs); ye sirf purane nodes se / ko.
const JSON_VERSION: u8 = 1;

// JSON snapshot ka data: poora model data + marker ki ghadi.
#[derive(Serialize, Deserialize)]
struct JsonSnapshot {
    #[serde(default)]
    version: u8,
    // Snapshot banate waqt ki cluster TTL ghadi (`Applied::now`).
    #[serde(default)]
    now: u64,
    entries: Vec<(Vec<u8>, Vec<u8>)>,
    // Jin keys par TTL hai unki (key, expire_at).
    #[serde(default)]
    expiries: Vec<(Vec<u8>, u64)>,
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
    // Day 68: checkpoint wale snapshots.
    snaps: Arc<Snapshots>,
    // `RaftNode::shutdown` isse jaanta hai ki har copy ja chuki. **Aakhri field**: `exec` ke baad drop ho.
    alive: Option<tokio::sync::mpsc::Sender<()>>,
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
        let opts = crate::node::NodeOptions::default();
        let snaps = opts.snapshots(&exec);
        Self::with_snapshots(exec, max_batch, snaps)
    }

    /// `with_batch`, snapshots ka hisaab bahar se (network wala hissa bhi wahi use karta hai).
    pub fn with_snapshots(exec: Arc<Executor>, max_batch: usize, snaps: Arc<Snapshots>) -> Self {
        // Compaction tab tak kuch expire na maane jab tak cluster ki ghadi (marker) maloom na ho.
        exec.db().manager().engine().set_expiry_ceiling(0);
        Self {
            exec,
            max_batch: max_batch.max(1),
            stats: Arc::default(),
            snaps,
            alive: None,
        }
    }

    // Is handle ki har copy (openraft ka worker, snapshot builder) `alive` saath rakhti hai.
    pub(crate) fn tracked(mut self, alive: tokio::sync::mpsc::Sender<()>) -> Self {
        self.alive = Some(alive);
        self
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
            Some(cmd) => match exec.execute_atomic_at(cmd.ops, &meta, applied.now) {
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
}

// Storage se applied marker; na ho to (None, khaali membership).
pub(crate) fn read_applied(exec: &Executor) -> io::Result<Applied> {
    let txn = exec.db().begin();
    match txn.meta_get(APPLIED).map_err(io_err)? {
        Some(b) => serde_json::from_slice(&b).map_err(io_err),
        None => Ok(Applied::nothing()),
    }
}

// Poora data purane JSON format mein (data + marker ek hi storage-snapshot se). `now` = marker ki ghadi: visibility usi se,
// local ghadi se nahi, taaki snapshot mein replicated state hi ho.
pub(crate) fn json_snapshot(
    db: &ModelDb,
    now: u64,
) -> io::Result<(SnapshotMetaOf<TypeConfig>, Vec<u8>)> {
    let (dumped, meta) = db.dump_data_at(APPLIED, now).map_err(io_err)?;
    let mut entries = Vec::with_capacity(dumped.len());
    let mut expiries = Vec::new();
    for (key, value, expire_at) in dumped {
        if expire_at > 0 {
            expiries.push((key.clone(), expire_at));
        }
        entries.push((key, value));
    }
    let applied: Applied = match meta {
        Some(b) => serde_json::from_slice(&b).map_err(io_err)?,
        None => Applied::nothing(),
    };
    let data = serde_json::to_vec(&JsonSnapshot {
        version: JSON_VERSION,
        now: applied.now,
        entries,
        expiries,
    })
    .map_err(io_err)?;
    Ok((applied.into_meta(), data))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(io_err)?
}

impl RaftSnapshotBuilder<TypeConfig> for StateMachine {
    type SnapshotData = SnapshotData;

    // openraft is nateeje ka sirf meta dekhta hai ("yahan tak ka log ab purge ho sakta hai"). State machine khud disk par
    // hai, isliye data banane ka koi kaam nahi: wo tabhi banta hai jab kisi peer ko chahiye.
    //
    // Meta wala marker pehle padhte hain, **phir** `sync`: WAL ke bina `sync` = flush, to lautaya hua index hamesha
    // SSTables mein hota hai (purge usse aage nahi jaata).
    async fn build_snapshot(&mut self) -> Result<SnapshotOf<TypeConfig, SnapshotData>, io::Error> {
        let exec = Arc::clone(&self.exec);
        let meta = blocking(move || {
            let applied = read_applied(&exec)?;
            let engine = exec.db().manager().engine();
            if engine.inner().wal_disabled() {
                engine.inner().sync().map_err(io_err)?;
                engine.set_expiry_ceiling(applied.now);
            }
            Ok(applied.into_meta())
        })
        .await?;
        self.snaps
            .note_built(meta.last_log_id.as_ref().map_or(0, |l| l.index));
        Ok(SnapshotOf::<TypeConfig, SnapshotData> {
            meta,
            snapshot: SnapshotData::MetaOnly,
        })
    }
}

impl RaftStateMachine<TypeConfig> for StateMachine {
    type SnapshotData = SnapshotData;
    type SnapshotBuilder = StateMachine;

    async fn applied_state(
        &mut self,
    ) -> Result<(Option<LogIdOf<TypeConfig>>, StoredMembershipOf<TypeConfig>), io::Error> {
        let exec = Arc::clone(&self.exec);
        let a = blocking(move || read_applied(&exec)).await?;
        // Restart ke baad compaction ki seema wahin se jahan tak apply ho chuka.
        self.exec.db().manager().engine().set_expiry_ceiling(a.now);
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
        let previous = blocking(move || read_applied(&exec0)).await?;
        let mut membership = previous.membership;
        let mut now = previous.now;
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
                    EntryPayload::Normal(cmd) => {
                        now = now.max(cmd.now);
                        Some(cmd)
                    }
                    EntryPayload::Membership(m) => {
                        membership = StoredMembership::new(Some(log_id), m);
                        None
                    }
                };
                work.push((
                    Applied {
                        log_id: Some(log_id),
                        membership: membership.clone(),
                        now,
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
                let no_wal = exec.db().manager().engine().inner().wal_disabled();
                let mut out = Vec::with_capacity(work.len());
                for (applied, cmd) in work {
                    out.push(Self::apply_one(&exec, &applied, cmd)?);
                    // Entry commit ho chuki: ab compaction is waqt tak ka expired data hata sakta hai.
                    // WAL ke bina abhi nahi: ye marker disk par nahi (dekho upar, niyam 2).
                    if !no_wal {
                        exec.db().manager().engine().set_expiry_ceiling(applied.now);
                    }
                }
                // Poore batch ke baad ek hi sync: `SyncMode::OsDecides` engine par ye batch ki durability hai (EveryWrite par
                // pehle se durable, ye sasta no-op). Jawab (ack) isi ke baad jaate hain.
                // WAL ke bina yahan kuch nahi: entries majority ke Raft log mein pehle se durable hain, aur `sync` = flush
                // har batch par bahut mehnga hota.
                if !no_wal {
                    exec.db()
                        .manager()
                        .engine()
                        .inner()
                        .sync()
                        .map_err(io_err)?;
                }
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

    async fn try_create_snapshot_builder(&mut self, force: bool) -> Option<Self::SnapshotBuilder> {
        // Koi peer catch up kar raha hai: log abhi mat kaato, agli entries par phir poocha jaayega.
        if !force && self.snaps.defer_purge() {
            return None;
        }
        Some(self.clone())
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
            now: 0,
        };
        blocking(move || match snapshot {
            SnapshotData::Json(data) => install_json(&exec, applied, &data),
            SnapshotData::Staged(staged) => {
                exec.db()
                    .install_checkpoint(staged.ready, &staged.ann)
                    .map_err(io_err)?;
                // Marker, membership aur ghadi data ke saath hi aaye.
                let now = read_applied(&exec)?.now;
                exec.db().manager().engine().set_expiry_ceiling(now);
                Ok(())
            }
            // Ye dono is node ke bhejne wale roop hain, kabhi install nahi hote.
            SnapshotData::MetaOnly | SnapshotData::Outgoing(_) => {
                Err(io_err("snapshot mein data nahi hai"))
            }
        })
        .await?;
        self.snaps.note_installed();
        Ok(())
    }

    async fn get_current_snapshot(
        &mut self,
    ) -> Result<Option<SnapshotOf<TypeConfig, Self::SnapshotData>>, io::Error> {
        // Worker par serial chalta hai (is dauran apply nahi), isliye yahan sirf tez cut. Kuch apply nahi hua to None.
        let (exec, snaps) = (Arc::clone(&self.exec), Arc::clone(&self.snaps));
        let made = blocking(move || snaps.outgoing(&exec)).await?;
        Ok(made.map(|o| SnapshotOf::<TypeConfig, SnapshotData> {
            meta: o.meta().clone(),
            snapshot: SnapshotData::Outgoing(o),
        }))
    }
}

// Purana JSON snapshot (format 0/1) lagao: poora data ek transaction mein.
fn install_json(exec: &Arc<Executor>, mut applied: Applied, data: &[u8]) -> io::Result<()> {
    let data: JsonSnapshot = serde_json::from_slice(data).map_err(io_err)?;
    if data.version > JSON_VERSION {
        return Err(io_err(format!(
            "snapshot version {} is binary ko nahi aata",
            data.version
        )));
    }
    // Cluster ghadi kabhi peeche nahi: snapshot wali ya apni, jo badi (naye leader ki ghadi peeche ho sakti hai).
    applied.now = data.now.max(read_applied(exec)?.now);
    let expiries = data.expiries.into_iter().collect();
    exec.db()
        .restore_data_expiring(&data.entries, &expiries, &marker(&applied)?)
        .map_err(io_err)?;
    // Iske baad openraft purana log purge karta hai: `OsDecides` engine par bhi data pehle disk par pakka ho.
    let engine = exec.db().manager().engine();
    engine.inner().sync().map_err(io_err)?;
    engine.set_expiry_ceiling(applied.now);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use wisedb_exec::Session;
    use wisedb_lang::{Language, Op};
    use wisedb_model::ModelDb;
    use wisedb_storage::MvccDb;
    use wisedb_txn::TxnManager;

    use super::*;
    use crate::types::Command;

    // Ek replica: apna database aur apni (nakli) local ghadi.
    fn replica(local_clock: u64) -> (tempfile::TempDir, Arc<Executor>, Arc<AtomicU64>) {
        let dir = tempfile::tempdir().unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
        let exec = Arc::new(Executor::new(ModelDb::new(mgr)));
        let clock = Arc::new(AtomicU64::new(local_clock));
        let c = Arc::clone(&clock);
        exec.db()
            .manager()
            .engine()
            .set_clock(Arc::new(move || c.load(Ordering::SeqCst)));
        (dir, exec, clock)
    }

    fn op(text: &str) -> Op {
        Language::from_toml(include_str!("../../../lang/test.lang.toml"))
            .unwrap()
            .parse(text)
            .unwrap()
    }

    fn apply(exec: &Executor, now: u64, text: &str) -> CommandResult {
        let applied = Applied {
            log_id: None,
            membership: StoredMembership::default(),
            now,
        };
        let cmd = Command {
            ops: vec![op(text)],
            now,
        };
        StateMachine::apply_one(exec, &applied, Some(cmd)).unwrap()
    }

    fn count(exec: &Executor) -> usize {
        match exec
            .execute(&mut Session::new(), op("kw_get id kw_from t"))
            .unwrap()
        {
            wisedb_exec::QueryResult::Rows { rows, .. } => rows.len(),
            other => panic!("{other:?}"),
        }
    }

    const TABLE: &str = "kw_make kw_tbl t ( id t_int ) kw_key ( id )";
    const INSERT_TTL: &str = "kw_put t ( id ) kw_rows ( 1 ) kw_ttl 10";
    const INSERT: &str = "kw_put t ( id ) kw_rows ( 1 )";

    #[test]
    fn apply_uses_the_command_clock_not_the_local_one() {
        // Ek replica ki ghadi bahut peeche, doosre ki bahut aage: nateeja phir bhi ek.
        for local in [1, 1_000_000_000] {
            let (_d, exec, _) = replica(local);
            assert!(apply(&exec, 1000, TABLE).error.is_none());
            assert!(apply(&exec, 1000, INSERT_TTL).error.is_none());
            assert!(apply(&exec, 1009, INSERT).error.is_some(), "duplicate");
            assert!(
                apply(&exec, 1010, INSERT).error.is_none(),
                "expire ho chuki"
            );
        }
    }

    #[test]
    fn old_log_entries_and_markers_still_decode() {
        let cmd: Command = serde_json::from_str(r#"{"ops":[]}"#).unwrap();
        assert_eq!(cmd.now, 0);
        let marker = Applied {
            log_id: None,
            membership: StoredMembership::default(),
            now: 7,
        };
        let mut json = serde_json::to_value(&marker).unwrap();
        json.as_object_mut().unwrap().remove("now");
        assert_eq!(serde_json::from_value::<Applied>(json).unwrap().now, 0);
        let snap: JsonSnapshot = serde_json::from_str(r#"{"entries":[[[1],[2]]]}"#).unwrap();
        assert_eq!((snap.version, snap.now, snap.expiries.len()), (0, 0, 0));
    }

    // Ek command jo pehle `kw_get id kw_from t` ka read jaanchti hai, phir `write` chalati hai.
    fn apply_checked(
        exec: &Executor,
        now: u64,
        checks: &[wisedb_lang::ReadCheck],
        write: &str,
    ) -> CommandResult {
        let applied = Applied {
            log_id: None,
            membership: StoredMembership::default(),
            now,
        };
        let check = Op::CheckReads {
            checks: checks.to_vec(),
        };
        let cmd = Command {
            ops: vec![check, op(write)],
            now,
        };
        StateMachine::apply_one(exec, &applied, Some(cmd)).unwrap()
    }

    // Decision 0057: faisla sirf replicated data par, to har replica (alag ghadi, alag stats) ka ek hi. Aur stale read
    // command ki apni "fail" hai: `apply_one` `Ok` deta hai, node fail-stop nahi hota.
    #[test]
    fn read_checks_give_the_same_verdict_on_every_replica() {
        let (_d1, leader, _) = replica(1000);
        let (_d2, follower, _) = replica(1_000_000_000);
        for exec in [&leader, &follower] {
            apply(exec, 1000, TABLE);
            apply(exec, 1000, INSERT);
        }
        // Follower ke paas apne (local) stats: planner alag ho sakta hai, faisla nahi.
        follower
            .execute(&mut Session::new(), op("kw_analyze t"))
            .unwrap();
        let limits = wisedb_exec::ExecLimits::default();
        let (_, checks, _) = leader
            .read_checked(limits, op("kw_get id kw_from t"), usize::MAX)
            .unwrap();
        for exec in [&leader, &follower] {
            let r = apply_checked(exec, 1001, &checks, "kw_put t ( id ) kw_rows ( 2 )");
            assert_eq!(r.error, None);
            assert_eq!(count(exec), 2);
        }
        for exec in [&leader, &follower] {
            // Wahi check ab purana (row 2 aa chuki): kuch nahi likha jaata.
            let r = apply_checked(exec, 1002, &checks, "kw_put t ( id ) kw_rows ( 3 )");
            assert_eq!(r.kind, Some(wisedb_exec::ErrKind::Conflict), "{r:?}");
            assert_eq!(count(exec), 2);
        }
    }

    // TTL: read ke baad aur apply se pehle row expire ho gayi to wo bhi badlaav hai, command ki ghadi se.
    #[test]
    fn a_row_that_expires_before_apply_fails_the_read_check() {
        let (_d, exec, _) = replica(1000);
        apply(&exec, 1000, TABLE);
        apply(&exec, 1000, INSERT_TTL);
        let (_, checks, _) = exec
            .read_checked(
                wisedb_exec::ExecLimits::default(),
                op("kw_get id kw_from t"),
                usize::MAX,
            )
            .unwrap();
        let r = apply_checked(&exec, 1010, &checks, "kw_put t ( id ) kw_rows ( 2 )");
        assert_eq!(r.kind, Some(wisedb_exec::ErrKind::Conflict), "{r:?}");
    }

    // Akeli key ka read (kv get): wo bhi check mein jaata hai, "key thi hi nahi" samet.
    #[test]
    fn a_point_read_is_checked_including_a_missing_key() {
        let (_d, exec, _) = replica(1000);
        let kv = |value: &[u8]| Op::PutKv {
            key: b"k".to_vec(),
            value: value.to_vec(),
        };
        let get = || Op::GetKv { key: b"k".to_vec() };
        let limits = wisedb_exec::ExecLimits::default();
        for value in [b"one", b"two"] {
            // Pehle round mein key hai hi nahi, doosre mein purani value hai.
            let (_, checks, _) = exec.read_checked(limits, get(), usize::MAX).unwrap();
            assert!(exec.validate_reads(&checks).is_ok());
            exec.execute(&mut Session::new(), kv(value)).unwrap();
            assert!(matches!(
                exec.validate_reads(&checks),
                Err(wisedb_exec::ExecError::StaleRead)
            ));
        }
    }

    // Purani (check wali nahi) aur nayi log entry dono decode hoti hain; naya variant purani entries ko nahi chhoota.
    #[test]
    fn log_entries_with_and_without_read_checks_decode() {
        let old = r#"{"ops":[{"PutKv":{"key":[1],"value":[2]}}],"now":5}"#;
        let cmd: Command = serde_json::from_str(old).unwrap();
        assert_eq!(cmd.ops.len(), 1);
        let new = r#"{"ops":[{"CheckReads":{"checks":[{"start":[1],"end":null,"digest":[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0]}]}}],"now":5}"#;
        let cmd: Command = serde_json::from_str(new).unwrap();
        assert!(matches!(&cmd.ops[0], Op::CheckReads { checks } if checks[0].end.is_none()));
    }

    #[tokio::test]
    async fn snapshot_carries_expiry_and_cluster_clock() {
        let (_d1, source, _) = replica(5);
        apply(&source, 1000, TABLE);
        apply(&source, 1000, INSERT_TTL);
        let now = read_applied(&source).unwrap().now;
        let (meta, data) = json_snapshot(source.db(), now).unwrap();

        let (_d2, target, clock) = replica(1005);
        let mut sm = StateMachine::new(Arc::clone(&target));
        let engine = |e: &Executor| e.db().manager().engine().expiry_ceiling();
        // Marker ke bina compaction kuch expire nahi maanti.
        assert_eq!(engine(&target), 0);
        sm.install_snapshot(&meta, SnapshotData::Json(data.clone()))
            .await
            .unwrap();
        assert_eq!(engine(&target), 1000);
        assert_eq!(read_applied(&target).unwrap().now, 1000);
        assert_eq!(count(&target), 1);
        clock.store(1010, Ordering::SeqCst);
        assert_eq!(count(&target), 0, "expiry snapshot ke saath aani chahiye");

        // Naya version: saaf error, chup-chaap galat data nahi.
        let mut json: serde_json::Value = serde_json::from_slice(&data).unwrap();
        json["version"] = 2.into();
        let newer = serde_json::to_vec(&json).unwrap();
        assert!(sm
            .install_snapshot(&meta, SnapshotData::Json(newer))
            .await
            .is_err());
    }
}
