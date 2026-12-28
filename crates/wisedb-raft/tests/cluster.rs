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
use wisedb_storage::{Db, DbOptions, MvccDb};
use wisedb_txn::TxnManager;

// ---- in-process network
#[derive(Default)]
struct Net {
    nodes: Mutex<HashMap<String, Arc<RaftNode>>>,
    // Partition: in addresses ka network kata hua hai (inke aane-jaane wale sab RPC fail).
    isolated: Mutex<HashSet<String>>,
    // In addresses tak leader ka `append` (heartbeat bhi) nahi pahunchta; baaki sab RPC chalte hain.
    deaf: Mutex<HashSet<String>>,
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
        } || (kind == "append" && self.0.deaf.lock().unwrap().contains(&addr));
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
        ..NodeOptions::default()
    }
}

async fn start_member(net: &Arc<Net>, id: u64, dir: &Path, opts: &NodeOptions) -> Member {
    // `WISEDB_TEST_NOWAL=1`: yahi saare tests state machine ka WAL band karke (Day 69).
    let options = DbOptions {
        wal_disabled: std::env::var_os("WISEDB_TEST_NOWAL").is_some(),
        ..DbOptions::default()
    };
    let engine = MvccDb::new(Db::open_with_options(dir.join("data"), options).unwrap());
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
                Err(ProposeError::NotLeader { .. })
                | Err(ProposeError::Raft(_))
                | Err(ProposeError::Unknown(_)) => {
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
        // Purana engine band hona chahiye warna directory lock/files khuli rahengi. `shutdown` ke baad raft ke tasks ke
        // paas kuch nahi; bacha ho sakta hai sirf raaste wala RPC (`MemTransport` ka future `RaftNode` pakadta hai).
        // Tay samay ki neend ke bajaye wahi shart dekho, aur na poori ho to batao ki kisne pakda hai.
        let old = self.members.remove(idx);
        let (node, exec) = (Arc::downgrade(&old.node), Arc::downgrade(&old.exec));
        drop(old);
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            // Ginti 0 hone ke baad bhi kisi aur thread par drop chal raha ho sakta hai, isliye lock bhi aazma kar dekho.
            let free = node.strong_count() == 0
                && exec.strong_count() == 0
                && MvccDb::open(dir.join("data")).is_ok();
            if free {
                break;
            }
            assert!(
                Instant::now() < end,
                "node {id} ka database nahi chhoota: RaftNode refs {}, Executor refs {}",
                node.strong_count(),
                exec.strong_count()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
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

// Apply batching (Day 35): ek-saath 80 writes; leader par entries batches mein apply hoti hain, aur teeno nodes mein
// state bilkul identical (har entry ka apna atomic apply, order wahi).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_writes_with_batch_apply_leave_three_nodes_identical() {
    let c = Cluster::new(3, fast_opts()).await;
    assert!(c.write(CREATE).await.error.is_none());
    let writes = (0..80).map(|i| {
        let c = &c;
        async move {
            c.write(&format!("kw_put t ( id, v ) kw_rows ({i}, 'v{i}');"))
                .await
        }
    });
    let results = futures_util::future::join_all(writes).await;
    assert!(results.iter().all(|r| r.error.is_none()));
    c.wait_rows("kw_get id kw_from t;", 80).await;
    let a = c.read(1, "kw_get kw_all kw_from t;");
    assert_eq!(a, c.read(2, "kw_get kw_all kw_from t;"));
    assert_eq!(a, c.read(3, "kw_get kw_all kw_from t;"));
    // Kam se kam ek node par batch 1 se bada bana (kul entries > batches).
    let batched = c.members.iter().any(|m| {
        let (b, e) = m.node.apply_stats();
        b < e
    });
    assert!(batched, "kisi node par batch nahi bana");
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
    // Sirf ginti nahi: dobara bani state teenon par bilkul wahi (WAL band ho to ye Raft log se bani hai).
    let a = c.read(1, "kw_get kw_all kw_from t;");
    assert_eq!(a, c.read(2, "kw_get kw_all kw_from t;"));
    assert_eq!(a, c.read(3, "kw_get kw_all kw_from t;"));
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

// Ek follower ko kuch der heartbeat na mile (CPU / disk atakne jaisa) to wo akela leader ko nahi gira sakta: pre-vote mein
// baaki nodes mana karte hain aur term nahi badhta. Bina pre-vote ke wo term badha leta, aur heartbeat wapas aate hi
// leader `HigherVote` dekh kar gaddi chhod deta.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_follower_that_misses_heartbeats_does_not_unseat_the_leader() {
    let c = Cluster::new(3, fast_opts()).await;
    assert!(c.write(CREATE).await.error.is_none());
    c.wait_rows("kw_get id kw_from t;", 0).await;
    let leader = c.wait_leader().await;
    let follower = c.members.iter().find(|m| m.id != leader).unwrap();
    let term = |id: u64| {
        let m = c.member(id).node.raft().metrics();
        let t = m.borrow_watched().current_term;
        t
    };
    let before = term(leader);

    c.net.deaf.lock().unwrap().insert(follower.addr.clone());
    // Lease (600) + election timeout (600 tak) se kaafi zyada: follower kai baar koshish karta hai.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(term(follower.id), before, "follower ne term badha diya");
    c.net.deaf.lock().unwrap().clear();

    // Heartbeat wapas: leader wahi, term wahi.
    tokio::time::sleep(Duration::from_secs(1)).await;
    for m in &c.members {
        assert_eq!(m.node.leader().map(|l| l.0), Some(leader), "node {}", m.id);
        assert_eq!(term(m.id), before, "node {}", m.id);
    }
    assert!(c.write(&insert(0, 5)).await.error.is_none());
    c.wait_rows("kw_get id kw_from t;", 5).await;
}

// Kata hua leader entry apne log mein le leta hai; naya leader use hata deta hai. Aise write ko `NotLeader` ("pakka nahi
// laga, dobara bhejo") nahi kehna: entry doosre node tak pahunch chuki hoti to wo commit bhi ho sakti thi.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_discarded_by_a_new_leader_is_unknown_not_refused() {
    let c = Cluster::new(3, fast_opts()).await;
    c.write(CREATE).await;
    c.wait_rows("kw_get id kw_from t;", 0).await;
    let old = c.wait_leader().await;
    let last_log = |id: u64| {
        let m = c.member(id).node.raft().metrics();
        let l = m.borrow_watched().last_log_index;
        l
    };
    let before = last_log(old);
    c.net
        .isolated
        .lock()
        .unwrap()
        .insert(c.member(old).addr.clone());
    let node = Arc::clone(&c.member(old).node);
    let ops = c.ops(&insert(0, 1));
    let lost = tokio::spawn(async move { node.propose(ops).await });
    let end = Instant::now() + Duration::from_secs(20);
    while last_log(old) == before {
        assert!(
            Instant::now() < end,
            "entry purane leader ke log mein nahi gayi"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Baaki do naya leader chunte hain (uski pehli entry usi index par aati hai).
    while !c.members.iter().any(|m| m.id != old && m.node.is_leader()) {
        assert!(Instant::now() < end, "naya leader nahi bana");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    c.net.isolated.lock().unwrap().clear();
    let got = tokio::time::timeout(Duration::from_secs(20), lost)
        .await
        .expect("purana propose atak gaya")
        .unwrap();
    assert!(matches!(got, Err(ProposeError::Unknown(_))), "{got:?}");
}

// ---- Day 27: chaos
// Chhota deterministic random (seed se): failure dobara chalane ke liye seed print hota hai.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

// Is member ki local table ke saare id (table abhi apply na hui ho to khaali).
fn local_ids(c: &Cluster, id: u64) -> std::collections::BTreeSet<i64> {
    let op = c.lang.parse("kw_get id kw_from t;").unwrap();
    match c.member(id).exec.execute(&mut Session::new(), op) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .into_iter()
            .filter_map(|r| match r.first() {
                Some(Datum::Int(i)) => Some(*i),
                _ => None,
            })
            .collect(),
        _ => Default::default(),
    }
}

async fn chaos_once(seed: u64) {
    let mut rng = Rng(seed);
    let mut c = Cluster::new(3, fast_opts()).await;
    c.write(CREATE).await;
    let mut acked: std::collections::BTreeSet<i64> = Default::default(); // jin ka Ok mila
    let mut maybe: std::collections::BTreeSet<i64> = Default::default(); // timeout/error: laga ya nahi, pata nahi
    let mut next_id = 0i64;
    // Ek waqt mein sirf ek node kharab (isolated ya band) = majority hamesha zinda.
    let mut fault: Option<(u64, bool)> = None; // (node, was_killed)
    for round in 0..10 {
        // fault badlo: kharab ho to theek karo, warna ek node kharab karo
        match fault.take() {
            Some((id, true)) => c.restart(id).await,
            Some((id, false)) => {
                let a = c.member(id).addr.clone();
                c.net.isolated.lock().unwrap().remove(&a);
            }
            None => {
                let id = 1 + rng.next() % 3;
                if rng.next().is_multiple_of(2) {
                    c.kill(id).await;
                    fault = Some((id, true));
                } else {
                    let a = c.member(id).addr.clone();
                    c.net.isolated.lock().unwrap().insert(a);
                    fault = Some((id, false));
                }
            }
        }
        // is round ke writes: koi bhi zinda member ko (leader na ho to NotLeader, kata leader to timeout)
        for _ in 0..6 {
            let up: Vec<u64> = c
                .members
                .iter()
                .filter(|m| c.is_up(m))
                .map(|m| m.id)
                .collect();
            // Zyada-tar jo node khud ko leader maanta ho (kata hua purana leader bhi, jo timeout dega); warna random.
            let leaders: Vec<u64> = up
                .iter()
                .copied()
                .filter(|i| c.member(*i).node.is_leader())
                .collect();
            let pool = if leaders.is_empty() { &up } else { &leaders };
            let target = pool[(rng.next() % pool.len() as u64) as usize];
            let id = next_id;
            next_id += 1;
            let ops = c.ops(&format!("kw_put t ( id, v ) kw_rows ({id}, 'v{id}');"));
            let node = Arc::clone(&c.member(target).node);
            match tokio::time::timeout(Duration::from_secs(4), node.propose(ops)).await {
                Ok(Ok(r)) if r.error.is_none() => {
                    acked.insert(id);
                }
                Ok(Err(ProposeError::NotLeader { .. })) => {} // saaf inkaar: pakka nahi laga
                _ => {
                    maybe.insert(id);
                }
            }
        }
        // Linearizability: jis node ka STRONG barrier paas ho, wo har acked id dekhe.
        for m in c.members.iter().filter(|m| c.is_up(m)) {
            let b = tokio::time::timeout(Duration::from_secs(5), m.node.read_barrier()).await;
            if let Ok(Ok(())) = b {
                let have = local_ids(&c, m.id);
                let missing: Vec<_> = acked.difference(&have).collect();
                assert!(
                    missing.is_empty(),
                    "seed {seed} round {round}: node {} ka STRONG read acked writes {missing:?} nahi dekh paya",
                    m.id
                );
            }
        }
    }
    // sab theek karo
    match fault.take() {
        Some((id, true)) => c.restart(id).await,
        Some((id, false)) => {
            let a = c.member(id).addr.clone();
            c.net.isolated.lock().unwrap().remove(&a);
        }
        None => {}
    }
    c.wait_leader().await;
    c.write("kw_put t ( id, v ) kw_rows (1000000, 'end');")
        .await;
    acked.insert(1_000_000);
    // teeno converge karein
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let sets: Vec<_> = (1..=3).map(|i| local_ids(&c, i)).collect();
        if sets[0] == sets[1] && sets[1] == sets[2] && acked.is_subset(&sets[0]) {
            // koi anjaani row nahi: har row ya acked ya maybe
            let extra: Vec<_> = sets[0]
                .iter()
                .filter(|i| !acked.contains(i) && !maybe.contains(i))
                .collect();
            assert!(extra.is_empty(), "seed {seed}: anjaani rows {extra:?}");
            eprintln!(
                "chaos seed {seed}: acked={} maybe={} final_rows={}",
                acked.len(),
                maybe.len(),
                sets[0].len()
            );
            return;
        }
        assert!(
            Instant::now() < end,
            "seed {seed}: converge nahi hua; acked={} sets={:?}",
            acked.len(),
            sets.iter().map(|s| s.len()).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chaos_kill_and_partition_never_lose_acked_writes() {
    for seed in [0x9E3779B97F4A7C15u64, 12345, 777] {
        chaos_once(seed).await;
    }
}
