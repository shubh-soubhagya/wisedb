//! Sweep chalana: har (variant, M, ef_construction) par index ek baar banao, phir har `ef` par recall / QPS /
//! latency / counters naapo aur CSV likho.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Instant;

use rayon::prelude::*;
use wisedb_model::{Metric, SearchStats};

use crate::data::{recall, Matrix};
use crate::index::{make, BuildParams, VectorIndex};
use crate::sys::peak_rss_bytes;

/// CSV ka header (chart isi se column dhoondhta hai).
pub const HEADER: &str = "variant,m,ef_construction,ef,n,dim,queries,recall1,recall10,recall100,qps_1t,qps_mt,threads,p50_us,p99_us,dist_per_query,visited_per_query,heap_ops_per_query,build_s,bytes_per_vec,peak_rss_mb";

/// Ek run ki settings.
#[derive(Clone, Debug)]
pub struct Config {
    /// Dataset ka naam (folder ka naam banta hai).
    pub dataset: String,
    /// Distance metric.
    pub metric: Metric,
    /// Kaunse variants.
    pub variants: Vec<String>,
    /// `M` ki list.
    pub ms: Vec<usize>,
    /// `ef_construction` ki list.
    pub efcs: Vec<usize>,
    /// Search `ef` ki list.
    pub efs: Vec<usize>,
    /// Multi-thread QPS ke threads.
    pub threads: usize,
    /// Kitni baar naapna hai (median).
    pub runs: usize,
    /// Flat (brute force) ke liye itni hi queries: poori 10k par ghanton lagte.
    pub flat_queries: usize,
    /// recall@100 bhi naapo (k=100 ka alag pass).
    pub recall100: bool,
    /// Nateeje ki jagah.
    pub out: PathBuf,
    /// Build ke threads.
    pub build_threads: usize,
    /// Auto-tune jaanchne ke recall targets (khaali = nahi). Nateeja `tune_<params>.csv` mein.
    pub targets: Vec<f64>,
}

// Sorted list ka median.
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

// p-wan percentile (`sorted` pehle se sorted).
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted.get(i).copied().unwrap_or(0.0)
}

/// Ek `ef` point ka naap.
#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    /// recall@1.
    pub recall1: f64,
    /// recall@10.
    pub recall10: f64,
    /// recall@100 (NaN = naapa nahi).
    pub recall100: f64,
    /// Ek thread par queries per second.
    pub qps_1t: f64,
    /// Saare threads par.
    pub qps_mt: f64,
    /// Median latency, microsecond.
    pub p50_us: f64,
    /// 99th percentile latency.
    pub p99_us: f64,
    /// Counters, per query.
    pub dist: f64,
    /// Nodes visited per query.
    pub visited: f64,
    /// Heap ops per query.
    pub heap: f64,
}

