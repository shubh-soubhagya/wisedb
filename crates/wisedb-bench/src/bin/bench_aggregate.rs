//! Aggregation benchmark (Day 57): `cargo run --release -p wisedb-bench --bin bench_aggregate [rows]` (default 1M).
//! Group by (100 groups) aur top-10 `order by` (top-n vs poora sort): median waqt aur
//! wo sabse chhota `work_mem` jisme query chalti hai.

use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{ExecError, ExecLimits, Executor, QueryResult, Session};
use wisedb_lang::{Language, Op};
use wisedb_model::ModelDb;
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

const DEFAULT_ROWS: usize = 1_000_000;
const GROUPS: usize = 100;

// Query `work_mem` seema ke saath chalao: rows ki ginti, ya `None` = seema paar.
fn run(exec: &Executor, op: &Op, work_mem: Option<usize>) -> Option<usize> {
    let mut s = Session::new();
    s.limits = ExecLimits {
        work_mem,
        ..Default::default()
    };
    match exec.execute(&mut s, op.clone()) {
        Ok(QueryResult::Rows { rows, .. }) => Some(rows.len()),
        Err(ExecError::WorkMemExceeded(_)) => None,
        other => panic!("{other:?}"),
    }
}

// Binary search: sabse chhota `work_mem` (1 KiB ki satik-ta tak).
fn min_work_mem(exec: &Executor, op: &Op) -> usize {
    let (mut low, mut high) = (0usize, 4usize << 30);
    while high - low > 1024 {
        let mid = low + (high - low) / 2;
        if run(exec, op, Some(mid)).is_some() {
            high = mid;
        } else {
            low = mid;
        }
    }
    high
}

fn main() {
    let total = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(DEFAULT_ROWS);
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml")).expect("lang");
    let dir = TempDir::new().expect("dir");
    let engine = Arc::new(MvccDb::open(dir.path()).expect("engine"));
    let exec = Executor::new(ModelDb::new(TxnManager::open(engine).expect("txn")));
    let mut s = Session::new();
    let mut apply = |text: &str| {
        let op = lang.parse(text).expect("parse");
        exec.execute(&mut s, op).expect("execute");
    };
    apply("kw_make kw_tbl p ( id t_int, g t_int, score t_int ) kw_key ( id )");
    for start in (0..total).step_by(1000) {
        let rows: Vec<String> = (start..(start + 1000).min(total))
            // score bikhra hua, taaki top-10 ka jawab scan ke ant tak badalta rahe
            .map(|i| format!("({i},{},{})", i % GROUPS, (i * 7919) % total))
            .collect();
        apply(&format!(
            "kw_put p ( id, g, score ) kw_rows {}",
            rows.join(",")
        ));
    }
    println!("| query ({total} rows) | plan | median | min work_mem |");
    println!("|---|---|---|---|");
    let cases = [
        (
            "group by, 100 groups",
            "kw_get g, f_count(kw_all), f_sum(score) kw_from p kw_group g",
        ),
        (
            "top-10 order by (top-n)",
            "kw_get id, score kw_from p kw_sort score kw_desc kw_cap 10",
        ),
        (
            "order by (poora sort)",
            "kw_get id, score kw_from p kw_sort score kw_desc",
        ),
    ];
    for (name, q) in cases {
        let op = lang.parse(q).expect("parse");
        let mut times = Vec::new();
        for _ in 0..5 {
            let t = Instant::now();
            run(&exec, &op, None).expect("unlimited");
            times.push(t.elapsed());
        }
        times.sort();
        let explain = lang.parse(&format!("kw_explain {q}")).expect("parse");
        let plan = match exec.execute(&mut Session::new(), explain) {
            Ok(QueryResult::Rows { rows, .. }) => format!("{:?}", rows[0][0]),
            other => panic!("{other:?}"),
        };
        println!(
            "| {name} | {plan} | {:?} | {} KiB |",
            times[times.len() / 2],
            min_work_mem(&exec, &op) / 1024
        );
    }
}
