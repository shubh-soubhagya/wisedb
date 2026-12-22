//! Day 37: text (har baar parse) vs prepared (bind). `cargo run --release -p wisedb-bench --bin bench_prepared`.
//! Process ke andar (gRPC ke bina): sirf parse/bind aur executor ka kharch.

use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{Executor, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

// `n` baar chalao aur ops/s.
fn rate(n: usize, mut f: impl FnMut(usize)) -> f64 {
    let t = Instant::now();
    for i in 0..n {
        f(i);
    }
    n as f64 / t.elapsed().as_secs_f64()
}

fn main() {
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml")).expect("lang");
    let dir = TempDir::new().expect("dir");
    let engine = Arc::new(MvccDb::open(dir.path()).expect("engine"));
    let exec = Executor::new(ModelDb::new(TxnManager::open(engine).expect("txn")));
    let mut s = Session::new();
    for text in [
        "kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id )",
        "kw_put t ( id, v ) kw_rows (1, 'a'), (2, 'b'), (3, 'c')",
    ] {
        exec.execute(&mut s, lang.parse(text).expect("parse"))
            .expect("setup");
    }
    const N: usize = 100_000;
    let text = |i: usize| {
        format!(
            "kw_get id, v kw_from t kw_when id == {} kw_cap 1",
            i % 3 + 1
        )
    };
    let prepared = lang
        .prepare("kw_get id, v kw_from t kw_when id == kw_arg kw_cap 1")
        .expect("prepare");
    let values = |i: usize| [Datum::Int((i % 3 + 1) as i64)];

    println!("| kaam | text ops/s | prepared ops/s |");
    println!("|---|---|---|");
    let a = rate(N, |i| {
        black_box(lang.parse_script(&text(i)).expect("parse"));
    });
    let b = rate(N, |i| {
        black_box(lang.bind(&prepared, &values(i)).expect("bind"));
    });
    println!("| sirf parse / bind (point query) | {a:.0} | {b:.0} |");
    let a = rate(N, |i| {
        for op in lang.parse_script(&text(i)).expect("parse") {
            black_box(exec.execute(&mut s, op).expect("execute"));
        }
    });
    let b = rate(N, |i| {
        for op in lang.bind(&prepared, &values(i)).expect("bind") {
            black_box(exec.execute(&mut s, op).expect("execute"));
        }
    });
    println!("| parse / bind + execute | {a:.0} | {b:.0} |");

    let v: Vec<f32> = (0..1536).map(|i| (i as f32).sin()).collect();
    let literal: Vec<String> = v.iter().map(f32::to_string).collect();
    let near = format!("kw_near 10 kw_in d . emb kw_to [{}]", literal.join(", "));
    let prepared = lang
        .prepare("kw_near 10 kw_in d . emb kw_to kw_arg")
        .expect("prepare");
    let value = [Datum::Vector(v)];
    let a = rate(2_000, |_| {
        black_box(lang.parse_script(&near).expect("parse"));
    });
    let b = rate(2_000, |_| {
        black_box(lang.bind(&prepared, &value).expect("bind"));
    });
    println!("| 1536-d vector query: sirf parse / bind | {a:.0} | {b:.0} |");
    println!(
        "text size: {} bytes; binary vector: {} bytes",
        near.len(),
        1536 * 4
    );
}
