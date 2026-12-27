//! Day 68: snapshot files ke tukdon mein. Naya node, tooti / kharab transfer, purana node, dushman jaisa peer, aur transfer
//! ke dauran heartbeats.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openraft::async_runtime::watch::WatchReceiver;
use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_raft::{BoxFut, NodeOptions, ProposeError, RaftNode, SnapshotStats, Transport};
use wisedb_storage::{Db, DbOptions, MvccDb};
use wisedb_txn::TxnManager;

// Message ke saath kya karna hai.
enum Act {
    Pass(Vec<u8>),
    Fail(&'static str),
    Slow(Vec<u8>, Duration),
    // Jab tak ginti itni na ho jaaye, roke rakho.
    HoldUntil(Vec<u8>, Arc<AtomicUsize>, usize),
}

// (kisko, kind, payload)
type Hook = Arc<dyn Fn(&str, &str, Vec<u8>) -> Act + Send + Sync>;

#[derive(Default)]
struct Net {
    nodes: Mutex<HashMap<String, Arc<RaftNode>>>,
    hook: Mutex<Option<Hook>>,
}

struct MemTransport(Arc<Net>);

impl Transport for MemTransport {
    fn call(
        &self,
        addr: String,
        kind: &'static str,
        payload: Vec<u8>,
    ) -> BoxFut<Result<Vec<u8>, String>> {
        let node = self.0.nodes.lock().unwrap().get(&addr).cloned();
        let hook = self.0.hook.lock().unwrap().clone();
        Box::pin(async move {
            let act = hook.map_or_else(
                || Act::Pass(payload.clone()),
                |h| h(&addr, kind, payload.clone()),
            );
            let payload = match act {
                Act::Pass(p) => p,
                Act::Fail(why) => return Err(why.into()),
                Act::Slow(p, d) => {
                    tokio::time::sleep(d).await;
                    p
                }
                Act::HoldUntil(p, count, n) => {
                    while count.load(Ordering::SeqCst) < n {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    p
                }
            };
            match node {
                None => Err(format!("{addr} band hai")),
                Some(n) => n.handle_rpc(kind, &payload).await,
            }
        })
    }
}

struct Node {
    id: u64,
    addr: String,
    dir: PathBuf,
    exec: Arc<Executor>,
    raft: Arc<RaftNode>,
}

impl Node {
    fn stats(&self) -> SnapshotStats {
        self.raft.snapshot_stats()
    }
}

fn lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

fn opts() -> NodeOptions {
    NodeOptions {
        election_min_ms: 300,
        election_max_ms: 600,
        heartbeat_ms: 60,
        snapshot_every: 20,
        keep_after_snapshot: 5,
        snapshot_chunk: 2048,
        ..NodeOptions::default()
    }
}

// Chhote MemTables: thode data mein bhi kai SSTables aur levels.
fn storage() -> DbOptions {
    DbOptions {
        memtable_size_limit: 16 << 10,
        target_file_size: 16 << 10,
        l1_bytes: 64 << 10,
        ..DbOptions::default()
    }
}

async fn start(net: &Arc<Net>, id: u64, dir: &Path, opts: &NodeOptions) -> Node {
    let engine = MvccDb::new(Db::open_with_options(dir.join("data"), storage()).unwrap());
    let mgr = TxnManager::open(Arc::new(engine)).unwrap();
    let exec = Arc::new(Executor::new(ModelDb::new(mgr)));
    let transport: Arc<dyn Transport> = Arc::new(MemTransport(Arc::clone(net)));
    let raft = RaftNode::start(id, dir, Arc::clone(&exec), transport, opts.clone())
        .await
        .unwrap();
    let addr = format!("node{id}");
    net.nodes
        .lock()
        .unwrap()
        .insert(addr.clone(), Arc::clone(&raft));
    Node {
        id,
        addr,
        dir: dir.to_path_buf(),
        exec,
        raft,
    }
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < end, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Cluster {
    root: TempDir,
    net: Arc<Net>,
    lang: Language,
    opts: NodeOptions,
    leader: Node,
}

impl Cluster {
    // Ek node ka cluster jismein `rows` rows (har ek ~200 bytes) hain, aur log itna purge ho chuka ki naya node sirf
    // snapshot se aa sakta hai.
    async fn filled(rows: usize, opts: NodeOptions) -> Self {
        let root = TempDir::new().unwrap();
        let net = Arc::new(Net::default());
        let leader = start(&net, 1, &root.path().join("n1"), &opts).await;
        leader
            .raft
            .initialize(BTreeMap::from([(1, leader.addr.clone())]))
            .await
            .unwrap();
        until("leader", || leader.raft.is_leader()).await;
        let c = Self {
            root,
            net,
            lang: lang(),
            opts,
            leader,
        };
        c.write("kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id );")
            .await;
        for from in (0..rows).step_by(20) {
            c.write(&insert(from, from + 20)).await;
        }
        // Delete aur TTL bhi: tombstones aur expiry snapshot ke saath jaani chahiye.
        c.write("kw_put t ( id, v ) kw_rows ( 1000001, 'ttl' ) kw_ttl 100000;")
            .await;
        let raft = Arc::clone(&c.leader.raft);
        until("leader ne log purge nahi kiya", || {
            raft.raft()
                .metrics()
                .borrow_watched()
                .purged
                .is_some_and(|p| p.index >= 10)
        })
        .await;
        c
    }

    async fn write(&self, text: &str) {
        write_to(&self.leader.raft, &self.lang, text).await;
    }

    async fn node(&self, id: u64) -> Node {
        start(
            &self.net,
            id,
            &self.root.path().join(format!("n{id}")),
            &self.opts,
        )
        .await
    }

    async fn join(&self, n: &Node) {
        self.leader
            .raft
            .add_learner(n.id, n.addr.clone())
            .await
            .unwrap();
    }

    fn hook(&self, h: impl Fn(&str, &str, Vec<u8>) -> Act + Send + Sync + 'static) {
        *self.net.hook.lock().unwrap() = Some(Arc::new(h));
    }
}

async fn write_to(node: &RaftNode, lang: &Language, text: &str) {
    let r = node
        .propose(lang.parse_script(text).unwrap())
        .await
        .unwrap();
    assert!(r.error.is_none(), "{:?}", r.error);
}

// Leader mare abhi hi: dono ek saath khade hon to pehla leader turant hat sakta hai, tab client ki tarah dobara. (Dono
// statements dobara chalane par bhi wahi nateeja dete hain.) Baaki har jagah `write_to` ek hi koshish karta hai.
async fn write_after_failover(nodes: [&Node; 2], lang: &Language, text: &str) {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(n) = nodes.iter().find(|n| n.raft.is_leader()) {
            match n.raft.propose(lang.parse_script(text).unwrap()).await {
                Ok(r) => {
                    assert!(r.error.is_none(), "{:?}", r.error);
                    return;
                }
                Err(ProposeError::NotLeader { .. }) => {}
                Err(e) => panic!("{e}"),
            }
        }
        assert!(Instant::now() < end, "naye leader par write nahi hui");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn insert(from: usize, to: usize) -> String {
    let rows: Vec<String> = (from..to)
        .map(|i| format!("( {i}, '{i}-{}' )", "abcdefghij".repeat(20)))
        .collect();
    format!("kw_put t ( id, v ) kw_rows {};", rows.join(", "))
}

// Poora model data (expiry samet).
fn data(n: &Node) -> Vec<(Vec<u8>, Vec<u8>, u64)> {
    n.exec.db().dump_data_at(b"raft.applied", 0).unwrap().0
}

async fn same_data(a: &Node, b: &Node) {
    until("data barabar nahi hua", || data(a) == data(b)).await;
}

fn count(n: &Node) -> Option<usize> {
    let op = lang().parse("kw_get id kw_from t;").unwrap();
    match n.exec.execute(&mut Session::new(), op) {
        Ok(QueryResult::Rows { rows, .. }) => Some(rows.len()),
        _ => None,
    }
}

// `snap/` ke andar bache folder.
fn leftovers(n: &Node) -> Vec<String> {
    std::fs::read_dir(n.dir.join("data").join("snap"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_node_joins_by_snapshot_and_can_become_leader() {
    let c = Cluster::filled(1500, opts()).await;
    let mut two = c.node(2).await;
    let three = c.node(3).await;
    c.join(&two).await;
    c.join(&three).await;
    same_data(&c.leader, &two).await;
    same_data(&c.leader, &three).await;
    assert_eq!(two.stats().installed, 1);
    // Sach mein tukdon mein: 300 KB+ data, 2 KB ke tukde.
    assert!(two.stats().chunks_received > 100, "{:?}", two.stats());
    assert_eq!(count(&two), Some(1501));

    // Snapshot se bana node leader ban kar sahi aage badhta hai (ts, marker, membership, log).
    c.leader
        .raft
        .add_voters(BTreeSet::from([2, 3]))
        .await
        .unwrap();
    c.write(&insert(5000, 5020)).await;
    c.net.nodes.lock().unwrap().remove("node1");
    c.leader.raft.shutdown().await.unwrap();
    until("naya leader", || {
        two.raft.is_leader() || three.raft.is_leader()
    })
    .await;
    write_after_failover([&two, &three], &c.lang, &insert(6000, 6020)).await;
    write_after_failover(
        [&two, &three],
        &c.lang,
        "kw_del kw_from t kw_when id == 5000;",
    )
    .await;
    same_data(&two, &three).await;
    assert_eq!(count(&two), Some(1501 + 39));

    // Restart: install hua data aur uske baad ki entries dono pakki.
    let want = data(&two);
    let dir = two.dir.clone();
    c.net.nodes.lock().unwrap().remove("node2");
    two.raft.shutdown().await.unwrap();
    drop(two);
    let end = Instant::now() + Duration::from_secs(20);
    two = loop {
        // Band Raft ke tasks database ka lock chhodne mein thoda waqt le sakte hain.
        if Db::open_with_options(dir.join("data"), storage()).is_ok() {
            break start(&c.net, 2, &dir, &c.opts).await;
        }
        assert!(Instant::now() < end, "database ka lock nahi chhoota");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    same_data(&two, &three).await;
    assert_eq!(data(&two), want);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_transfer_resumes_and_half_data_is_never_visible() {
    let c = Cluster::filled(1500, opts()).await;
    let two = c.node(2).await;
    // Har 60 tukdon ke baad connection toot-ta hai, teen baar.
    let (sent, breaks) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (s, b) = (Arc::clone(&sent), Arc::clone(&breaks));
    c.hook(move |_, kind, p| {
        if kind == "snap_chunk"
            && s.fetch_add(1, Ordering::SeqCst) % 60 == 59
            && b.load(Ordering::SeqCst) < 3
        {
            b.fetch_add(1, Ordering::SeqCst);
            return Act::Fail("connection toota (test)");
        }
        Act::Pass(p)
    });
    // Nazar: install se pehle table dikhni hi nahi chahiye, aur dikhe to poori.
    let stop = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (exec, stop) = (Arc::clone(&two.exec), Arc::clone(&stop));
        std::thread::spawn(move || {
            let l = lang();
            let mut seen = BTreeSet::new();
            while !stop.load(Ordering::SeqCst) {
                let op = l.parse("kw_get id kw_from t;").unwrap();
                if let Ok(QueryResult::Rows { rows, .. }) = exec.execute(&mut Session::new(), op) {
                    seen.insert(rows.len());
                }
            }
            seen
        })
    };
    c.join(&two).await;
    same_data(&c.leader, &two).await;
    stop.store(true, Ordering::SeqCst);
    let seen = watcher.join().unwrap();
    assert!(
        seen.iter().all(|n| *n == 1501),
        "aadha data dikha: {seen:?}"
    );
    assert_eq!(breaks.load(Ordering::SeqCst), 3);
    assert_eq!(two.stats().installed, 1);
    // Poori ho chuki files dobara nahi gayi.
    assert!(c.leader.stats().files_reused > 0, "{:?}", c.leader.stats());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_corrupt_chunk_is_rejected_and_resent() {
    let c = Cluster::filled(600, opts()).await;
    let two = c.node(2).await;
    let n = Arc::new(AtomicUsize::new(0));
    let m = Arc::clone(&n);
    c.hook(move |_, kind, mut p| {
        // Data, offset aur file number: teeno jagah ek-ek bit.
        if kind == "snap_chunk" {
            let at = match m.fetch_add(1, Ordering::SeqCst) {
                10 => Some(p.len() - 1),
                40 => Some(14),
                70 => Some(9),
                _ => None,
            };
            if let Some(at) = at {
                p[at] ^= 1;
            }
        }
        Act::Pass(p)
    });
    c.join(&two).await;
    same_data(&c.leader, &two).await;
    assert_eq!(two.stats().installed, 1);
    let (sent, got) = (c.leader.stats().chunks_sent, two.stats().chunks_received);
    let tried = n.load(Ordering::SeqCst) as u64;
    assert_eq!(
        (sent, tried - got),
        (got, 3),
        "teeno kharab tukde thukraye gaye"
    );
}

// Lambi transfer ke dauran: leader wahi, writes chalti rahin, aur itna likhne par bhi ek hi snapshot kaafi (log ruka raha).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn heartbeats_and_writes_go_on_during_a_slow_transfer() {
    let c = Cluster::filled(600, opts()).await;
    let two = c.node(2).await;
    let three = c.node(3).await;
    c.join(&two).await;
    c.leader.raft.add_voters(BTreeSet::from([2])).await.unwrap();
    let term = c.leader.raft.raft().metrics().borrow_watched().current_term;
    // Itni writes ke beech do snapshot bante: log rokna na hota to node3 ke kaam ki entries ja chuki hoti. Ek tukda inke
    // hone tak ruka rehta hai, isliye transfer writes ko rokta to test yahin atak kar fail hota (machine kitni bhi tez ho).
    let enough = (c.opts.keep_after_snapshot + 2 * c.opts.snapshot_every) as usize + 1;
    let (written, chunks) = (Arc::new(AtomicUsize::new(0)), AtomicUsize::new(0));
    let seen = Arc::clone(&written);
    c.hook(move |to, kind, p| {
        if to == "node3" && kind == "snap_chunk" {
            if chunks.fetch_add(1, Ordering::SeqCst) == 50 {
                return Act::HoldUntil(p, Arc::clone(&seen), enough);
            }
            return Act::Slow(p, Duration::from_millis(25));
        }
        Act::Pass(p)
    });
    let started = Instant::now();
    let joined = {
        let (raft, addr) = (Arc::clone(&c.leader.raft), three.addr.clone());
        tokio::spawn(async move { raft.add_learner(3, addr).await })
    };
    let mut at = 10_000;
    while !joined.is_finished() {
        tokio::time::timeout(Duration::from_secs(30), c.write(&insert(at, at + 1)))
            .await
            .expect("transfer ne write rok di");
        written.fetch_add(1, Ordering::SeqCst);
        at += 1;
    }
    joined.await.unwrap().unwrap();
    // Transfer election timeout (600 ms) se kaafi lamba tha, aur us dauran ka log purge ki seema se zyada.
    assert!(
        started.elapsed() > Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    let m = c.leader.raft.raft().metrics().borrow_watched().clone();
    assert_eq!(m.current_term, term, "transfer ke dauran election hua");
    assert!(c.leader.raft.is_leader());
    same_data(&c.leader, &three).await;
    assert_eq!(
        three.stats().installed,
        1,
        "log pehle hi kat gaya, dobara snapshot laga"
    );
    assert!(c.leader.stats().purge_deferred > 0);
    // Barabari ke baad log phir se kat-ta hai.
    let before = m.purged.map_or(0, |p| p.index);
    let raft = Arc::clone(&c.leader.raft);
    for i in 0..60 {
        c.write(&insert(at + i, at + i + 1)).await;
    }
    until("log purge phir shuru nahi hua", || {
        raft.raft()
            .metrics()
            .borrow_watched()
            .purged
            .is_some_and(|p| p.index > before + 20)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_node_still_gets_the_json_snapshot() {
    let c = Cluster::filled(600, opts()).await;
    let two = c.node(2).await;
    // Day 67 wala binary in kinds ko aise hi thukrata hai.
    c.hook(|_, kind, p| {
        if kind.starts_with("snap_") {
            return Act::Fail("anjaana rpc kind `snap_begin`");
        }
        Act::Pass(p)
    });
    c.join(&two).await;
    same_data(&c.leader, &two).await;
    assert_eq!(c.leader.stats().json_sent, 1);
    assert_eq!((two.stats().installed, two.stats().chunks_received), (1, 0));
    c.write(&insert(7000, 7020)).await;
    same_data(&c.leader, &two).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_abandoned_transfer_is_cleaned_up_on_both_sides() {
    let mut o = opts();
    o.snapshot_idle_ms = 400;
    let c = Cluster::filled(600, o).await;
    let two = c.node(2).await;
    c.hook(|_, kind, p| {
        if kind == "snap_end" {
            return Act::Fail("lene wala gaayab (test)");
        }
        Act::Pass(p)
    });
    let raft = Arc::clone(&c.leader.raft);
    let join = tokio::spawn(async move { raft.add_learner(2, "node2".into()).await });
    until("transfer shuru nahi hua", || {
        two.stats().chunks_received > 10
    })
    .await;
    join.abort();
    // Peer cluster se bahar: ab koi use nahi bhejta.
    c.net.nodes.lock().unwrap().remove("node2");
    until("lene wale ka folder pada hai", || {
        leftovers(&two).is_empty()
    })
    .await;
    assert_eq!(count(&two), None);
    c.leader.raft.shutdown().await.unwrap();
    until("bhejne wale ka folder pada hai", || {
        leftovers(&c.leader).is_empty()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leftovers_of_a_crash_are_removed_at_startup() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("n1");
    for junk in ["in-1/db", "out-2/ann"] {
        let d = dir.join("data/snap").join(junk);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("000001.sst"), b"aadha").unwrap();
    }
    let net = Arc::new(Net::default());
    let n = start(&net, 1, &dir, &opts()).await;
    assert!(leftovers(&n).is_empty());
}

// Peer ki koi bhi ulti-seedhi baat: saaf error, folder ke bahar kuch nahi, aur node chalta rahe.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hostile_snapshot_messages_change_nothing() {
    let c = Cluster::filled(600, opts()).await;
    let two = c.node(2).await;
    // Asli messages pakdo, par pahunchne mat do.
    let seen: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let s = Arc::clone(&seen);
    c.hook(move |_, kind, p| {
        if kind == "snap_begin" {
            s.lock().unwrap().push(p);
            return Act::Fail("test");
        }
        Act::Pass(p)
    });
    let raft = Arc::clone(&c.leader.raft);
    let join = tokio::spawn(async move { raft.add_learner(2, "node2".into()).await });
    until("snap_begin nahi aaya", || !seen.lock().unwrap().is_empty()).await;
    join.abort();
    let real: serde_json::Value = serde_json::from_slice(&seen.lock().unwrap()[0]).unwrap();
    let begin = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut v = real.clone();
        change(&mut v);
        serde_json::to_vec(&v).unwrap()
    };
    let files = |list: serde_json::Value| begin(&move |v| v["files"] = list.clone());
    let bad = [
        files(serde_json::json!([["../../../evil.sst", 5]])),
        files(serde_json::json!([["ann/../../evil.hnsw", 5]])),
        files(serde_json::json!([["LOCK", 5]])),
        files(serde_json::json!([["000001.sst", 5], ["000001.sst", 5]])),
        files(serde_json::json!([["000001.sst", 0]])),
        files(serde_json::json!([["CURRENT", 1u64 << 40]])),
        files(serde_json::json!([
            ["000001.sst", u64::MAX],
            ["000002.sst", 5]
        ])),
        files(
            (0..200_001)
                .map(|i| serde_json::json!([format!("{i:06}.sst"), 1]))
                .collect(),
        ),
        begin(&|v| v["version"] = 2.into()),
        b"{".to_vec(),
    ];
    for payload in &bad {
        assert!(two.raft.handle_rpc("snap_begin", payload).await.is_err());
    }
    assert!(leftovers(&two).is_empty(), "{:?}", leftovers(&two));

    // Sahi begin, phir galat tukde.
    let reply = two
        .raft
        .handle_rpc("snap_begin", &begin(&|_| {}))
        .await
        .unwrap();
    let session = serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["session"]
        .as_u64()
        .unwrap();
    let chunk = |session: u64, file: u32, offset: u64, data: &[u8]| {
        let mut m = vec![1u8];
        m.extend_from_slice(&session.to_le_bytes());
        m.extend_from_slice(&file.to_le_bytes());
        m.extend_from_slice(&offset.to_le_bytes());
        m.extend_from_slice(&crc32fast::hash(data).to_le_bytes());
        let mut crc = crc32fast::Hasher::new();
        crc.update(&m);
        crc.update(data);
        m.extend_from_slice(&crc.finalize().to_le_bytes());
        m.extend_from_slice(data);
        m
    };
    let size = real["files"][0][1].as_u64().unwrap() as usize;
    for m in [
        chunk(session + 1, 0, 0, b"x"),
        chunk(session, 9_999, 0, b"x"),
        chunk(session, 0, 7, b"x"),
        chunk(session, 0, 0, b""),
        chunk(session, 0, 0, &vec![0; size + 1]),
        chunk(session, 0, 0, &vec![0; (4 << 20) + 1]),
        // Size sahi, crc sahi, par SSTable hi nahi.
        chunk(session, 0, 0, &vec![0; size]),
        vec![1, 2, 3],
        Vec::new(),
    ] {
        assert!(two.raft.handle_rpc("snap_chunk", &m).await.is_err());
    }
    // Adhoora snapshot lagta nahi.
    let end = serde_json::to_vec(&serde_json::json!({ "session": session })).unwrap();
    assert!(two.raft.handle_rpc("snap_end", &end).await.is_err());
    assert_eq!(count(&two), None);
    assert!(two.raft.is_healthy());
    // Aur asli leader se ab bhi aa jaata hai.
    *c.net.hook.lock().unwrap() = None;
    c.join(&two).await;
    same_data(&c.leader, &two).await;
    let outside: Vec<_> = std::fs::read_dir(c.root.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(outside.len(), 2, "{outside:?}");
}

// Purane leader (chhota vote) ka snapshot nahi liya jaata: jawab mein apna vote.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_leader_cannot_push_a_snapshot() {
    let c = Cluster::filled(600, opts()).await;
    let two = c.node(2).await;
    let captured: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
    let s = Arc::clone(&captured);
    c.hook(move |_, kind, p| {
        if kind == "snap_begin" {
            s.lock().unwrap().get_or_insert_with(|| p.clone());
        }
        Act::Pass(p)
    });
    c.join(&two).await;
    same_data(&c.leader, &two).await;
    let mut old: serde_json::Value =
        serde_json::from_slice(captured.lock().unwrap().as_ref().unwrap()).unwrap();
    // Term 0 ka vote, aur aisa meta jo aage ka lagta hai.
    let text = old["vote"].to_string().replacen(":1", ":0", 1);
    old["vote"] = serde_json::from_str(&text).unwrap();
    let reply = two
        .raft
        .handle_rpc("snap_begin", &serde_json::to_vec(&old).unwrap())
        .await
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&reply).unwrap();
    assert!(reply["done"].is_object(), "{reply}");
    assert_ne!(reply["done"]["vote"], old["vote"]);
}

// Lene wale ki disk jawab de de: node zinda, data waisa hi, jagah khaali, aur agli koshish chal jaati hai.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disk_error_while_receiving_is_not_fatal() {
    let c = Cluster::filled(600, opts()).await;
    let two = c.node(2).await;
    let snap = two.dir.join("data").join("snap");
    let n = Arc::new(AtomicUsize::new(0));
    let m = Arc::clone(&n);
    c.hook(move |_, kind, p| {
        // Beech mein likhne ki jagah hi gayab.
        if kind == "snap_chunk" && m.fetch_add(1, Ordering::SeqCst) == 50 {
            for e in std::fs::read_dir(&snap).unwrap().flatten() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        Act::Pass(p)
    });
    c.join(&two).await;
    same_data(&c.leader, &two).await;
    assert!(two.raft.is_healthy());
    assert_eq!(two.stats().installed, 1);
}

// Jis node tak snapshot pahunchta hi nahi (band ho gaya) us par koshish chalti rehti hai. Us ke liye log rokna nahi: warna
// ek node ke band rehte leader ka log hamesha badhta jaata.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_peer_does_not_stop_the_log_purge() {
    let o = NodeOptions {
        snapshot_idle_ms: 600_000, // idle ke bharose paas na ho
        ..opts()
    };
    let c = Cluster::filled(600, o).await;
    let tries = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&tries);
    c.hook(move |_, kind, p| {
        if kind == "snap_begin" {
            n.fetch_add(1, Ordering::SeqCst);
            return Act::Fail("node band hai");
        }
        Act::Pass(p)
    });
    let two = c.node(2).await;
    let raft = Arc::clone(&c.leader.raft);
    let join = tokio::spawn(async move { raft.add_learner(2, "node2".into()).await });
    until("snapshot ki koshish nahi hui", || {
        tries.load(Ordering::SeqCst) > 0
    })
    .await;
    let purged = || {
        let m = c.leader.raft.raft().metrics().borrow_watched().clone();
        m.purged.map_or(0, |p| p.index)
    };
    let before = purged();
    for i in 0..60 {
        c.write(&insert(20_000 + i, 20_001 + i)).await;
    }
    until("band node ne log purge rok diya", || purged() > before + 20).await;
    // Node aakhir uthe to snapshot se hi, aur poora.
    *c.net.hook.lock().unwrap() = None;
    join.await.unwrap().unwrap();
    same_data(&c.leader, &two).await;
}
