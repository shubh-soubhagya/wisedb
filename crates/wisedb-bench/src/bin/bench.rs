//! Benchmark: `cargo run --release -p wisedb-bench --bin bench`. Sab in-process (network nahi), poora text->parse->execute
//! raasta. Numbers machine par nirbhar hain; docs/benchmark.md mein ek asli run likha hai.

use std::time::{Duration, Instant};

use wisedb_bench::{vec_literal, Db, Rng};
use wisedb_exec::QueryResult;
use wisedb_model::Datum;

fn pct(mut v: Vec<Duration>, p: f64) -> Duration {
    v.sort();
    v[((v.len() as f64 * p) as usize).min(v.len() - 1)]
}

fn row(name: &str, n: usize, total: Duration, lat: Vec<Duration>) {
    let ops = n as f64 / total.as_secs_f64();
    println!(
        "| {name} | {n} | {:.0} | {:.0} us | {:.0} us |",
        ops,
        pct(lat.clone(), 0.5).as_secs_f64() * 1e6,
        pct(lat, 0.99).as_secs_f64() * 1e6
    );
}

fn ids(r: QueryResult) -> Vec<i64> {
    match r {
        QueryResult::Scored { rows, .. } => rows
            .into_iter()
            .filter_map(|(r, _)| match r.first() {
                Some(Datum::Int(i)) => Some(*i),
                _ => None,
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn main() {
    let mut db = Db::new();
    println!("| scenario | ops | ops/s | p50 | p99 |\n|---|---|---|---|---|");

    // 1. single-row autocommit writes: har ek fsync (default SyncMode::EveryWrite)
    db.run("kw_make kw_tbl users ( id t_int, name t_text, age t_int, city t_text ) kw_key ( id )");
    let n = 1_000;
    let mut lat = Vec::new();
    let t0 = Instant::now();
    for i in 0..n {
        let t = Instant::now();
        db.run(&format!(
            "kw_put users ( id, name, age, city ) kw_rows ({i}, 'u{i}', {}, 'c{}')",
            20 + i % 50,
            i % 50
        ));
        lat.push(t.elapsed());
    }
    row("insert 1 row (autocommit, fsync)", n, t0.elapsed(), lat);

    // 2. batched writes: ek statement mein 500 rows (ek fsync)
    let total = 20_000usize;
    let mut lat = Vec::new();
    let t0 = Instant::now();
    let mut start = n;
    while start < total {
        let end = (start + 500).min(total);
        let rows: Vec<String> = (start..end)
            .map(|i| format!("({i}, 'u{i}', {}, 'c{}')", 20 + i % 50, i % 50))
            .collect();
        let t = Instant::now();
        db.run(&format!(
            "kw_put users ( id, name, age, city ) kw_rows {}",
            rows.join(", ")
        ));
        lat.push(t.elapsed());
        start = end;
    }
    let rows_done = total - n;
    let el = t0.elapsed();
    println!(
        "| insert rows in batches of 500 | {rows_done} rows | {:.0} rows/s | {:.1} ms/batch p50 | {:.1} ms/batch p99 |",
        rows_done as f64 / el.as_secs_f64(),
        pct(lat.clone(), 0.5).as_secs_f64() * 1e3,
        pct(lat, 0.99).as_secs_f64() * 1e3
    );

    // 3. point read by primary key
    let q = 5_000;
    let mut rng = Rng(42);
    let mut lat = Vec::new();
    let t0 = Instant::now();
    for _ in 0..q {
        let id = rng.next_u64() % total as u64;
        let t = Instant::now();
        db.run(&format!("kw_get name kw_from users kw_when id == {id}"));
        lat.push(t.elapsed());
    }
    row("point read (pk ==)", q, t0.elapsed(), lat);

    // 4. filter bina index (full scan) vs index ke saath
    let q = 20;
    let mut lat = Vec::new();
    let t0 = Instant::now();
    for _ in 0..q {
        let t = Instant::now();
        db.run("kw_get id kw_from users kw_when city == 'c7'");
        lat.push(t.elapsed());
    }
    row("filter city == (full scan, 20k rows)", q, t0.elapsed(), lat);
    db.run("kw_make kw_idx users.city");
    let q = 200;
    let mut lat = Vec::new();
    let t0 = Instant::now();
    for _ in 0..q {
        let t = Instant::now();
        db.run("kw_get id kw_from users kw_when city == 'c7'");
        lat.push(t.elapsed());
    }
    row(
        "filter city == (secondary index, 400 hits)",
        q,
        t0.elapsed(),
        lat,
    );

    // 5. vectors: 10k x 32-d, exact vs HNSW (recall@10 exact se naapa)
    let (nv, dim) = (10_000usize, 32usize);
    db.run("kw_make kw_tbl items ( id t_int, cat t_text, emb t_vec(32) ) kw_key ( id )");
    let mut rng = Rng(7);
    let mut s = 0;
    while s < nv {
        let e = (s + 500).min(nv);
        let rows: Vec<String> = (s..e)
            .map(|i| {
                let v: Vec<f32> = (0..dim).map(|_| rng.unit()).collect();
                format!("({i}, 'k{}', {})", i % 10, vec_literal(&v))
            })
            .collect();
        db.run(&format!(
            "kw_put items ( id, cat, emb ) kw_rows {}",
            rows.join(", ")
        ));
        s = e;
    }
    let queries: Vec<String> = (0..100)
        .map(|_| vec_literal(&(0..dim).map(|_| rng.unit()).collect::<Vec<f32>>()))
        .collect();
    let mut exact = Vec::new();
    let mut lat = Vec::new();
    let t0 = Instant::now();
    for qv in &queries {
        let t = Instant::now();
        exact.push(ids(
            db.run(&format!("kw_near 10 kw_in items.emb kw_to {qv}"))
        ));
        lat.push(t.elapsed());
    }
    row(
        "nearest 10 (exact, 10k x 32d)",
        queries.len(),
        t0.elapsed(),
        lat,
    );

    let t0 = Instant::now();
    db.run("kw_make kw_ann items.emb kw_m 16 kw_ef 100");
    let ddl = t0.elapsed();
    // Graph lazily pehli query par banta hai: wo query alag naapi jaati hai (steady-state stats mein nahi).
    let t0 = Instant::now();
    db.run(&format!("kw_near 10 kw_in items.emb kw_to {}", queries[0]));
    println!(
        "\nHNSW: `make ann` statement {:.2} s; pehli query (graph build, 10k x 32d, m=16, ef=100) {:.1} s\n",
        ddl.as_secs_f64(),
        t0.elapsed().as_secs_f64()
    );
    println!("| scenario | ops | ops/s | p50 | p99 |\n|---|---|---|---|---|");
    let mut lat = Vec::new();
    let mut hit = 0usize;
    let t0 = Instant::now();
    for (qv, ex) in queries.iter().zip(&exact) {
        let t = Instant::now();
        let got = ids(db.run(&format!("kw_near 10 kw_in items.emb kw_to {qv}")));
        lat.push(t.elapsed());
        hit += got.iter().filter(|i| ex.contains(i)).count();
    }
    row("nearest 10 (HNSW)", queries.len(), t0.elapsed(), lat);
    println!(
        "\nHNSW recall@10 vs exact: {:.1}%",
        100.0 * hit as f64 / (10 * queries.len()) as f64
    );

    // 6. hybrid: filter (cat) + vector. Pehle `cat` par index NAHI: filter poori table scan karta hai (executor ka
    // plan_filter), phir index ke saath: filter index se seedha pks deta hai.
    let hybrid = |db: &mut Db, name: &str| {
        let mut lat = Vec::new();
        let t0 = Instant::now();
        for qv in &queries {
            let t = Instant::now();
            db.run(&format!(
                "kw_near 10 kw_in items.emb kw_to {qv} kw_when cat == 'k3'"
            ));
            lat.push(t.elapsed());
        }
        row(name, queries.len(), t0.elapsed(), lat);
    };
    println!("\n| scenario | ops | ops/s | p50 | p99 |\n|---|---|---|---|---|");
    hybrid(
        &mut db,
        "hybrid nearest 10 + cat filter (10%), cat par index nahi",
    );
    db.run("kw_make kw_idx items.cat");
    hybrid(
        &mut db,
        "hybrid nearest 10 + cat filter (10%), cat par index",
    );
}
