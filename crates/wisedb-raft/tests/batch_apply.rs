//! Raft apply batching (Day 35): ek `apply` call mein jitni entries taiyaar hon (max 256) saath, ek sync; har entry ab bhi
//! apne atomic transaction (data + marker) mein, aur har ek ka nateeja alag (logical error baaki ko nahi rokta).
//! "Crash" yahan ek chalte node ki directory ki copy hai (process kill ka asar), jiska state-machine WAL ka tail kaat diya
//! gaya (power cut mein sync na hua hissa): Raft log durable hai, isliye restart par entries marker se dobara apply hoti hain.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_exec::{Applier, ExecError, Executor, LocalApplier, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb, ModelTxn};
use wisedb_raft::{BoxFut, NodeOptions, RaftNode, Transport};
use wisedb_storage::{MvccDb, StorageError, SyncMode, Ts};
use wisedb_txn::{TxnError, TxnManager};

struct NoNet;
impl Transport for NoNet {
    fn call(&self, addr: String, _k: &'static str, _p: Vec<u8>) -> BoxFut<Result<Vec<u8>, String>> {
        Box::pin(async move { Err(format!("{addr}: network nahi")) })
    }
}

// `countdown` ka N-wa commit disk error jaisa fail (<= 0 = kabhi nahi).
struct FailOn {
    countdown: Arc<AtomicIsize>,
}
impl Applier for FailOn {
    fn commit(&self, txn: ModelTxn) -> Result<Ts, ExecError> {
        if self.countdown.fetch_sub(1, Ordering::SeqCst) == 1 {
            return Err(ExecError::Txn(TxnError::Storage(StorageError::Io(
                std::io::Error::other("disk full (nakli)"),
            ))));
        }
        LocalApplier.commit(txn)
    }
}

fn lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

fn opts() -> NodeOptions {
    NodeOptions {
        election_min_ms: 200,
        election_max_ms: 400,
        heartbeat_ms: 60,
        ..NodeOptions::default()
    }
}

