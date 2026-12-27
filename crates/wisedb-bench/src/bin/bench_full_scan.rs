//! Poore table scan ka ns/row (decision 0058).
//!
//! `bench_full_scan <db dir> <rows> <3|20 columns> <runs> [cold]`
//! DB pehli baar banti hai aur agli baar wahi khulti hai (load ka waqt bachta hai). 30,000 se kam rows memtable mein hi rehti hain.
//! `cold`: har query se pehle DB band, SSTables OS cache se baahar (Windows), phir naya khula DB.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::{Engine, MvccDb, SyncMode, Ts};
use wisedb_txn::TxnManager;

fn open(dir: &Path) -> Executor {
    let engine = Arc::new(MvccDb::open_with(dir, SyncMode::OsDecides).expect("engine"));
    Executor::new(ModelDb::new(TxnManager::open(engine).expect("txn")))
}

// Extra columns ki kism: int, chhota text, float baari-baari.
fn extra(cols: usize) -> Vec<(String, &'static str)> {
    (3..cols)
        .map(|c| (format!("c{c}"), ["t_int", "t_text", "t_float"][c % 3]))
        .collect()
}

fn load(ex: &Executor, lang: &Language, rows: usize, cols: usize) {
    let mut s = Session::new();
    let defs: String = extra(cols)
        .iter()
        .map(|(n, t)| format!(", {n} {t}"))
        .collect();
    let make = format!("kw_make kw_tbl t ( id t_int, v t_int, pad t_text{defs} ) kw_key ( id )");
    ex.execute(&mut s, lang.parse(&make).expect("parse"))
        .expect("create");
    let pad = "x".repeat(60);
    for start in (0..rows).step_by(1000) {
        let mut txn = ex.db().begin();
        let schema = txn.get_table("t").expect("schema").expect("table");
        for i in start..(start + 1000).min(rows) {
            let mut row = vec![
                Datum::Int(i as i64),
                Datum::Int((i % 10) as i64),
                Datum::Text(pad.clone()),
            ];
            for c in 3..cols {
                row.push(match c % 3 {
                    0 => Datum::Int((i * c) as i64),
                    1 => Datum::Text(format!("text-{c}-{i}")),
                    _ => Datum::Float(i as f64 / 3.0),
                });
            }
            txn.insert_row(&schema, row).expect("insert");
        }
        txn.commit().expect("commit");
    }
    // Chhoti table memtable mein hi rehti hai (memtable cursor naapne ke liye).
    if rows < 30_000 {
        return;
    }
    let db = ex.db().manager().engine().inner();
    db.flush().expect("flush");
    db.compact().expect("compact");
}

