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
mod service;
pub mod sessions;
pub mod tls;
pub mod transport;

pub use auth::AuthInterceptor;
pub use cluster::ClusterBackend;
pub use service::{WiseDbServer, WiseDbService};
pub use sessions::SessionLimits;
pub use transport::GrpcTransport;

/// `svc` ko auth ke saath lapeto: `token = Some` to har RPC (`Execute` aur `Raft`) par sahi token chahiye, `None` to
/// khula (sirf local/test ke liye).
pub fn secured(
    svc: WiseDbService,
    token: Option<std::sync::Arc<str>>,
) -> tonic::service::interceptor::InterceptedService<WiseDbServer, AuthInterceptor> {
    WiseDbServer::with_interceptor(svc, AuthInterceptor::new(token))
}
