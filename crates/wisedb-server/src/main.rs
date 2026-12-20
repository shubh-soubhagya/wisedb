//! `wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang lang/wisedb.lang.toml]`
//!
//! Cluster mode: `--id 1 --peers 1=127.0.0.1:7878,2=127.0.0.1:7879,3=127.0.0.1:7880`. Sabse chhote id wala node
//! cluster `initialize` karta hai (pehli baar). Data `<dir>/db`, Raft log `<dir>/raft`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_raft::{NodeOptions, RaftNode, Transport};
use wisedb_server::{GrpcTransport, SessionLimits, WiseDbServer, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const USAGE: &str = "use: wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang <file.lang.toml>] [--id N --peers 1=host:port,2=host:port,...] [--session-idle-secs 300] [--txn-max-secs 300]";

// Chhota flag parser (bahari crate ki zaroorat nahi): `--naam value` jodiyan.
fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

// "1=host:port,2=..." -> {1: "http://host:port", ...}
fn parse_peers(s: &str) -> Result<BTreeMap<u64, String>, String> {
    let mut out = BTreeMap::new();
    for part in s.split(',').filter(|p| !p.is_empty()) {
        let (id, addr) = part
            .split_once('=')
            .ok_or_else(|| format!("peer `{part}`: `id=host:port` chahiye"))?;
        let id: u64 = id
            .parse()
            .map_err(|_| format!("peer id `{id}` number nahi"))?;
        out.insert(id, format!("http://{addr}"));
    }
    Ok(out)
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = PathBuf::from(arg(&args, "--data").ok_or(USAGE)?);
    let lang_path = arg(&args, "--lang").unwrap_or_else(|| "lang/wisedb.lang.toml".into());
    let text = std::fs::read_to_string(&lang_path).map_err(|e| format!("{lang_path}: {e}"))?;
    let lang = Arc::new(Language::from_toml(&text).map_err(|e| format!("{lang_path}: {e}"))?);
    let id: Option<u64> = arg(&args, "--id")
        .map(|s| {
            s.parse()
                .map_err(|_| "--id number hona chahiye".to_string())
        })
        .transpose()?;
    let peers = arg(&args, "--peers").map(|p| parse_peers(&p)).transpose()?;
    if id.is_some() != peers.is_some() {
        return Err("--id aur --peers saath dene hain".into());
    }
    // Cluster mode mein data aur raft log alag subdirectories mein.
    let (db_dir, cluster) = match (id, &peers) {
        (Some(id), Some(p)) => {
            if !p.contains_key(&id) {
                return Err(format!("--peers mein apna id {id} nahi"));
            }
            (data.join("db"), Some((id, p.clone())))
        }
        _ => (data.clone(), None),
    };
    std::fs::create_dir_all(&db_dir).map_err(|e| format!("{}: {e}", db_dir.display()))?;
    let addr = match (&cluster, arg(&args, "--addr")) {
        (_, Some(a)) => a,
        (Some((id, p)), None) => p[id].trim_start_matches("http://").to_string(),
        (None, None) => "127.0.0.1:7878".into(),
    };
    let engine =
        MvccDb::open(&db_dir).map_err(|e| format!("data dir {}: {e}", db_dir.display()))?;
    let mgr = TxnManager::open(Arc::new(engine)).map_err(|e| e.to_string())?;
    let exec = Arc::new(Executor::new(ModelDb::new(mgr)));
    let addr = addr.parse().map_err(|e| format!("addr: {e}"))?;
    // Session seemayein: gayab client ki khuli transaction GC rokti hai, isliye idle TTL aur txn ki adhiktam umar.
    let secs = |name: &str, default: u64| -> Result<std::time::Duration, String> {
        match arg(&args, name) {
            None => Ok(std::time::Duration::from_secs(default)),
            Some(v) => match v.parse::<u64>() {
                Ok(n) if n > 0 => Ok(std::time::Duration::from_secs(n)),
                _ => Err(format!("{name}: 1 ya zyada seconds chahiye")),
            },
        }
    };
    let limits = SessionLimits {
        idle_ttl: secs("--session-idle-secs", 300)?,
        max_txn_age: secs("--txn-max-secs", 300)?,
    };
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let svc = match cluster {
            None => WiseDbService::with_limits(
                Arc::try_unwrap(lang).map_err(|_| "lang shared".to_string())?,
                Arc::try_unwrap(exec).map_err(|_| "exec shared".to_string())?,
                limits,
            ),
            Some((id, peers)) => {
                let transport: Arc<dyn Transport> = Arc::new(GrpcTransport::new());
                let node = RaftNode::start(
                    id,
                    &data,
                    Arc::clone(&exec),
                    transport,
                    NodeOptions::default(),
                )
                .await?;
                // Sabse chhote id wala node (pehli baar) cluster banata hai; baaki replication se seekhte hain.
                if peers.keys().next() == Some(&id) {
                    let node = Arc::clone(&node);
                    let members = peers.clone();
                    tokio::spawn(async move {
                        if !node.is_initialized().await.unwrap_or(true) {
                            match node.initialize(members).await {
                                Ok(()) => println!("cluster initialize hua"),
                                Err(e) => eprintln!("initialize fail: {e}"),
                            }
                        }
                    });
                }
                WiseDbService::clustered_with_limits(lang, exec, node, limits)
            }
        };
        println!(
            "wisedb-server sunn raha hai: {addr} (data: {})",
            data.display()
        );
        tonic::transport::Server::builder()
            .add_service(WiseDbServer::new(svc))
            .serve_with_shutdown(addr, async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .map_err(|e| e.to_string())
    })
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
