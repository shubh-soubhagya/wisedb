//! A/B: graph **ek baar** banao, har spec ke liye sirf layout / flags badlo (`Hnsw::relayout`).
//!
//! Specs runs ke andar baari-baari chalte hain (run 1 seedha, run 2 ulta, ...), taaki machine ka dheere-dheere badalna
//! (garmi, background load) kisi ek spec ka favour na kare. Har (spec, ef) ka QPS / latency runs ka median.
//!
//! Dhyan: nested ("legacy") layout relayout se bana ho to uske `Vec` lagataar allocate hote hain, ek-ek insert se bane
//! graph se behtar locality. Isliye flat layout ka fayda yahan kam dikh sakta hai, zyada nahi.

use std::fs;
use std::io::{self, Write};
use std::time::Instant;

use wisedb_model::{Hnsw, HnswParams};

use crate::data::Matrix;
use crate::index::{parse_spec, Prebuilt, VectorIndex};
use crate::run::{csv_line, measure, median_points, Config, Point, HEADER};

/// `base_spec` se ek graph banao (`cfg.ms[0]`, `cfg.efcs[0]`), phir `specs` ko usi par naapo.
pub fn ab(
    cfg: &Config,
    base_spec: &str,
    specs: &[String],
    base: &Matrix,
    queries: &Matrix,
    gt: &[Vec<u32>],
) -> io::Result<()> {
    let other = |e: String| io::Error::other(e);
    let spec_of = |s: &str| parse_spec(s).ok_or_else(|| other(format!("spec? {s}")));
    for s in specs {
        spec_of(s)?; // galat spec lambi build se pehle pakdo
    }
    let (m, efc) = (cfg.ms[0], cfg.efcs[0]);
    let params = HnswParams {
        m,
        ef_construction: efc,
        ..HnswParams::default()
    };
    let mut graph = Hnsw::with_options(base.dim, cfg.metric, params, spec_of(base_spec)?.0)
        .map_err(|e| other(e.to_string()))?;
    let items = (0..base.len())
        .map(|i| (i as u64, base.row(i).to_vec()))
        .collect();
    let t = Instant::now();
    graph
        .insert_bulk(items, cfg.build_threads)
        .map_err(|e| other(e.to_string()))?;
    let build_s = t.elapsed().as_secs_f64();
    println!(
        "base {base_spec}: {} vectors {build_s:.1}s mein ({} build threads)",
        base.len(),
        cfg.build_threads
    );
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.threads)
        .build()
        .map_err(io::Error::other)?;
    let one = Config {
        runs: 1,
        recall100: false,
        ..cfg.clone()
    };
    // Auto-tune: isi graph par target se `ef`, phir **test queries** par asli recall.
    if !cfg.targets.is_empty() {
        let (options, _) = spec_of("all")?;
        let index = Prebuilt(graph.relayout(options).map_err(|e| other(e.to_string()))?);
        let dir = cfg.out.join(&cfg.dataset);
        fs::create_dir_all(&dir)?;
        let mut text = String::from("target,tuned_ef,recall10,qps_1t,tune_s\n");
        for &target in &cfg.targets {
            let t = Instant::now();
            let ef = index.tune_ef(target).unwrap_or_default();
            let tune_s = t.elapsed().as_secs_f64();
            let p = measure(&index, queries, gt, queries.len(), ef, &one, &pool);
            text.push_str(&format!(
                "{target},{ef},{:.4},{:.0},{tune_s:.1}\n",
                p.recall10, p.qps_1t
            ));
            println!("  target={target} ef={ef} recall@10={:.4}", p.recall10);
        }
        fs::write(dir.join(format!("tune_M{m}_efc{efc}.csv")), text)?;
    }
    // samples[spec][ef] = har run ka point.
    let mut samples: Vec<Vec<Vec<Point>>> = vec![vec![Vec::new(); cfg.efs.len()]; specs.len()];
    let mut bytes = vec![0usize; specs.len()];
    for run in 0..cfg.runs.max(1) {
        let mut order: Vec<usize> = (0..specs.len()).collect();
        if run % 2 == 1 {
            order.reverse();
        }
        for s in order {
            let (options, reorder) = spec_of(&specs[s])?;
            let mut copy = graph.relayout(options).map_err(|e| other(e.to_string()))?;
            if let Some(kind) = reorder {
                copy.reorder(kind);
            }
            let index = Prebuilt(copy);
            bytes[s] = index.memory_bytes() / base.len().max(1);
            for (e, &ef) in cfg.efs.iter().enumerate() {
                let p = measure(&index, queries, gt, queries.len(), ef, &one, &pool);
                samples[s][e].push(p);
            }
            println!("run {run} {} done", specs[s]);
        }
    }
    for (s, spec) in specs.iter().enumerate() {
        let dir = cfg.out.join(&cfg.dataset).join(format!("hnsw_flat@{spec}"));
        fs::create_dir_all(&dir)?;
        let mut file = fs::File::create(dir.join(format!("M{m}_efc{efc}.csv")))?;
        writeln!(file, "{HEADER}")?;
        for (e, &ef) in cfg.efs.iter().enumerate() {
            let p = median_points(&samples[s][e]);
            let line = csv_line(
                cfg,
                "hnsw_flat",
                (m, efc, ef),
                base,
                queries.len(),
                &p,
                build_s,
                bytes[s],
            );
            writeln!(file, "{line}")?;
            println!(
                "{spec} ef={ef} recall@10={:.4} qps1={:.0} qpsN={:.0} p99={:.0}us",
                p.recall10, p.qps_1t, p.qps_mt, p.p99_us
            );
        }
    }
    Ok(())
}
