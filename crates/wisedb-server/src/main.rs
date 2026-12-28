//! `wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang lang/wisedb.lang.toml]`
//!
//! Cluster mode: `--id 1 --peer-addr 127.0.0.1:9001 --peers 1=127.0.0.1:9001#127.0.0.1:7878,2=...,3=...`
//! (har entry `id=peer_addr#client_addr`). Sabse chhote id wala node cluster `initialize` karta hai (pehli baar).
//! Naya node baad mein: khaali `--data`, `--id 4 --addr .. --peer-addr .. --join <leader-peer-addr>`.
//! Data `<dir>/db`, Raft log `<dir>/raft`. Raft aur admin alag **peer port** par, client port par nahi.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use tokio_stream::wrappers::TcpListenerStream;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_raft::addr::join_addr;
use wisedb_raft::{NodeOptions, RaftNode, Transport};
use wisedb_server::auth::read_token_file;
use wisedb_server::memory::{default_budget, parse_bytes, storage_options as budget_options};
use wisedb_server::tls;
use wisedb_server::{
    default_max_inflight, join_cluster_watching, serve, storage_options, GrpcTransport,
    PeerListener, ServeConfig, ServeExit, ServiceConfig, SessionLimits, StreamConfig,
    WiseDbService, DEFAULT_MAX_TXN_BYTES, DEFAULT_WORK_MEM, STORAGE_USAGE,
};
use wisedb_storage::{Db, Durability, MemoryAccountant, MvccDb, SyncMode};
use wisedb_txn::TxnManager;

const USAGE: &str = "use: wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang <file.lang.toml>] [--id N --peer-addr host:port (--peers 1=peer#client,2=peer#client,... | --join <leader-peer-addr>)] [--peer-tls-cert <pem> --peer-tls-key <pem> --peer-tls-ca <pem>] [--apply-sync none|batch|every] [--durability strict|periodic] [--session-idle-secs 300] [--txn-max-secs 300] [--auth-token-file <file>] [--admin-token-file <file>] [--insecure] [--tls-cert <pem> --tls-key <pem>] [--request-timeout-secs 30] [--max-result-rows 100000] [--max-inflight cores*4] [--max-inflight-reads N] [--max-inflight-writes N] [--max-queued inflight*4] [--queue-timeout-ms 50] [--max-prepared 256] [--drain-secs 10] [--ann-max-delta 1000] [--memory-budget <RAM ka 50%>] [--work-mem 64M] [--max-txn-bytes 64M] [--lock-wait-ms 5000]";

// Chhota flag parser (bahari crate ki zaroorat nahi): `--naam value` jodiyan.
fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

// "1=peerhost:port#clienthost:port,2=..." -> {1: "<peer_scheme>://peerhost:port#<client_scheme>://clienthost:port", ...}
fn parse_peers(
    s: &str,
    peer_scheme: &str,
    client_scheme: &str,
) -> Result<BTreeMap<u64, String>, String> {
    let mut out = BTreeMap::new();
    for part in s.split(',').filter(|p| !p.is_empty()) {
        let (id, addrs) = part
            .split_once('=')
            .ok_or_else(|| format!("peer `{part}`: `id=peer_addr#client_addr` chahiye"))?;
        let id: u64 = id
            .parse()
            .map_err(|_| format!("peer id `{id}` number nahi"))?;
        let (peer, client) = addrs
            .split_once('#')
            .ok_or_else(|| format!("peer `{part}`: peer aur client address `#` se alag chahiye"))?;
        out.insert(
            id,
            join_addr(
                &format!("{peer_scheme}://{peer}"),
                &format!("{client_scheme}://{client}"),
            ),
        );
    }
    Ok(out)
}

// `--join` ka address: README jaisa khaali `host:port` ho to is node ki peer security wala scheme lagao.
fn join_target(addr: &str, peer_scheme: &str) -> String {
    if addr.contains("://") {
        addr.to_string()
    } else {
        format!("{peer_scheme}://{addr}")
    }
}

// "http://host:port" ya "https://host:port" se sirf "host:port".
fn bare(addr: &str) -> &str {
    addr.trim_start_matches("https://")
        .trim_start_matches("http://")
}

