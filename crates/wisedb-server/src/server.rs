//! `serve`: server chalane aur theek se band karne ka poora raasta (main aur tests dono yahi use karte hain).
//!
//! Band hone ke teen karan: (1) signal (Ctrl+C / SIGTERM), (2) cluster node ka **fail-stop** (Raft core ruk gaya),
//! (3) server khud fail hua. Pehle do mein ek hi raasta:
//!
//! 1. `Gate::start_drain`: naye `Execute` turant `UNAVAILABLE` (client dusre node par ja sakta hai); Raft RPC chalte rehte hain.
//! 2. Chalte requests ko `drain` waqt tak poora hone do.
//! 3. gRPC server ko graceful band karo.
//! 4. Raft `shutdown()`, phir storage `flush()`; phir `Db` drop (service ka Arc girte hi).
//!
//! **Fail-stop ka matlab poora node rukna:** bina iske process zinda rehta, EVENTUAL reads hamesha ke liye purana data
//! dete aur koi supervisor (systemd/Docker) use restart nahi karta. Isliye fail-stop par `ServeExit::FailStop` lautta hai
//! aur `main` non-zero code se nikalta hai.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::ServerTlsConfig;

use crate::{secured, secured_peer, PeerService, WiseDbService};

/// `serve` ke options.
pub struct ServeConfig {
    /// `Some` = har RPC par token chahiye.
    pub token: Option<Arc<str>>,
    /// `Some` = TLS.
    pub tls: Option<ServerTlsConfig>,
    /// Band hote waqt chalte requests ko itna waqt do.
    pub drain: Duration,
    /// `Some` = cluster ka alag peer port (Raft + admin). Cluster mode mein zaroori, local mode mein `None`.
    pub peer: Option<PeerListener>,
}

/// Peer port ka listener aur uski suraksha.
pub struct PeerListener {
    /// Peer port ka socket.
    pub incoming: TcpListenerStream,
    /// `Some` = TLS; mTLS ke liye `tls::mtls_server_config` wali config do (client certificate maangegi).
    pub tls: Option<ServerTlsConfig>,
    /// Shared token: sirf tab do jab mTLS na ho (mTLS ho to certificate hi pehchaan hai).
    pub token: Option<Arc<str>>,
}

/// Server kyun band hua.
#[derive(Debug, PartialEq, Eq)]
pub enum ServeExit {
    /// Shutdown signal aaya (normal band).
    Signal,
    /// Cluster node fail-stop mein gaya (storage error/panic): process ko non-zero code se nikalna chahiye.
    FailStop(String),
}

