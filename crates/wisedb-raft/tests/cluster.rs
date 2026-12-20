//! Cluster tests: 3 nodes ek process mein, `MemTransport` (channels) se. Asli gRPC wala checkpoint server crate mein.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openraft::async_runtime::watch::WatchReceiver;
use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::{Datum, ModelDb};
use wisedb_raft::{BoxFut, NodeOptions, ProposeError, RaftNode, Transport};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

// ---- in-process network
#[derive(Default)]
struct Net {
    nodes: Mutex<HashMap<String, Arc<RaftNode>>>,
    // Partition: in addresses ka network kata hua hai (inke aane-jaane wale sab RPC fail).
    isolated: Mutex<HashSet<String>>,
}

// (network, is transport ke owner node ka address)
struct MemTransport(Arc<Net>, String);

impl Transport for MemTransport {
    fn call(
        &self,
        addr: String,
        kind: &'static str,
        payload: Vec<u8>,
    ) -> BoxFut<Result<Vec<u8>, String>> {
        let cut = {
            let iso = self.0.isolated.lock().unwrap();
            iso.contains(&addr) || iso.contains(&self.1)
        };
        let node = self.0.nodes.lock().unwrap().get(&addr).cloned();
        Box::pin(async move {
            match node {
                _ if cut => Err(format!("{addr} tak network kata hua hai")),
                None => Err(format!("{addr} band hai")),
                Some(n) => n.handle_rpc(kind, &payload).await,
            }
        })
    }
}

struct Member {
    id: u64,
    addr: String,
    dir: PathBuf,
    exec: Arc<Executor>,
    node: Arc<RaftNode>,
}

struct Cluster {
    _root: TempDir,
    net: Arc<Net>,
    lang: Language,
    members: Vec<Member>,
    opts: NodeOptions,
}

fn lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

fn fast_opts() -> NodeOptions {
    NodeOptions {
        election_min_ms: 300,
        election_max_ms: 600,
        heartbeat_ms: 80,
        snapshot_every: 5000,
        keep_after_snapshot: 1000,
    }
}

async fn start_member(net: &Arc<Net>, id: u64, dir: &Path, opts: &NodeOptions) -> Member {
    let engine = MvccDb::open(dir.join("data")).unwrap();
    let mgr = TxnManager::open(Arc::new(engine)).unwrap();
    let exec = Arc::new(Executor::new(ModelDb::new(mgr)));
    let transport: Arc<dyn Transport> =
        Arc::new(MemTransport(Arc::clone(net), format!("node{id}")));
    let node = RaftNode::start(id, dir, Arc::clone(&exec), transport, opts.clone())
        .await
        .unwrap();
    let addr = format!("node{id}");
    net.nodes
        .lock()
        .unwrap()
        .insert(addr.clone(), Arc::clone(&node));
    Member {
        id,
        addr,
        dir: dir.to_path_buf(),
        exec,
        node,
    }
}

impl Cluster {
    async fn new(n: u64, opts: NodeOptions) -> Self {
        let root = TempDir::new().unwrap();
        let net = Arc::new(Net::default());
        let mut members = Vec::new();
        for id in 1..=n {
            let dir = root.path().join(format!("n{id}"));
            std::fs::create_dir_all(&dir).unwrap();
            members.push(start_member(&net, id, &dir, &opts).await);
        }
        let all: BTreeMap<u64, String> = members.iter().map(|m| (m.id, m.addr.clone())).collect();
        members[0].node.initialize(all).await.unwrap();
        let c = Self {
            _root: root,
            net,
            lang: lang(),
            members,
            opts,
        };
        c.wait_leader().await;
        c
    }

    fn ops(&self, text: &str) -> Vec<Op> {
        self.lang.parse_script(text).unwrap()
    }