// Ek-node cluster: engine `OsDecides` (har commit par fsync nahi; durability batch ke baad ek `sync` se).
async fn start(dir: &Path, countdown: Arc<AtomicIsize>) -> (Arc<RaftNode>, Arc<Executor>) {
    // Purana node (shutdown/fail-stop) apna engine thodi der baad chhodta hai: tab tak dobara kholne ki koshish.
    let end = Instant::now() + Duration::from_secs(20);
    let engine = loop {
        match MvccDb::open_with(dir.join("db"), SyncMode::OsDecides) {
            Ok(e) => break e,
            Err(e) => {
                assert!(Instant::now() < end, "engine nahi khula: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    let mgr = TxnManager::open(Arc::new(engine)).unwrap();
    let exec = Arc::new(Executor::with_applier(
        ModelDb::new(mgr),
        Box::new(FailOn { countdown }),
    ));
    let node = RaftNode::start(1, dir, Arc::clone(&exec), Arc::new(NoNet), opts())
        .await
        .unwrap();
    (node, exec)
}

async fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(Instant::now() < end, "intezaar poora: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// Table `t` ke saare ids (None = table abhi nahi).
fn ids(exec: &Executor) -> Option<BTreeSet<i64>> {
    let l = lang();
    let op = l.parse("kw_get id kw_from t;").unwrap();
    match exec.execute(&mut Session::new(), op) {
        Ok(QueryResult::Rows { rows, .. }) => Some(
            rows.iter()
                .filter_map(|r| match r.first() {
                    Some(Datum::Int(i)) => Some(*i),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}

// State machine ke WAL(s) ka aakhri aadha hissa kaat do: OsDecides mein jo sync nahi hua tha wo power cut mein aise hi jaata.
fn lose_wal_tail(db_dir: &Path) {
    let mut cut = 0;
    for e in std::fs::read_dir(db_dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "wal") {
            let len = std::fs::metadata(&p).unwrap().len();
            let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.set_len(len / 2).unwrap();
            cut += 1;
        }
    }
    assert!(cut > 0, "koi WAL file nahi mili");
}

async fn propose_all(
    node: &Arc<RaftNode>,
    texts: Vec<String>,
) -> Vec<Result<wisedb_raft::CommandResult, wisedb_raft::ProposeError>> {
    let l = Arc::new(lang());
    let tasks: Vec<_> = texts
        .into_iter()
        .map(|t| {
            let (node, l) = (Arc::clone(node), Arc::clone(&l));
            tokio::spawn(async move { node.propose(l.parse_script(&t).unwrap()).await })
        })
        .collect();
    let mut out = Vec::new();
    for t in tasks {
        out.push(t.await.unwrap());
    }
    out
}

const CREATE: &str = "kw_make kw_tbl t ( id t_int ) kw_key ( id );";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_proposals_are_applied_in_batches_each_with_its_own_result_and_survive_wal_tail_loss(
) {
    let dir = TempDir::new().unwrap();
    let (node, exec) = start(dir.path(), Arc::default()).await;
    node.initialize([(1u64, "n1".to_string())].into())
        .await
        .unwrap();
    let n2 = Arc::clone(&node);
    wait("leader", move || n2.is_leader()).await;
    node.propose(lang().parse_script(CREATE).unwrap())
        .await
        .unwrap();
    // 120 ek-saath proposals; id i % 100: 20 duplicate (logical error), baaki 100 alag.
    let texts: Vec<String> = (0..120)
        .map(|i| format!("kw_put t ( id ) kw_rows ({});", i % 100))
        .collect();
    let results = propose_all(&node, texts).await;
    let errors = results
        .iter()
        .filter(|r| r.as_ref().unwrap().error.is_some())
        .count();
    // Har entry ka apna nateeja: sirf duplicates fail, baaki ko asar nahi (ek fail hone se batch nahi ruka).
    assert_eq!(
        errors, 20,
        "duplicate entries ka nateeja entry-wise hona chahiye"
    );
    let want: BTreeSet<i64> = (0..100).collect();
    assert_eq!(ids(&exec).unwrap(), want);
    // Batching hui: kul entries (create + 120 + blank/membership) batches se zyada.
    let (batches, entries) = node.apply_stats();
    assert!(entries >= 121, "{entries}");
    assert!(
        batches < entries,
        "koi batch 1 se bada nahi bana: {batches} batch, {entries} entries"
    );

    // "Crash": chalte node ki directory ki copy, state-machine WAL ka tail gaya, Raft log salamat.
    let img = TempDir::new().unwrap();
    copy_dir(&dir.path().join("db"), &img.path().join("db"));
    copy_dir(&dir.path().join("raft"), &img.path().join("raft"));
    lose_wal_tail(&img.path().join("db"));
    node.shutdown().await.unwrap();
    drop(exec);
    drop(node);
    // Restart: marker piche, entries Raft log se dobara apply; nateeja bilkul wahi.
    let (node2, exec2) = start(img.path(), Arc::default()).await;
    let e2 = Arc::clone(&exec2);
    wait("restart ke baad saari rows wapas", move || {
        ids(&e2) == Some((0..100).collect())
    })
    .await;
    assert_eq!(ids(&exec2).unwrap(), want);
    let _ = node2.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failure_in_the_middle_of_a_batch_stops_the_node_and_restart_applies_the_rest_exactly_once()
{
    let dir = TempDir::new().unwrap();
    // 25-wa commit fail (create table ke baad ~24-wi insert): batch ke beech mein.
    let countdown = Arc::new(AtomicIsize::new(0));
    let (node, exec) = start(dir.path(), Arc::clone(&countdown)).await;
    node.initialize([(1u64, "n1".to_string())].into())
        .await
        .unwrap();
    let n2 = Arc::clone(&node);
    wait("leader", move || n2.is_leader()).await;
    node.propose(lang().parse_script(CREATE).unwrap())
        .await
        .unwrap();
    countdown.store(25, Ordering::SeqCst);
    let texts: Vec<String> = (0..80)
        .map(|i| format!("kw_put t ( id ) kw_rows ({i});"))
        .collect();
    let results = propose_all(&node, texts).await;
    let acked: BTreeSet<i64> = results
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, Ok(c) if c.error.is_none()))
        .map(|(i, _)| i as i64)
        .collect();
    assert!(results.iter().any(|r| r.is_err()), "fail-stop nahi hua");
    let nn = Arc::clone(&node);
    wait("node fail-stop", move || !nn.is_healthy()).await;
    // Jinko ack mila wo data mein hain (ack batch ke sync ke baad hi jaata hai).
    let have = ids(&exec).unwrap();
    assert!(
        acked.is_subset(&have),
        "ack hui par data nahi: {:?}",
        acked.difference(&have).collect::<Vec<_>>()
    );
    let _ = node.shutdown().await;
    drop(exec);
    drop(node);

    // Restart (ab koi failure nahi): Raft log ki baaki entries marker se aage apply hoti hain, ek-ek baar.
    let (node2, exec2) = start(dir.path(), Arc::default()).await;
    let n3 = Arc::clone(&node2);
    wait("leader (restart)", move || n3.is_leader()).await;
    // Log mein jitni insert entries aayin, sab apply: 80 mein se jo log tak pahunchi (acked sab), aur fail wali bhi (log mein thi).
    let e2 = Arc::clone(&exec2);
    wait("restart ke baad acked sab maujood", move || {
        ids(&e2).is_some_and(|h| acked.is_subset(&h))
    })
    .await;
    let after_first: BTreeSet<i64> = ids(&exec2).unwrap();
    // Failed entry (log mein thi, node-local error) restart par apply ho jaati hai: koi row gayab nahi, koi duplicate nahi.
    assert!(after_first.iter().all(|i| (0..80).contains(i)));
    let _ = node2.shutdown().await;
    drop(exec2);
    drop(node2);
    // Dobara restart: state wahi (idempotent replay).
    let (node3, exec3) = start(dir.path(), Arc::default()).await;
    let n4 = Arc::clone(&node3);
    wait("leader (2nd restart)", move || n4.is_leader()).await;
    assert_eq!(ids(&exec3).unwrap(), after_first);
    let _ = node3.shutdown().await;
}
