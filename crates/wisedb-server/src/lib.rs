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
pub mod server;
mod service;
pub mod sessions;
pub mod tls;
pub mod transport;

pub use auth::AuthInterceptor;
pub use cluster::ClusterBackend;
pub use gate::{Gate, ServiceConfig};
pub use server::{serve, ServeConfig, ServeExit};
pub use service::{WiseDbServer, WiseDbService};
pub use sessions::SessionLimits;
pub use transport::GrpcTransport;

/// `svc` ko auth ke saath lapeto: `token = Some` to har RPC (`Execute` aur `Raft`) par sahi token chahiye, `None` to
/// khula (sirf local/test ke liye).
pub fn secured(
    svc: WiseDbService,
    token: Option<std::sync::Arc<str>>,
) -> tonic::service::interceptor::InterceptedService<WiseDbServer, AuthInterceptor> {
    // Message size: server ko Raft ke 256 MiB tak ke messages (snapshot) lene padte hain (`GrpcTransport` ki apni limit wahi hai),
    // aur Raft isi service par hai. tonic ka default 4 MiB hota to bade snapshot/append server par hi mana ho jaate.
    // Execute ka alag 16 MiB cap parser lagata hai (`MAX_SCRIPT_BYTES`); Raft alag port par jaaye to ye limit bhi alag hogi.
    let server = WiseDbServer::new(svc)
        .max_decoding_message_size(RAFT_MAX_MESSAGE)
        .max_encoding_message_size(RAFT_MAX_MESSAGE);
    tonic::service::interceptor::InterceptedService::new(server, AuthInterceptor::new(token))
}

/// Server par message ki adhiktam size (bytes): Raft snapshot ke liye 256 MiB.
pub const RAFT_MAX_MESSAGE: usize = 256 << 20;