// SSTable files ko OS page cache se nikaalo. Windows: bina kisi aur khule handle ke unbuffered open cached pages chhod deta hai.
#[cfg(windows)]
fn evict(dir: &Path) {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    for entry in std::fs::read_dir(dir).expect("dir") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            let _ = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_NO_BUFFERING)
                .open(path);
        }
    }
}
// Baaki OS: sirf hamara block cache thanda hota hai (page cache ke liye root chahiye).
#[cfg(not(windows))]
fn evict(_: &Path) {}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize| a[i].parse::<usize>().expect("number");
    let (rows, cols, runs) = (num(1), num(2), num(3));
    let cold = a.get(4).is_some_and(|m| m == "cold");
    let lang = Language::from_toml(include_str!("../../../../lang/test.lang.toml")).expect("lang");
    // Chhoti table har baar isi process mein (temp jagah) banti hai: dobara kholne par WAL se aaya memtable flush ho jaata hai.
    let in_memory = rows < 30_000;
    let temp = TempDir::new().expect("temp dir");
    let dir = if in_memory {
        temp.path()
    } else {
        Path::new(&a[0])
    };
    if in_memory {
        // neeche `ex` mein load hoti hai
    } else if !dir.join("CURRENT.bench").exists() {
        std::fs::create_dir_all(dir).expect("dir");
        load(&open(dir), &lang, rows, cols);
        std::fs::write(dir.join("CURRENT.bench"), b"ok").expect("marker");
    }
    if runs == 0 {
        return; // sirf load
    }
    let tenth = rows / 10;
    let queries = [
        ("count", "kw_get f_count(kw_all) kw_from t", 1),
        ("sum(v)", "kw_get f_sum(v) kw_from t", 1),
        ("filter v==3", "kw_get id kw_from t kw_when v == 3", tenth),
        ("full fetch", "kw_get kw_all kw_from t", rows),
        (
            "group by v",
            "kw_get v, f_count(kw_all), f_sum(id) kw_from t kw_group v",
            10,
        ),
    ];
    let mut ex = Some(open(dir));
    if let (true, Some(ex)) = (in_memory, &ex) {
        load(ex, &lang, rows, cols);
    }
    let mut time = |q: usize| -> f64 {
        if cold {
            drop(ex.take());
            evict(dir);
            ex = Some(open(dir));
        }
        let ex = ex.as_ref().expect("db");
        let layer = |start: Instant, n: usize| {
            assert_eq!(n, rows, "layer {q}");
            start.elapsed()
        };
        let took = if let Some((_, text, expect)) = queries.get(q) {
            let op = lang.parse(text).expect("parse");
            let mut s = Session::new();
            let t = Instant::now();
            let QueryResult::Rows { rows, .. } = ex.execute(&mut s, op).expect("run") else {
                panic!("rows chahiye")
            };
            let took = t.elapsed();
            assert_eq!(rows.len(), *expect);
            took
        } else {
            // Layers: har upar wali apne neeche ka kharcha bhi leti hai, farq = us layer ka kharcha.
            let mvcc = ex.db().manager().engine();
            let (lo, hi) = (&[2u8, 0][..], &[3u8][..]);
            match q {
                5 => {
                    let t = Instant::now();
                    layer(t, mvcc.inner().scan(lo, hi).expect("scan").count())
                }
                6 => {
                    let t = Instant::now();
                    let scan = mvcc.scan_at_time(lo, hi, Ts(u64::MAX), 0).expect("scan");
                    layer(t, scan.count())
                }
                7 => {
                    let txn = ex.db().manager().begin();
                    let t = Instant::now();
                    layer(t, txn.scan(lo, hi).expect("scan").count())
                }
                _ => {
                    // 20k random point reads (`get_row`): scan ke badlav inhe dheema na karein. ns yahan per read hai.
                    let txn = ex.db().begin();
                    let schema = txn.get_table("t").expect("schema").expect("table");
                    let mut x = 88_172_645_463_325_252u64;
                    let mut each: Vec<f64> = (0..20_000)
                        .map(|_| {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            let pk = [Datum::Int((x % rows as u64) as i64)];
                            let t = Instant::now();
                            txn.get_row(&schema, &pk).expect("get").expect("row");
                            t.elapsed().as_nanos() as f64
                        })
                        .collect();
                    each.sort_by(f64::total_cmp);
                    let at = if q == 8 { 10_000 } else { 19_800 };
                    return each[at];
                }
            }
        };
        took.as_nanos() as f64 / rows as f64
    };
    let names = [
        "layer: Db::scan",
        "layer: + MVCC",
        "layer: + Txn",
        "get_row p50 (ns/read)",
        "get_row p99 (ns/read)",
    ];
    let count = if cold {
        queries.len()
    } else {
        queries.len() + names.len()
    };
    println!("| table | rows | cache | query | median | min | max |");
    for q in 0..count {
        let name = queries
            .get(q)
            .map_or_else(|| names[q - queries.len()], |x| x.0);
        // warm: pehla round sirf cache garam karta hai, ginti nahi
        if !cold {
            time(q);
        }
        let mut took: Vec<f64> = (0..runs).map(|_| time(q)).collect();
        let mid = median(&mut took);
        println!(
            "| {cols} col | {rows} | {} | {name} | {mid:.0} | {:.0} | {:.0} |",
            if cold { "cold" } else { "warm" },
            took[0],
            took[took.len() - 1]
        );
    }
}
