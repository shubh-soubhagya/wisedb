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
use wisedb_server::auth::read_token_file;
use wisedb_server::tls;
use wisedb_server::{secured, GrpcTransport, SessionLimits, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const USAGE: &str = "use: wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang <file.lang.toml>] [--id N --peers 1=host:port,2=host:port,...] [--session-idle-secs 300] [--txn-max-secs 300] [--auth-token-file <file>] [--insecure] [--tls-cert <pem> --tls-key <pem>] [--tls-ca <pem>]";

// Chhota flag parser (bahari crate ki zaroorat nahi): `--naam value` jodiyan.
fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

// "1=host:port,2=..." -> {1: "http://host:port", ...} (TLS par `https://`)
fn parse_peers(s: &str, scheme: &str) -> Result<BTreeMap<u64, String>, String> {
    let mut out = BTreeMap::new();
    for part in s.split(',').filter(|p| !p.is_empty()) {
        let (id, addr) = part
            .split_once('=')
            .ok_or_else(|| format!("peer `{part}`: `id=host:port` chahiye"))?;
        let id: u64 = id
            .parse()
            .map_err(|_| format!("peer id `{id}` number nahi"))?;
        out.insert(id, format!("{scheme}://{addr}"));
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
    // TLS: server cert+key dono ya koi nahi. Cluster mein peers `https://` aur `--tls-ca` se verify hote hain.
    let tls_cert = arg(&args, "--tls-cert");
    let tls_key = arg(&args, "--tls-key");
    let server_tls = match (&tls_cert, &tls_key) {
        (Some(c), Some(k)) => Some(tls::server_config(
            std::path::Path::new(c),
            std::path::Path::new(k),
        )?),
        (None, None) => None,
        _ => return Err("--tls-cert aur --tls-key saath dene hain".into()),
    };
    let client_tls = arg(&args, "--tls-ca")
        .map(|p| tls::client_config(std::path::Path::new(&p)))
        .transpose()?;
    if server_tls.is_some() != client_tls.is_some() && arg(&args, "--peers").is_some() {
        return Err(
            "cluster mein TLS ke liye --tls-cert/--tls-key aur --tls-ca teeno chahiye".into(),
        );
    }
    let scheme = if server_tls.is_some() {
        "https"
    } else {
        "http"
    };
    let peers = arg(&args, "--peers")
        .map(|p| parse_peers(&p, scheme))
        .transpose()?;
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
    let addr: std::net::SocketAddr = addr.parse().map_err(|e| format!("addr: {e}"))?;
    // Auth: token file se. Bina token ke sirf loopback par chalne dete hain (network par khula DB nahi), jab tak
    // `--insecure` na ho.
    let token = match arg(&args, "--auth-token-file") {
        Some(p) => Some(read_token_file(std::path::Path::new(&p))?),
        None => None,
    };
    let insecure = args.iter().any(|a| a == "--insecure");
    if token.is_none() {
        if !addr.ip().is_loopback() && !insecure {
            return Err(format!(
                "{addr}: loopback nahi hai aur --auth-token-file nahi diya. Token do, ya (khatre ke saath) --insecure"
            ));
        }
        eprintln!("CHETAVNI: auth band hai, jo bhi {addr} tak pahunch sakta hai data padh/badal sakta hai");
    }
    if token.is_some() && server_tls.is_none() && !addr.ip().is_loopback() {
        eprintln!("CHETAVNI: TLS band hai, token aur data network par plaintext jaate hain");
    }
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
                let transport: Arc<dyn Transport> =
                    Arc::new(GrpcTransport::with_security(token.clone(), client_tls));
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
        let mut builder = tonic::transport::Server::builder();
        if let Some(t) = server_tls {
            builder = builder.tls_config(t).map_err(|e| e.to_string())?;
        }
        builder
            .add_service(secured(svc, token))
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