    // Koi bhi zinda member jo leader ban chuka ho.
    async fn wait_leader(&self) -> u64 {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            for m in &self.members {
                if self.is_up(m) && m.node.is_leader() {
                    return m.id;
                }
            }
            assert!(Instant::now() < end, "leader nahi chuna gaya");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn is_up(&self, m: &Member) -> bool {
        self.net.nodes.lock().unwrap().contains_key(&m.addr)
    }

    fn member(&self, id: u64) -> &Member {
        self.members.iter().find(|m| m.id == id).unwrap()
    }

    // Leader ko propose karo; NotLeader par thoda ruk kar dobara (election chal rahi ho sakti hai).
    async fn write(&self, text: &str) -> wisedb_raft::CommandResult {
        let ops = self.ops(text);
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let leader = self.wait_leader().await;
            match self.member(leader).node.propose(ops.clone()).await {
                Ok(r) => return r,
                Err(ProposeError::NotLeader { .. }) | Err(ProposeError::Raft(_)) => {
                    assert!(Instant::now() < end, "write nahi hua");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    // Is member ki local state se padho.
    fn read(&self, id: u64, text: &str) -> Vec<Vec<Datum>> {
        let m = self.member(id);
        let op = self.lang.parse(text).unwrap();
        match m.exec.execute(&mut Session::new(), op).unwrap() {
            QueryResult::Rows { rows, .. } => rows,
            other => panic!("{other:?}"),
        }
    }

    // Saare zinda members mein `text` ka nateeja `expect` rows tak pahunche.
    async fn wait_rows(&self, text: &str, expect: usize) {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let counts: Vec<(u64, Option<usize>)> = self
                .members
                .iter()
                .filter(|m| self.is_up(m))
                .map(|m| {
                    let op = self.lang.parse(text).unwrap();
                    let n = match m.exec.execute(&mut Session::new(), op) {
                        Ok(QueryResult::Rows { rows, .. }) => Some(rows.len()),
                        _ => None, // table abhi apply nahi hui
                    };
                    (m.id, n)
                })
                .collect();
            if counts.iter().all(|(_, n)| *n == Some(expect)) {
                return;
            }
            assert!(Instant::now() < end, "replicate nahi hua: {counts:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn kill(&mut self, id: u64) {
        let m = self.member(id);
        self.net.nodes.lock().unwrap().remove(&m.addr);
        m.node.shutdown().await.unwrap();
    }

    // Band node ko usi directory se dobara chalao (apna log aur data wapas).
    async fn restart(&mut self, id: u64) {
        let idx = self.members.iter().position(|m| m.id == id).unwrap();
        let dir = self.members[idx].dir.clone();
        // Purane engine ka Arc drop ho chuka hona chahiye warna directory lock/files khuli rahengi.
        let old = self.members.remove(idx);
        drop(old);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let m = start_member(&self.net, id, &dir, &self.opts).await;
        self.members.insert(idx, m);
    }
}

const CREATE: &str = "kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id );";

fn insert(from: i64, to: i64) -> String {
    let rows: Vec<String> = (from..to).map(|i| format!("({i}, 'v{i}')")).collect();
    format!("kw_put t ( id, v ) kw_rows {};", rows.join(", "))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_nodes_replicate_the_same_data() {
    let c = Cluster::new(3, fast_opts()).await;
    assert!(c.write(CREATE).await.error.is_none());
    for chunk in 0..10 {
        let r = c.write(&insert(chunk * 20, chunk * 20 + 20)).await;
        assert!(r.error.is_none(), "{:?}", r.error);
    }
    c.wait_rows("kw_get id kw_from t;", 200).await;
    // teenon mein bilkul wahi rows
    let a = c.read(1, "kw_get kw_all kw_from t;");
    assert_eq!(a, c.read(2, "kw_get kw_all kw_from t;"));
    assert_eq!(a, c.read(3, "kw_get kw_all kw_from t;"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_command_changes_nothing_anywhere() {
    let c = Cluster::new(3, fast_opts()).await;
    c.write(CREATE).await;
    c.write("kw_put t ( id, v ) kw_rows (1, 'a');").await;
    // duplicate pk dusre statement mein: poora command (pehla insert bhi) rad
    let r = c
        .write("kw_put t ( id, v ) kw_rows (2, 'b'); kw_put t ( id, v ) kw_rows (1, 'dup');")
        .await;
    assert!(r.error.is_some());
    c.wait_rows("kw_get id kw_from t;", 1).await;
    assert!(c.read(1, "kw_get id kw_from t kw_when id == 2;").is_empty());
    // agla command theek chalta hai (marker aage badha)
    assert!(c
        .write("kw_put t ( id, v ) kw_rows (3, 'c');")
        .await
        .error
        .is_none());
    c.wait_rows("kw_get id kw_from t;", 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn follower_refuses_writes_and_names_the_leader() {
    let c = Cluster::new(3, fast_opts()).await;
    let leader = c.wait_leader().await;
    // sab jaan lein ki leader kaun hai
    let end = Instant::now() + Duration::from_secs(10);
    let follower = c.members.iter().find(|m| m.id != leader).unwrap();
    loop {
        if follower.node.leader().map(|l| l.0) == Some(leader) {
            break;
        }
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let err = follower.node.propose(c.ops(CREATE)).await.unwrap_err();
    assert_eq!(
        err,
        ProposeError::NotLeader {
            leader_id: Some(leader),
            leader_addr: Some(format!("node{leader}")),
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leader_failure_new_leader_and_old_node_catches_up() {
    let mut c = Cluster::new(3, fast_opts()).await;
    c.write(CREATE).await;
    c.write(&insert(0, 50)).await;
    c.wait_rows("kw_get id kw_from t;", 50).await;
    let old = c.wait_leader().await;
    c.kill(old).await;
    // bache do mein se naya leader, writes chalte rahein
    let new = c.wait_leader().await;
    assert_ne!(new, old);
    c.write(&insert(50, 120)).await;
    c.wait_rows("kw_get id kw_from t;", 120).await;
    // purana node wapas: apna log/data le kar aata hai, baaki catch up
    c.restart(old).await;
    c.write(&insert(120, 130)).await;
    c.wait_rows("kw_get id kw_from t;", 130).await;
    assert_eq!(
        c.read(old, "kw_get kw_all kw_from t;"),
        c.read(new, "kw_get kw_all kw_from t;")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whole_cluster_restart_keeps_data_and_does_not_double_apply() {
    let mut c = Cluster::new(3, fast_opts()).await;
    c.write(CREATE).await;
    c.write(&insert(0, 30)).await;
    c.wait_rows("kw_get id kw_from t;", 30).await;
    for id in 1..=3 {
        c.kill(id).await;
    }
    for id in 1..=3 {
        c.restart(id).await;
    }
    c.wait_leader().await;
    // restart ke baad bhi 30 hi (insert dobara apply hota to RowExists se marker/asar bigadta)
    c.wait_rows("kw_get id kw_from t;", 30).await;
    assert!(c.write(&insert(30, 40)).await.error.is_none());
    c.wait_rows("kw_get id kw_from t;", 40).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lagging_follower_gets_a_snapshot() {
    // Chhota snapshot interval: log jaldi purge hota hai, to peeche rah gaya node snapshot se hi catch up kar sakta hai.
    let opts = NodeOptions {
        snapshot_every: 20,
        keep_after_snapshot: 5,
        ..fast_opts()
    };
    let mut c = Cluster::new(3, opts).await;
    c.write(CREATE).await;
    let leader = c.wait_leader().await;
    let victim = c
        .members
        .iter()
        .map(|m| m.id)
        .find(|id| *id != leader)
        .unwrap();
    c.kill(victim).await;
    // 60 alag commands (har ek ek log entry): snapshot interval (20) se kaafi zyada.
    for chunk in 0..60 {
        c.write(&insert(chunk * 2, chunk * 2 + 2)).await;
    }
    c.wait_rows("kw_get id kw_from t;", 120).await;
    // Pakka karo ki leader ka log sach mein purge ho chuka hai: tabhi victim ke liye snapshot hi rasta hai
    // (warna ye test log-replication ko hi dobara test karta).
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let purged = c
            .member(leader)
            .node
            .raft()
            .metrics()
            .borrow_watched()
            .purged;
        if purged.is_some_and(|p| p.index >= 20) {
            break;
        }
        assert!(Instant::now() < end, "leader ne log purge nahi kiya");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    c.restart(victim).await;
    c.wait_rows("kw_get id kw_from t;", 120).await;
    assert_eq!(
        c.read(victim, "kw_get kw_all kw_from t;"),
        c.read(leader, "kw_get kw_all kw_from t;")
    );
}

// Padhne ka ek hi tareeka jo barrier ke baad chale: STRONG read = barrier + local read.
async fn strong_read(c: &Cluster, id: u64, text: &str) -> Result<Vec<Vec<Datum>>, ProposeError> {
    c.member(id).node.read_barrier().await?;
    Ok(c.read(id, text))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn strong_read_barrier_leader_ok_follower_redirected() {
    let c = Cluster::new(3, fast_opts()).await;
    c.write(CREATE).await;
    c.write(&insert(0, 10)).await;
    let leader = c.wait_leader().await;
    // leader par barrier ke baad padha hua data har acknowledged write ko dekhta hai
    let rows = strong_read(&c, leader, "kw_get id kw_from t;")
        .await
        .unwrap();
    assert_eq!(rows.len(), 10);
    // follower par barrier mana, aur leader ka pata deta hai
    c.wait_rows("kw_get id kw_from t;", 10).await;
    let follower = c.members.iter().find(|m| m.id != leader).unwrap();
    match follower.node.read_barrier().await.unwrap_err() {
        ProposeError::NotLeader { leader_id, .. } => assert_eq!(leader_id, Some(leader)),
        e => panic!("{e:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn partitioned_old_leader_is_stale_for_eventual_and_refused_for_strong() {
    let c = Cluster::new(3, fast_opts()).await;
    c.write(CREATE).await;
    c.write(&insert(0, 10)).await;
    c.wait_rows("kw_get id kw_from t;", 10).await;
    let old = c.wait_leader().await;
    // purane leader ko baaki se kaat do; baaki do naya leader chun kar 5 rows aur likhte hain
    {
        let mut iso = c.net.isolated.lock().unwrap();
        iso.insert(c.member(old).addr.clone());
    }
    let end = Instant::now() + Duration::from_secs(20);
    let new = loop {
        if let Some(m) = c.members.iter().find(|m| m.id != old && m.node.is_leader()) {
            break m.id;
        }
        assert!(Instant::now() < end, "naya leader nahi bana");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    // Election abhi settle ho rahi ho sakti hai: transient NotLeader par thoda ruk kar dobara (asli client bhi yahi karta).
    let ops = c.ops(&insert(10, 15));
    let end = Instant::now() + Duration::from_secs(20);
    let mut new = new;
    loop {
        match c.member(new).node.propose(ops.clone()).await {
            Ok(r) => {
                assert!(r.error.is_none());
                break;
            }
            Err(_) => {
                assert!(Instant::now() < end, "naye leader par write nahi hua");
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Some(m) = c.members.iter().find(|m| m.id != old && m.node.is_leader()) {
                    new = m.id;
                }
            }
        }
    }
    // naya leader: STRONG read 15 rows dekhta hai (barrier bhi transient error par dobara)
    let fresh = loop {
        match strong_read(&c, new, "kw_get id kw_from t;").await {
            Ok(rows) => break rows,
            Err(e) => {
                assert!(
                    Instant::now() < end,
                    "naye leader par STRONG read nahi hua: {e:?}"
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Some(m) = c.members.iter().find(|m| m.id != old && m.node.is_leader()) {
                    new = m.id;
                }
            }
        }
    };
    assert_eq!(fresh.len(), 15);
    // purana node: EVENTUAL (local) read abhi 10 hi dikhata hai = stale
    assert_eq!(c.read(old, "kw_get id kw_from t;").len(), 10);
    // ... aur STRONG read mana: majority nahi mili, stale data kabhi "strong" ban kar nahi jaata
    let t = tokio::time::timeout(Duration::from_secs(30), c.member(old).node.read_barrier())
        .await
        .expect("barrier atak gaya");
    assert!(t.is_err(), "kata hua purana leader STRONG read de gaya");
}
