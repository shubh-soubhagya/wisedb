//! `wisedb-server`: gRPC par `Execute(text)`. Text server par parse hota hai (language file server ke paas), phir
//! `Executor` (sync) `spawn_blocking` mein chalta hai taaki tokio ke worker threads na ruken.

pub mod pb {
    //! `proto/wisedb.proto` se bana code.
    tonic::include_proto!("wisedb");
}

pub mod convert;
mod service;

pub use service::{WiseDbServer, WiseDbService};
