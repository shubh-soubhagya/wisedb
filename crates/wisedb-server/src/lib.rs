//! `wisedb-server`: gRPC par `Execute(text)`. Text server par parse hota hai (language file server ke paas), phir
//! `Executor` (sync) `spawn_blocking` mein chalta hai taaki tokio ke worker threads na ruken.
//! Cluster mode mein writes Raft se jaate hain (dekho `cluster`).

pub mod pb {
    //! `proto/wisedb.proto` se bana code.
    tonic::include_proto!("wisedb");
}

pub mod auth;
pub mod cluster;
pub mod convert;
pub mod gate;
pub mod join;
pub mod memory;
pub mod peer;
pub mod server;
mod service;
pub mod sessions;
pub mod statement;
pub mod storage_flags;
pub mod stream;
pub mod tls;
pub mod transport;

pub use auth::AuthInterceptor;
pub use cluster::ClusterBackend;
pub use gate::{
    default_max_inflight, Class, Gate, GateStats, Pressure, ServiceConfig, DEFAULT_MAX_TXN_BYTES,
    DEFAULT_WORK_MEM,
};
pub use join::{join_cluster, join_cluster_watching};
pub use peer::{PeerService, WiseDbPeerServer};
pub use server::{serve, PeerListener, ServeConfig, ServeExit};
pub use service::{WiseDbServer, WiseDbService};
pub use sessions::SessionLimits;
pub use storage_flags::{storage_options, STORAGE_USAGE};
pub use stream::StreamConfig;
pub use transport::GrpcTransport;

/// `svc` (client port) ko auth ke saath lapeto: `token = Some` to har `Execute`/`OpenSession` par sahi token chahiye,
/// `None` to khula (sirf local/test ke liye). Raft yahan nahi hai: wo alag peer port par (`secured_peer`).
pub fn secured(
    svc: WiseDbService,
    token: Option<std::sync::Arc<str>>,
) -> tonic::service::interceptor::InterceptedService<WiseDbServer, AuthInterceptor> {
    // Message size: Execute ka text parser ke 16 MiB cap (`MAX_SCRIPT_BYTES`) se bada nahi ho sakta; envelope ke liye thoda
    // zyada (32 MiB). Client port par Raft ke 256 MiB wale messages ab aate hi nahi.
    let server = WiseDbServer::new(svc)
        .max_decoding_message_size(MAX_CLIENT_MESSAGE)
        .max_encoding_message_size(MAX_CLIENT_MESSAGE);
    tonic::service::interceptor::InterceptedService::new(server, AuthInterceptor::new(token))
}

/// Peer port ki service: Raft + admin. `token = Some` sirf tab do jab mTLS na ho (mTLS ho to certificate hi pehchaan hai).
pub fn secured_peer(
    svc: PeerService,
    token: Option<std::sync::Arc<str>>,
) -> tonic::service::interceptor::InterceptedService<WiseDbPeerServer<PeerService>, AuthInterceptor>
{
    // Snapshot jaise bade Raft messages: 256 MiB (peer port par hi, client port par nahi).
    let server = WiseDbPeerServer::new(svc)
        .max_decoding_message_size(RAFT_MAX_MESSAGE)
        .max_encoding_message_size(RAFT_MAX_MESSAGE);
    tonic::service::interceptor::InterceptedService::new(server, AuthInterceptor::new(token))
}

/// Peer port par message ki adhiktam size (bytes): Raft snapshot ke liye 256 MiB.
pub const RAFT_MAX_MESSAGE: usize = 256 << 20;

/// Client port par message ki adhiktam size: parser ke 16 MiB script cap + envelope.
pub const MAX_CLIENT_MESSAGE: usize = 32 << 20;