/// Build aur naap ke beech ka thehraav. Env `VECBENCH_READY=<file>` ho to wo file banao aur uske hatne tak (zyada se zyada
/// ek ghanta) ruko: script tab tak PC khaali kara le, build ke dauran nahi. Env na ho to kuch nahi.
pub fn wait_ready() -> io::Result<()> {
    let Some(path) = std::env::var_os("VECBENCH_READY").map(PathBuf::from) else {
        return Ok(());
    };
    fs::write(&path, "build ho gaya")?;
    println!("ruka: {} hatao to naap shuru", path.display());
    let started = Instant::now();
    while path.exists() {
        if started.elapsed().as_secs() > 3_600 {
            fs::remove_file(&path)?;
            return Err(io::Error::other("ek ghante mein ijaazat nahi mili"));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Ok(())
}

/// Ek index par ek `ef` naapo. `queries` mein se pehle `nq`, ground truth `gt`.
pub fn measure(
    index: &dyn VectorIndex,
    queries: &Matrix,
    gt: &[Vec<u32>],
    nq: usize,
    ef: usize,
    cfg: &Config,
    pool: &rayon::ThreadPool,
) -> Point {
    let nq = nq.min(queries.len()).min(gt.len()).max(1);
    let k = 10;
    // Warm-up (alag): pehli queries ke cache miss naap mein na aayein.
    for i in 0..nq.min(100) {
        index.search(queries.row(i), k, ef, &mut SearchStats::default());
    }
    let (mut qps1, mut qpsm, mut p50, mut p99) = (vec![], vec![], vec![], vec![]);
    let mut p = Point {
        recall100: f64::NAN,
        ..Point::default()
    };
    for run in 0..cfg.runs.max(1) {
        // Single thread: har query ki latency alag.
        let mut lat = Vec::with_capacity(nq);
        let mut st = SearchStats::default();
        let mut got = Vec::with_capacity(nq);
        let all = Instant::now();
        for i in 0..nq {
            let t = Instant::now();
            got.push(index.search(queries.row(i), k, ef, &mut st));
            lat.push(t.elapsed().as_secs_f64() * 1e6);
        }
        qps1.push(nq as f64 / all.elapsed().as_secs_f64());
        lat.sort_by(f64::total_cmp);
        p50.push(percentile(&lat, 0.5));
        p99.push(percentile(&lat, 0.99));
        if run == 0 {
            // Recall aur counters har run mein same: ek baar kaafi.
            p.recall1 = (0..nq).map(|i| recall(&gt[i], &got[i], 1)).sum::<f64>() / nq as f64;
            p.recall10 = (0..nq).map(|i| recall(&gt[i], &got[i], 10)).sum::<f64>() / nq as f64;
            p.dist = st.distance_computations as f64 / nq as f64;
            p.visited = st.nodes_visited as f64 / nq as f64;
            p.heap = st.heap_ops as f64 / nq as f64;
        }
        // Multi thread: wahi queries pool par.
        let all = Instant::now();
        pool.install(|| {
            (0..nq).into_par_iter().for_each(|i| {
                index.search(queries.row(i), k, ef, &mut SearchStats::default());
            });
        });
        qpsm.push(nq as f64 / all.elapsed().as_secs_f64());
    }
    if cfg.recall100 {
        let mut st = SearchStats::default();
        let sum: f64 = (0..nq)
            .map(|i| {
                let got = index.search(queries.row(i), 100, ef.max(100), &mut st);
                recall(&gt[i], &got, 100)
            })
            .sum();
        p.recall100 = sum / nq as f64;
    }
    p.qps_1t = median(qps1);
    p.qps_mt = median(qpsm);
    p.p50_us = median(p50);
    p.p99_us = median(p99);
    p
}

/// CSV ki ek line ([`HEADER`] ke kram mein).
#[allow(clippy::too_many_arguments)]
pub fn csv_line(
    cfg: &Config,
    variant: &str,
    (m, efc, ef): (usize, usize, usize),
    base: &Matrix,
    queries: usize,
    p: &Point,
    build_s: f64,
    bytes_per_vec: usize,
) -> String {
    format!(
        "{variant},{m},{efc},{ef},{},{},{queries},{:.4},{:.4},{:.4},{:.0},{:.0},{},{:.1},{:.1},{:.0},{:.0},{:.0},{build_s:.1},{bytes_per_vec},{}",
        base.len(),
        base.dim,
        p.recall1,
        p.recall10,
        p.recall100,
        p.qps_1t,
        p.qps_mt,
        cfg.threads,
        p.p50_us,
        p.p99_us,
        p.dist,
        p.visited,
        p.heap,
        peak_rss_bytes() / (1 << 20),
    )
}

/// Kai runs ke points: QPS aur latency ka median; recall / counters pehle run ke (deterministic).
pub fn median_points(points: &[Point]) -> Point {
    let pick = |f: fn(&Point) -> f64| median(points.iter().map(f).collect());
    Point {
        qps_1t: pick(|p| p.qps_1t),
        qps_mt: pick(|p| p.qps_mt),
        p50_us: pick(|p| p.p50_us),
        p99_us: pick(|p| p.p99_us),
        ..points.first().copied().unwrap_or_default()
    }
}

/// Poora sweep. Har (variant, params) ki CSV `out/<dataset>/<variant>/M<m>_efc<efc>.csv` mein.
pub fn sweep(cfg: &Config, base: &Matrix, queries: &Matrix, gt: &[Vec<u32>]) -> io::Result<()> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.threads)
        .build()
        .map_err(io::Error::other)?;
    for variant in &cfg.variants {
        let dir = cfg.out.join(&cfg.dataset).join(variant);
        fs::create_dir_all(&dir)?;
        // Flat / IVF ke liye M / ef_construction ka koi matlab nahi: ek hi build.
        let graph = variant != "flat" && !variant.starts_with("ivf");
        let ms: &[usize] = if graph {
            &cfg.ms
        } else {
            &cfg.ms[..1.min(cfg.ms.len())]
        };
        let efcs: &[usize] = if graph {
            &cfg.efcs
        } else {
            &cfg.efcs[..1.min(cfg.efcs.len())]
        };
        for &m in ms {
            for &efc in efcs {
                let params = BuildParams {
                    metric: cfg.metric,
                    m,
                    ef_construction: efc,
                    threads: cfg.build_threads,
                };
                let Some(mut index) = make(variant, &params, base.dim) else {
                    // Abhi bana nahi: crash nahi, "n/a".
                    fs::write(dir.join("na.csv"), format!("{HEADER}\n{variant},n/a\n"))?;
                    println!("{variant}: n/a");
                    continue;
                };
                let t = Instant::now();
                index.build(base).map_err(io::Error::other)?;
                let build_s = t.elapsed().as_secs_f64();
                println!(
                    "{variant} M={m} efc={efc}: {} vectors {build_s:.1}s mein",
                    base.len()
                );
                wait_ready()?;
                let name = if graph {
                    format!("M{m}_efc{efc}.csv")
                } else if index.uses_ef() {
                    "lists.csv".to_string()
                } else {
                    "exact.csv".to_string()
                };
                let mut file = fs::File::create(dir.join(name))?;
                writeln!(file, "{HEADER}")?;
                // Auto-tune: target se `ef` chuno, phir **test queries** (tune set se alag) par asli recall.
                if !cfg.targets.is_empty() {
                    let mut text = String::from("target,tuned_ef,recall10,qps_1t,tune_s\n");
                    for &target in &cfg.targets {
                        let t = Instant::now();
                        let Some(ef) = index.tune_ef(target) else {
                            break;
                        };
                        let tune_s = t.elapsed().as_secs_f64();
                        let p = measure(index.as_ref(), queries, gt, queries.len(), ef, cfg, &pool);
                        text.push_str(&format!(
                            "{target},{ef},{:.4},{:.0},{tune_s:.1}\n",
                            p.recall10, p.qps_1t
                        ));
                        println!("  target={target} ef={ef} recall@10={:.4}", p.recall10);
                    }
                    fs::write(dir.join(format!("tune_M{m}_efc{efc}.csv")), text)?;
                }
                let efs: &[usize] = if index.uses_ef() { &cfg.efs } else { &[0] };
                let nq = if index.uses_ef() {
                    queries.len()
                } else {
                    cfg.flat_queries
                };
                for &ef in efs {
                    let p = measure(index.as_ref(), queries, gt, nq, ef, cfg, &pool);
                    let line = csv_line(
                        cfg,
                        variant,
                        (m, efc, ef),
                        base,
                        nq.min(queries.len()),
                        &p,
                        build_s,
                        index.memory_bytes() / base.len().max(1),
                    );
                    writeln!(file, "{line}")?;
                    file.flush()?;
                    println!(
                        "  ef={ef} recall@10={:.4} qps1={:.0} qpsN={:.0} p99={:.0}us",
                        p.recall10, p.qps_1t, p.qps_mt, p.p99_us
                    );
                }
            }
        }
    }
    Ok(())
}
