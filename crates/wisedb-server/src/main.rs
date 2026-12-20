//! `wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang lang/wisedb.lang.toml]`

use std::path::PathBuf;
use std::sync::Arc;

use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::{WiseDbServer, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const USAGE: &str =
    "use: wisedb-server --data <dir> [--addr 127.0.0.1:7878] [--lang <file.lang.toml>]";

// Chhota flag parser (bahari crate ki zaroorat nahi): `--naam value` jodiyan.
fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = PathBuf::from(arg(&args, "--data").ok_or(USAGE)?);
    let addr = arg(&args, "--addr").unwrap_or_else(|| "127.0.0.1:7878".into());
    let lang_path = arg(&args, "--lang").unwrap_or_else(|| "lang/wisedb.lang.toml".into());
    let text = std::fs::read_to_string(&lang_path).map_err(|e| format!("{lang_path}: {e}"))?;
    let lang = Language::from_toml(&text).map_err(|e| format!("{lang_path}: {e}"))?;
    let engine = MvccDb::open(&data).map_err(|e| format!("data dir {}: {e}", data.display()))?;
    let mgr = TxnManager::open(Arc::new(engine)).map_err(|e| e.to_string())?;
    let svc = WiseDbService::new(lang, Executor::new(ModelDb::new(mgr)));
    let addr = addr.parse().map_err(|e| format!("addr: {e}"))?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async move {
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
