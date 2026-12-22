//! Day 38: admission benchmark. `cargo run --release -p wisedb-server --example bench_admission [clients] [seconds]`.
//! Asli gRPC par 80% filtered scan + 20% insert; `--max-inflight` 16 aur 256 ka muqabla. BUSY mile to client
//! `retry-after-ms` ruk kar dobara bhejta hai. Latency do tarah: safal attempt ki, aur retries samet poori.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::ExecuteRequest;
use wisedb_server::{serve, ServeConfig, ServiceConfig, WiseDbService};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const ROWS: usize = 2_000;

fn ms(sorted: &[Duration], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * p) as usize].as_secs_f64() * 1000.0
}

fn request(text: String) -> ExecuteRequest {
    ExecuteRequest {
        text,
        ..Default::default()
    }
}

async fn run(
    inflight: usize,
    clients: usize,
    seconds: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::TempDir::new()?;
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path())?))?;
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml"))?;
    let svc = WiseDbService::with_config(
        lang,
        Executor::new(ModelDb::new(mgr)),
        ServiceConfig {
            max_inflight: inflight,
            ..ServiceConfig::default()
        },
    );
    let gate = svc.gate();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = format!("http://{}", listener.local_addr()?);
    tokio::spawn(serve(
        svc,
        TcpListenerStream::new(listener),
        ServeConfig {
            token: None,
            tls: None,
            drain: Duration::from_secs(5),
            peer: None,
        },
        std::future::pending(),
    ));
    let mut admin = WiseDbClient::connect(addr.clone()).await?;
    admin
        .execute(request(
            "kw_make kw_tbl t ( id t_int, v t_int ) kw_key ( id )".into(),
        ))
        .await?;
    for start in (0..ROWS).step_by(500) {
        let rows: Vec<String> = (start..start + 500)
            .map(|i| format!("({i},{})", i % 10))
            .collect();
        admin
            .execute(request(format!(
                "kw_put t ( id, v ) kw_rows {}",
                rows.join(",")
            )))
            .await?;
    }
    let next_id = Arc::new(AtomicU64::new(ROWS as u64));
    let busy = Arc::new(AtomicU64::new(0));
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut tasks = Vec::new();
    for c in 0..clients {
        let (addr, next_id, busy) = (addr.clone(), next_id.clone(), busy.clone());
        tasks.push(tokio::spawn(async move {
            let mut client = WiseDbClient::connect(addr).await.expect("connect");
            let (mut attempt, mut total) = (Vec::new(), Vec::new());
            let mut n = c;
            while Instant::now() < end {
                n += 1;
                let text = if n % 5 == 0 {
                    let id = next_id.fetch_add(1, Ordering::Relaxed);
                    format!("kw_put t ( id, v ) kw_rows ({id}, 1)")
                } else {
                    "kw_get id kw_from t kw_when v == 3 kw_cap 50".to_string()
                };
                let began = Instant::now();
                loop {
                    let sent = Instant::now();
                    match client.execute(request(text.clone())).await {
                        Ok(r) => {
                            assert_eq!(r.into_inner().error, "");
                            attempt.push(sent.elapsed());
                            total.push(began.elapsed());
                            break;
                        }
                        Err(st) => {
                            let retry = st
                                .metadata()
                                .get("retry-after-ms")
                                .and_then(|v| v.to_str().ok()?.parse().ok());
                            let Some(retry) = retry else {
                                panic!("{st}");
                            };
                            busy.fetch_add(1, Ordering::Relaxed);
                            tokio::time::sleep(Duration::from_millis(retry)).await;
                        }
                    }
                }
            }
            (attempt, total)
        }));
    }
    let (mut attempt, mut total) = (Vec::new(), Vec::new());
    for t in tasks {
        let (a, b) = t.await?;
        attempt.extend(a);
        total.extend(b);
    }
    attempt.sort();
    total.sort();
    let st = gate.stats();
    println!(
        "| {inflight} | {clients} | {:.0} | {:.0} / {:.0} | {:.0} / {:.0} | {} | {:.0} |",
        total.len() as f64 / seconds as f64,
        ms(&attempt, 0.50),
        ms(&attempt, 0.99),
        ms(&total, 0.50),
        ms(&total, 0.99),
        busy.load(Ordering::Relaxed),
        st.queue_wait_p99_us as f64 / 1000.0
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1).filter_map(|a| a.parse().ok());
    let clients: usize = args.next().unwrap_or(256) as usize;
    let seconds: u64 = args.next().unwrap_or(15);
    println!("| inflight | clients | ok req/s | attempt p50/p99 ms | total p50/p99 ms | BUSY | queue p99 ms |");
    println!("|---|---|---|---|---|---|---|");
    for inflight in [16, 256] {
        // Har config ka apna runtime, blocking pool server jaisa.
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .max_blocking_threads(inflight * 2 + 32)
            .build()?;
        rt.block_on(run(inflight, clients, seconds))?;
    }
    Ok(())
}