// Fail-stop ka intezaar: local mode mein kabhi nahi (pending), cluster mein node ka health poll.
async fn fail_stop(node: Option<Arc<wisedb_raft::RaftNode>>) -> String {
    let Some(node) = node else {
        return std::future::pending().await;
    };
    loop {
        if let Some(why) = node.fatal_error() {
            return why;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// `incoming` par `svc` serve karo jab tak `shutdown` na ho ya node fail-stop na ho; phir upar wala band hone ka raasta.
pub async fn serve(
    svc: WiseDbService,
    incoming: TcpListenerStream,
    cfg: ServeConfig,
    shutdown: impl Future<Output = ()>,
) -> Result<ServeExit, String> {
    let gate = svc.gate();
    let node = svc.node();
    let exec = svc.executor();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (peer_stop_tx, peer_stop_rx) = tokio::sync::oneshot::channel::<()>();

    let mut builder = tonic::transport::Server::builder()
        // Mare hue / gayab connections ko pakadne ke liye (peers aur clients dono taraf).
        .tcp_keepalive(Some(Duration::from_secs(60)))
        .http2_keepalive_interval(Some(Duration::from_secs(30)))
        .http2_keepalive_timeout(Some(Duration::from_secs(10)))
        // Ek connection par ek saath itne hi streams: ek client poora server na pakad le.
        .concurrency_limit_per_connection(64);
    if let Some(t) = cfg.tls {
        builder = builder.tls_config(t).map_err(|e| e.to_string())?;
    }
    let server = builder
        .add_service(secured(svc, cfg.token))
        .serve_with_incoming_shutdown(incoming, async {
            let _ = stop_rx.await;
        });
    // Peer server: alag port, apni TLS/mTLS. `None` ho (local mode) to ye future kabhi khatam nahi hota.
    let peer_server = async {
        let Some(p) = cfg.peer else {
            // Local mode: peer port nahi. Shutdown ke signal tak "chalta" dikhao (select ki branch na toote).
            let _ = peer_stop_rx.await;
            return Ok(());
        };
        let Some(node) = node.clone() else {
            return Err("peer port sirf cluster mode mein".to_string());
        };
        let mut b = tonic::transport::Server::builder()
            .tcp_keepalive(Some(Duration::from_secs(60)))
            .http2_keepalive_interval(Some(Duration::from_secs(30)))
            .http2_keepalive_timeout(Some(Duration::from_secs(10)));
        if let Some(t) = p.tls {
            b = b.tls_config(t).map_err(|e| e.to_string())?;
        }
        b.add_service(secured_peer(PeerService::new(node), p.token))
            .serve_with_incoming_shutdown(p.incoming, async {
                let _ = peer_stop_rx.await;
            })
            .await
            .map_err(|e| e.to_string())
    };
    // Server BUSY de raha ho to operator ko har 10 second par numbers dikhao (chup-chaap reject na hota rahe).
    let watched = Arc::clone(&gate);
    let memory = Arc::clone(&exec);
    let watcher = tokio::spawn(async move {
        let mut seen = 0;
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        loop {
            tick.tick().await;
            let st = watched.stats();
            let rejected = st.rejected_busy + st.rejected_memory;
            if rejected > seen {
                eprintln!(
                    "gate: rejected_busy={} rejected_memory={} (+{}) running={} queued={} queue_wait_p50={}us p99={}us",
                    st.rejected_busy,
                    st.rejected_memory,
                    rejected - seen,
                    st.running,
                    st.queued,
                    st.queue_wait_p50_us,
                    st.queue_wait_p99_us
                );
                eprintln!("memory: {}", memory.memory_usage());
                seen = rejected;
            }
        }
    });

    tokio::pin!(server);
    tokio::pin!(peer_server);
    tokio::pin!(shutdown);

    let exit = tokio::select! {
        // Server khud khatam (error): shutdown ka raasta nahi, seedha lautao.
        r = &mut server => return r.map(|()| ServeExit::Signal).map_err(|e| e.to_string()),
        r = &mut peer_server => return r.map(|()| ServeExit::Signal).map_err(|e| format!("peer port: {e}")),
        () = &mut shutdown => ServeExit::Signal,
        why = fail_stop(node.clone()) => ServeExit::FailStop(why),
    };

    match &exit {
        ServeExit::Signal => println!(
            "shutdown: signal mila, drain shuru ({} in-flight)",
            gate.inflight()
        ),
        ServeExit::FailStop(why) => {
            eprintln!("FAIL-STOP: raft node ruk gaya ({why}); poora process band ho raha hai")
        }
    }
    watcher.abort();
    // 1-2. Naye Execute mana, chalte hue poore hone do.
    gate.start_drain();
    match tokio::time::timeout(cfg.drain, gate.wait_idle()).await {
        Ok(()) => println!("shutdown: chalte saare requests poore hue"),
        Err(_) => eprintln!(
            "shutdown: drain timeout ({:?}), {} request abhi bhi chal rahe, zabardasti band",
            cfg.drain,
            gate.inflight()
        ),
    }
    // 3. gRPC server graceful band (kuch der se zyada nahi).
    let _ = stop_tx.send(());
    let _ = peer_stop_tx.send(());
    if tokio::time::timeout(Duration::from_secs(5), async {
        let _ = (&mut server).await;
        let _ = (&mut peer_server).await;
    })
    .await
    .is_err()
    {
        eprintln!("shutdown: gRPC server 5 s mein band nahi hua, aage badh raha hoon");
    }
    // 4. Raft band, phir storage flush (memtable SSTable mein; fail-stop mein flush fail ho sakta hai, ignore).
    if let Some(n) = &node {
        println!("shutdown: raft band");
        let _ = n.shutdown().await;
    }
    match exec.db().manager().engine().inner().flush() {
        Ok(()) => println!("shutdown: storage flush hua"),
        Err(e) => eprintln!("shutdown: storage flush nahi hua: {e}"),
    }
    Ok(exit)
}