// Indexer 5 second se zyada peeche ho to har 30 second par log (operator ko pata chale). Db band hote hi thread khatam.
fn watch_ann_lag(db: std::sync::Weak<ModelDb>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(30));
        let Some(db) = db.upgrade() else { return };
        let st = db.ann_stats();
        if st.lag_ms > 5_000 {
            eprintln!(
                "ann indexer peeche hai: ann_delta_size={} indexer_lag_ms={}",
                st.delta, st.lag_ms
            );
        }
    });
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = || format!("{USAGE} {STORAGE_USAGE}");
    let data = PathBuf::from(arg(&args, "--data").ok_or_else(usage)?);
    let lang_path = arg(&args, "--lang").unwrap_or_else(|| "lang/wisedb.lang.toml".into());
    let text = std::fs::read_to_string(&lang_path).map_err(|e| format!("{lang_path}: {e}"))?;
    let lang = Arc::new(Language::from_toml(&text).map_err(|e| format!("{lang_path}: {e}"))?);
    let id: Option<u64> = arg(&args, "--id")
        .map(|s| {
            s.parse()
                .map_err(|_| "--id number hona chahiye".to_string())
        })
        .transpose()?;
    if arg(&args, "--tls-ca").is_some() {
        return Err("--tls-ca ab nahi: peers ke liye --peer-tls-cert/--peer-tls-key/--peer-tls-ca (mTLS) do".into());
    }
    // Client port ka TLS: server cert+key dono ya koi nahi.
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
    // Peer port ka mTLS: cert, key, ca teeno ya koi nahi. Server dusre node ka certificate bhi maangta hai.
    let peer_files = (
        arg(&args, "--peer-tls-cert"),
        arg(&args, "--peer-tls-key"),
        arg(&args, "--peer-tls-ca"),
    );
    let (peer_server_tls, peer_client_tls) = match &peer_files {
        (Some(c), Some(k), Some(ca)) => {
            let (c, k, ca) = (
                std::path::Path::new(c),
                std::path::Path::new(k),
                std::path::Path::new(ca),
            );
            (
                Some(tls::mtls_server_config(c, k, ca)?),
                Some(tls::mtls_client_config(c, k, ca)?),
            )
        }
        (None, None, None) => (None, None),
        _ => {
            return Err(
                "--peer-tls-cert, --peer-tls-key, --peer-tls-ca teeno saath dene hain".into(),
            )
        }
    };
    let client_scheme = if server_tls.is_some() {
        "https"
    } else {
        "http"
    };
    let peer_scheme = if peer_server_tls.is_some() {
        "https"
    } else {
        "http"
    };
    let peers = arg(&args, "--peers")
        .map(|p| parse_peers(&p, peer_scheme, client_scheme))
        .transpose()?;
    let join = arg(&args, "--join");
    if peers.is_some() && join.is_some() {
        return Err(
            "--peers (naya cluster) aur --join (maujooda cluster mein shamil) saath nahi".into(),
        );
    }
    if id.is_some() != (peers.is_some() || join.is_some()) {
        return Err("--id ke saath --peers ya --join chahiye (aur ulta)".into());
    }
    let cluster_mode = id.is_some();
    // Cluster mein data aur raft log alag subdirectories mein.
    let db_dir = if cluster_mode {
        data.join("db")
    } else {
        data.clone()
    };
    std::fs::create_dir_all(&db_dir).map_err(|e| format!("{}: {e}", db_dir.display()))?;
    // Client aur peer listen address: flag, nahi to `--peers` mein apni entry se.
    let own = match (id, &peers) {
        (Some(id), Some(p)) => Some(
            p.get(&id)
                .ok_or_else(|| format!("--peers mein apna id {id} nahi"))?
                .clone(),
        ),
        _ => None,
    };
    let addr = match (arg(&args, "--addr"), &own) {
        (Some(a), _) => a,
        (None, Some(o)) => bare(wisedb_raft::addr::client_of(o)).to_string(),
        (None, None) if cluster_mode => return Err("--join ke saath --addr dena hai".into()),
        (None, None) => "127.0.0.1:7878".into(),
    };
    let peer_addr: Option<String> = match (arg(&args, "--peer-addr"), &own) {
        (Some(a), _) => Some(a),
        (None, Some(o)) => Some(bare(wisedb_raft::addr::peer_of(o)).to_string()),
        (None, None) if cluster_mode => return Err("cluster mode mein --peer-addr chahiye".into()),
        (None, None) => None,
    };
    // Cluster mein state-machine engine ka apna log: `none` (opt-in, Day 69) = WAL band, Raft log hi WAL hai (crash par
    // aakhri flush ke baad ki entries Raft log se dobara apply). `batch` (default) = WAL, har Raft apply batch ke baad ek sync.
    // `every` = WAL, har commit par fsync. Cluster ke bina hamesha `every`, aur `none` mana.
    let (apply_sync, wal_disabled) = match arg(&args, "--apply-sync").as_deref() {
        Some("none") if !cluster_mode => {
            return Err(
                "--apply-sync none sirf cluster mein (Raft log ke bina data kho jaata)".into(),
            )
        }
        Some("none") => (SyncMode::OsDecides, true),
        None | Some("batch") => (SyncMode::OsDecides, false),
        Some("every") => (SyncMode::EveryWrite, false),
        Some(other) => {
            return Err(format!(
                "--apply-sync `{other}`: `none`, `batch` ya `every` chahiye"
            ))
        }
    };
    // Bina level wale commits: `strict` (default) = har ack fsync ke baad; `periodic` = Cassandra jaisa, poora DB
    // `--async-sync-ms` par sync (saaf `strict` maangne wale session/table phir bhi strict). Cluster mode mein asar nahi.
    let default_durability = match arg(&args, "--durability").as_deref() {
        None | Some("strict") => Durability::Strict,
        Some("periodic") => Durability::Async,
        Some(other) => {
            return Err(format!(
                "--durability `{other}`: `strict` ya `periodic` chahiye"
            ))
        }
    };
    // Bytes wale flags: `64M`, `2G`, ya seedha number.
    let bytes = |name: &str, default: usize| -> Result<usize, String> {
        match arg(&args, name) {
            None => Ok(default),
            Some(v) => parse_bytes(&v).map_err(|e| format!("{name}: {e}")),
        }
    };
    let budget = match arg(&args, "--memory-budget") {
        None => default_budget(),
        Some(v) => parse_bytes(&v).map_err(|e| format!("--memory-budget: {e}"))?,
    };
    let work_mem = bytes("--work-mem", DEFAULT_WORK_MEM)?;
    let max_txn_bytes = bytes("--max-txn-bytes", DEFAULT_MAX_TXN_BYTES)?;
    // Base settings memory budget se (block cache, memtable), phir storage flags (checkpoint, compaction, stall,
    // manifest) unke upar. Cluster ke bina hamesha har commit par fsync.
    let mode = if cluster_mode {
        apply_sync
    } else {
        SyncMode::EveryWrite
    };
    let mut options = storage_options(&args, budget_options(budget, mode))?;
    options.wal_disabled = cluster_mode && wal_disabled;
    // Jo folder WAL ke bina cluster node raha, uska naya data sirf Raft log mein ho sakta hai: akele kholna mana.
    if !cluster_mode && (Db::needs_external_log(&db_dir) || Db::needs_external_log(data.join("db")))
    {
        return Err(format!(
            "data dir {} cluster node ka hai (WAL band): --id/--peer-addr ke saath chalao",
            db_dir.display()
        ));
    }
    let engine = Db::open_with_options(&db_dir, options)
        .map(MvccDb::new)
        .map_err(|e| format!("data dir {}: {e}", db_dir.display()))?;
    let mgr = TxnManager::open(Arc::new(engine)).map_err(|e| e.to_string())?;
    mgr.set_default_durability(default_durability);
    // Row lock ke liye adhiktam intezaar (Day 42); flag na ho to manager ka default (5s).
    if let Some(v) = arg(&args, "--lock-wait-ms") {
        let ms = v
            .parse()
            .map_err(|_| format!("--lock-wait-ms `{v}`: poora number chahiye"))?;
        mgr.set_lock_wait(std::time::Duration::from_millis(ms));
    }
    let db = ModelDb::new(mgr);
    // Async vector indexer ka backlog limit: isse upar naye vector commits dheere hote hain.
    if let Some(v) = arg(&args, "--ann-max-delta") {
        let max = v
            .parse()
            .map_err(|_| format!("--ann-max-delta `{v}`: poora number chahiye"))?;
        db.set_ann_max_delta(max);
    }
    watch_ann_lag(Arc::downgrade(&db));
    let memory = Arc::new(MemoryAccountant::new(budget));
    println!("memory budget: {budget} bytes, work_mem: {work_mem}, max_txn_bytes: {max_txn_bytes}");
    let exec = Arc::new(Executor::new(db).with_memory(memory));
    let addr: std::net::SocketAddr = addr.parse().map_err(|e| format!("addr: {e}"))?;
    // Auth: token file se. Bina token ke sirf loopback par chalne dete hain (network par khula DB nahi), jab tak
    // `--insecure` na ho.
    let token = match arg(&args, "--auth-token-file") {
        Some(p) => Some(read_token_file(std::path::Path::new(&p))?),
        None => None,
    };
    // Admin token: client port par admin commands (node jodo/hatao) ke liye alag token. Na ho to wo commands band.
    let admin_token = match arg(&args, "--admin-token-file") {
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
    // Peer port ki suraksha: mTLS ho to wahi pehchaan; warna shared token zaroori (token ke bina non-loopback peer port
    // par koi bhi Raft message/admin bhej sakta hai).
    let peer_sock: Option<std::net::SocketAddr> = peer_addr
        .as_deref()
        .map(|a| a.parse().map_err(|e| format!("peer-addr: {e}")))
        .transpose()?;
    if let Some(ps) = &peer_sock {
        if peer_server_tls.is_none() && token.is_none() && !ps.ip().is_loopback() && !insecure {
            return Err(format!(
                "{ps}: peer port loopback nahi hai aur na mTLS (--peer-tls-*) na --auth-token-file. Ek do, ya --insecure"
            ));
        }
        if peer_server_tls.is_none() && !ps.ip().is_loopback() {
            eprintln!(
                "CHETAVNI: peer port par mTLS band hai (token par chal raha hai ya khula hai)"
            );
        }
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
    let count = |name: &str, default: usize| -> Result<usize, String> {
        match arg(&args, name) {
            None => Ok(default),
            Some(v) => match v.parse::<usize>() {
                Ok(n) if n > 0 => Ok(n),
                _ => Err(format!("{name}: 1 ya zyada chahiye")),
            },
        }
    };
    // Optional ginti: flag na ho to `None` (gate apna default lagata hai).
    let opt_count = |name: &str| -> Result<Option<usize>, String> {
        match arg(&args, name) {
            None => Ok(None),
            Some(_) => count(name, 1).map(Some),
        }
    };
    let cfg = ServiceConfig {
        session: SessionLimits {
            idle_ttl: secs("--session-idle-secs", 300)?,
            max_txn_age: secs("--txn-max-secs", 300)?,
            // Bhula hua cursor itni der baad hat jaata hai (snapshot GC watermark rokta hai).
            cursor_idle_ttl: secs("--cursor-idle-secs", 60)?,
        },
        // Ek request ka adhiktam waqt (scan beech mein ruk jaata hai) aur nateeje ki adhiktam rows.
        request_timeout: secs("--request-timeout-secs", 30)?,
        max_result_rows: count("--max-result-rows", 100_000)?,
        max_prepared: count("--max-prepared", 256)?,
        // Admission: har class (read / write) mein itne saath chalein, baaki chhoti queue mein, phir BUSY (dekho `gate`).
        max_inflight: count("--max-inflight", default_max_inflight())?,
        max_inflight_reads: opt_count("--max-inflight-reads")?,
        max_inflight_writes: opt_count("--max-inflight-writes")?,
        max_queued: opt_count("--max-queued")?,
        work_mem,
        max_txn_bytes,
        queue_timeout: std::time::Duration::from_millis(count("--queue-timeout-ms", 50)? as u64),
        // Streaming: chunk ka size, channel ki gehrai (backpressure), poore stream ka waqt, dheema client ka sabr, cursors.
        stream: StreamConfig {
            chunk_rows: count("--stream-chunk-rows", 1000)?,
            chunk_bytes: count("--stream-chunk-bytes", 1 << 20)?,
            buffer_chunks: count("--stream-buffer-chunks", 4)?,
            timeout: secs("--stream-timeout-secs", 600)?,
            idle: secs("--stream-idle-secs", 30)?,
            max_cursors: count("--max-cursors", 8)?,
            max_fetch_rows: count("--max-fetch-rows", 100_000)?,
        },
    };
    // Band hote waqt chalte requests ko itna waqt.
    let drain = secs("--drain-secs", 10)?;
    // Is node ka poora address (`peer#client`): join ke waqt cluster ko yahi batate hain.
    let self_addr = peer_sock.map(|ps| {
        join_addr(
            &format!("{peer_scheme}://{ps}"),
            &format!("{client_scheme}://{addr}"),
        )
    });
    // Blocking pool = ek saath chalne wale requests + andar ke kaam (flush, Raft) ke liye kuch extra. Tokio ka default
    // 512 bhari load par bekaar context switching karata hai; bilkul barabar rakhne par andar ka kaam atak sakta tha.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(cfg.total_inflight().saturating_add(32))
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let mut peer_listener = None;
        let svc = match id {
            None => WiseDbService::with_config(
                Arc::try_unwrap(lang).map_err(|_| "lang shared".to_string())?,
                Arc::try_unwrap(exec).map_err(|_| "exec shared".to_string())?,
                cfg,
            ),
            Some(id) => {
                // mTLS ho to peers ko token nahi bhejte/maangte (certificate hi pehchaan hai).
                let peer_token = if peer_server_tls.is_some() {
                    None
                } else {
                    token.clone()
                };
                let grpc = Arc::new(GrpcTransport::with_security(
                    peer_token.clone(),
                    peer_client_tls,
                ));
                let transport: Arc<dyn Transport> = grpc.clone();
                let node = RaftNode::start(
                    id,
                    &data,
                    Arc::clone(&exec),
                    transport,
                    NodeOptions::default(),
                )
                .await?;
                let ps = peer_sock.ok_or("peer-addr nahi")?;
                let listener = tokio::net::TcpListener::bind(ps)
                    .await
                    .map_err(|e| format!("{ps}: {e}"))?;
                peer_listener = Some(PeerListener {
                    incoming: TcpListenerStream::new(listener),
                    tls: peer_server_tls,
                    token: peer_token,
                });
                match (&peers, &join) {
                    // Sabse chhote id wala node (pehli baar) cluster banata hai; baaki replication se seekhte hain.
                    (Some(peers), None) if peers.keys().next() == Some(&id) => {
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
                    // Naya node: pehli baar hi (restart par wo pehle se member hai). Peer port chalu hone ke baad leader
                    // use learner banata hai (leader ko is node se baat karni padti hai), phir voter.
                    (None, Some(leader)) => {
                        let node = Arc::clone(&node);
                        let leader = join_target(leader, peer_scheme);
                        let me = self_addr.clone().ok_or("self addr nahi")?;
                        tokio::spawn(async move {
                            if node.is_initialized().await.unwrap_or(true) {
                                return;
                            }
                            // Snapshot aata rahe tab tak intezaar: bade database mein minutes lagte hain.
                            let progress = || node.snapshot_stats().chunks_received;
                            match join_cluster_watching(&grpc, &leader, id, &me, progress).await {
                                Ok(()) => println!("cluster mein shamil hua (node {id})"),
                                Err(e) => eprintln!("join fail: {e}"),
                            }
                        });
                    }
                    _ => {}
                }
                WiseDbService::clustered_with_config(lang, exec, node, cfg)
            }
        }
        .with_admin_token(admin_token);
        println!(
            "wisedb-server sunn raha hai: {addr} (data: {})",
            data.display()
        );
        if let Some(ps) = peer_sock {
            println!("peer port: {ps}");
        }
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("{addr}: {e}"))?;
        let serve_cfg = ServeConfig {
            token,
            tls: server_tls,
            drain,
            peer: peer_listener,
        };
        match serve(
            svc,
            TcpListenerStream::new(listener),
            serve_cfg,
            wait_for_signal(),
        )
        .await?
        {
            ServeExit::Signal => Ok(()),
            // Process ko non-zero code se nikalo: supervisor (systemd/Docker) restart kar sake.
            ServeExit::FailStop(why) => Err(format!("raft fail-stop: {why}")),
        }
    })
}

// Band hone ka signal: Ctrl+C sab jagah; Unix par SIGTERM (Docker/systemd), Windows par console close/shutdown bhi.
async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let term = signal(SignalKind::terminate());
        match term {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            // SIGTERM handler na lag paye to bhi Ctrl+C chalta rahe.
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_close, ctrl_shutdown};
        match (ctrl_close(), ctrl_shutdown()) {
            (Ok(mut close), Ok(mut shutdown)) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = close.recv() => {}
                    _ = shutdown.recv() => {}
                }
            }
            _ => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bina scheme ke address par gRPC client jud hi nahi sakta tha: `--join host:port` hamesha "transport error" deta tha.
    #[test]
    fn join_accepts_a_bare_address_or_a_url() {
        assert_eq!(
            join_target("10.0.0.1:7901", "https"),
            "https://10.0.0.1:7901"
        );
        assert_eq!(join_target("http://a:1", "https"), "http://a:1");
    }
}
