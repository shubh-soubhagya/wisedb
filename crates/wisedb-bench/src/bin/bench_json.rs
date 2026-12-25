//! Day 54 benchmark: nested path filter / projection / partial update ka kharcha, document collection par.
//! `cargo run --release -p wisedb-bench --bin bench_json`. Numbers machine par nirbhar hain.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

type Failure = Box<dyn std::error::Error>;

const DOCS: usize = 20_000;
const SCANS: usize = 20;
const UPDATES: usize = 500;

// Ek statement `n` baar chalao aur per-second ginti chhapo.
fn run(
    name: &str,
    n: usize,
    mut one: impl FnMut(usize) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let start = Instant::now();
    for i in 0..n {
        one(i)?;
    }
    let secs = start.elapsed().as_secs_f64();
    println!(
        "{name}: {n} ops, {:.1} ops/s, {:.2} ms/op",
        n as f64 / secs,
        secs * 1000.0 / n as f64
    );
    Ok(())
}

fn main() -> Result<(), Failure> {
    let dir = TempDir::new()?;
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path())?))?;
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml"))?;
    let ex = Executor::new(ModelDb::new(mgr));
    let mut s = Session::new();
    ex.execute(&mut s, lang.parse("kw_make kw_doc d")?)?;
    // Data ek-ek batch mein daalo.
    for chunk in (0..DOCS).collect::<Vec<_>>().chunks(1000) {
        let rows = chunk
            .iter()
            .map(|&i| {
                let doc = serde_json::json!({
                    "n": i,
                    "address": {"city": format!("c{}", i % 100), "pin": i},
                    "tags": ["a", format!("t{}", i % 50)],
                    "pad": "x".repeat(200),
                });
                vec![Datum::Int(i as i64), Datum::Json(doc)]
            })
            .collect();
        let op = Op::Insert {
            ttl: None,
            table: "d".into(),
            cols: vec!["id".into(), "doc".into()],
            rows,
        };
        ex.execute(&mut s, op)?;
    }
    println!("docs: {DOCS}");
    let mut query = |name: &str, text: &str| -> Result<(), Failure> {
        let op = lang.parse(text)?;
        run(name, SCANS, |_| match ex.execute(&mut s, op.clone())? {
            QueryResult::Rows { .. } => Ok(()),
            other => Err(format!("rows chahiye the: {other:?}").into()),
        })
    };
    query("top-level filter", "kw_get id kw_from d kw_when n == 7")?;
    query(
        "nested filter",
        "kw_get id kw_from d kw_when address.city == 'c7'",
    )?;
    query(
        "contains filter",
        "kw_get id kw_from d kw_when tags kw_has 't7'",
    )?;
    query(
        "nested projection",
        "kw_get address.city, tags[1] kw_from d",
    )?;
    let update = lang.prepare("kw_chg d kw_set address.city == kw_arg kw_when id == kw_arg")?;
    run("partial update (by id)", UPDATES, |i| {
        let ops = lang.bind(
            &update,
            &[Datum::Text("z".into()), Datum::Int((i % DOCS) as i64)],
        )?;
        for op in ops {
            ex.execute(&mut s, op)?;
        }
        Ok(())
    })
}
