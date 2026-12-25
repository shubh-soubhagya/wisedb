//! Day 55: JSON filter ki latency, inverted index ke saath aur bina (poora scan).
//! `cargo run --release -p wisedb-bench --bin bench_inverted -- [docs]` (default 100000).

use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

fn main() -> Result<(), Box<dyn Error>> {
    let docs: i64 = match std::env::args().nth(1) {
        Some(n) => n.parse()?,
        None => 100_000,
    };
    let dir = tempfile::TempDir::new()?;
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path())?))?;
    let ex = Executor::new(ModelDb::new(mgr));
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml"))?;
    let run = |text: &str| -> Result<QueryResult, Box<dyn Error>> {
        Ok(ex.execute(&mut Session::new(), lang.parse(text)?)?)
    };
    run("kw_make kw_doc d")?;
    // 1000 docs ke batches: tag `rare` 1000 mein ek, `common` 4 mein ek, `user` 500 alag
    for start in (0..docs).step_by(1000) {
        let rows = (start..docs.min(start + 1000))
            .map(|i| {
                let mut tags = vec![json!("all")];
                if i % 1000 == 0 {
                    tags.push(json!("rare"));
                }
                if i % 4 == 0 {
                    tags.push(json!("common"));
                }
                let doc = json!({"tags": tags, "user": i % 500, "text": "x".repeat(100)});
                vec![Datum::Int(i), Datum::Json(doc)]
            })
            .collect();
        let op = Op::Insert {
            ttl: None,
            table: "d".into(),
            cols: vec!["id".into(), "doc".into()],
            rows,
        };
        ex.execute(&mut Session::new(), op)?;
    }
    let queries = [
        ("rare tag", "tags kw_has 'rare'"),
        ("user ==", "user == 7"),
        (
            "rare AND common",
            "tags kw_has 'rare' kw_and tags kw_has 'common'",
        ),
        ("rare OR user", "tags kw_has 'rare' kw_or user == 7"),
        ("common, limit 10", "tags kw_has 'common' kw_cap 10"),
    ];
    let measure = |label: &str| -> Result<(), Box<dyn Error>> {
        for (name, q) in queries {
            let (cond, cap) = q.split_once(" kw_cap ").unwrap_or((q, ""));
            let cap = if cap.is_empty() {
                String::new()
            } else {
                format!(" kw_cap {cap}")
            };
            let text = format!("kw_get id kw_from d kw_when {cond}{cap}");
            const RUNS: u32 = 5;
            let before = ex.rows_scanned();
            let at = Instant::now();
            let mut n = 0;
            for _ in 0..RUNS {
                if let QueryResult::Rows { rows, .. } = run(&text)? {
                    n = rows.len();
                }
            }
            println!(
                "{label:8} {name:18} {:>10.3?}/query  rows {n}  read {}",
                at.elapsed() / RUNS,
                (ex.rows_scanned() - before) / u64::from(RUNS)
            );
        }
        Ok(())
    };
    println!("docs: {docs}");
    measure("scan")?;
    let at = Instant::now();
    run("kw_make kw_inv d")?;
    println!("index build: {:.3?}", at.elapsed());
    measure("index")?;
    Ok(())
}
