//! Day 64: IVF ka drift. Aadhe data par train, baaki aadha insert, phir marammat (local split) aur poora retrain; har
//! haal mein wahi queries, wahi `nprobe` sweep.
//!
//! Do kram: `random` (dono aadhe ek jaise: sirf lists lambi hoti hain) aur `shifted` (dusra aadha data ke doosre kone se:
//! centroids wahan hain hi nahi).

use std::fs;
use std::io::{self, Write};
use std::time::Instant;

use wisedb_model::{Ivf, IvfParams, SearchStats};

use crate::data::Matrix;
use crate::index::VectorIndex;
use crate::run::{measure, Config};

/// Pehle se bana IVF index.
pub struct Prepared(pub Ivf);

impl VectorIndex for Prepared {
    fn build(&mut self, _base: &Matrix) -> Result<(), String> {
        Err("index pehle se bana hai".into())
    }
    fn search(&self, q: &[f32], k: usize, ef: usize, st: &mut SearchStats) -> Vec<u32> {
        self.0
            .search_with_stats(q, k, ef, None, st)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id as u32)
            .collect()
    }
    fn memory_bytes(&self) -> usize {
        self.0.memory_bytes()
    }
    fn tune_ef(&self, target: f64) -> Option<usize> {
        Some(self.0.tune_nprobe(target, 10, 200, 1))
    }
}

// Rows ka kram: `shifted` mein data ke average se nikli ek disha par sort (pehla aadha ek taraf, dusra doosri taraf).
fn order(base: &Matrix, shifted: bool) -> Vec<usize> {
    let mut rows: Vec<usize> = (0..base.len()).collect();
    if shifted {
        let n = base.len() as f64;
        let mut mean = vec![0.0f64; base.dim];
        for i in 0..base.len() {
            mean.iter_mut()
                .zip(base.row(i))
                .for_each(|(m, x)| *m += f64::from(*x) / n);
        }
        let axis: Vec<f64> = base
            .row(0)
            .iter()
            .zip(&mean)
            .map(|(x, m)| f64::from(*x) - m)
            .collect();
        let along = |i: usize| -> f64 {
            let row = base.row(i).iter();
            row.zip(&axis).map(|(x, a)| f64::from(*x) * a).sum()
        };
        let keys: Vec<f64> = rows.iter().map(|&i| along(i)).collect();
        rows.sort_by(|&a, &b| keys[a].total_cmp(&keys[b]));
    }
    rows
}

/// `out/<dataset>/drift.csv`.
pub fn sweep(
    cfg: &Config,
    nlist: usize,
    base: &Matrix,
    queries: &Matrix,
    gt: &[Vec<u32>],
) -> io::Result<()> {
    let other = |e: String| io::Error::other(e);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.threads)
        .build()
        .map_err(io::Error::other)?;
    let dir = cfg.out.join(&cfg.dataset);
    fs::create_dir_all(&dir)?;
    let mut file = fs::File::create(dir.join("drift.csv"))?;
    writeln!(
        file,
        "order,state,nlist,nprobe,recall10,qps_1t,p99_us,dist_per_query,imbalance,error_ratio,needs_retrain,took_s"
    )?;
    let params = IvfParams {
        nlist,
        ..IvfParams::default()
    };
    for shifted in [false, true] {
        let name = if shifted { "shifted" } else { "random" };
        let rows = order(base, shifted);
        let (first, second) = rows.split_at(rows.len() / 2);
        let item = |&i: &usize| (i as u64, base.row(i).to_vec());
        let build = |rows: &[usize]| -> io::Result<(Ivf, f64)> {
            let mut ivf =
                Ivf::new(base.dim, cfg.metric, params).map_err(|e| other(e.to_string()))?;
            let items = rows.iter().map(item).collect();
            let t = Instant::now();
            ivf.insert_bulk(items, cfg.build_threads)
                .map_err(|e| other(e.to_string()))?;
            Ok((ivf, t.elapsed().as_secs_f64()))
        };
        let mut report = |index: &Prepared, state: &str, took: f64| -> io::Result<()> {
            let m = index.0.metrics();
            for &nprobe in &cfg.efs {
                let p = measure(index, queries, gt, queries.len(), nprobe, cfg, &pool);
                let line = format!(
                    "{name},{state},{},{nprobe},{:.4},{:.0},{:.0},{:.0},{:.2},{:.2},{},{took:.1}",
                    m.nlist,
                    p.recall10,
                    p.qps_1t,
                    p.p99_us,
                    p.dist,
                    m.imbalance,
                    m.error_ratio,
                    m.needs_retrain
                );
                println!("{line}");
                writeln!(file, "{line}")?;
            }
            file.flush()
        };
        let (mut old, _) = build(first)?;
        let t = Instant::now();
        for i in second {
            old.insert(*i as u64, base.row(*i))
                .map_err(|e| other(e.to_string()))?;
        }
        let took = t.elapsed().as_secs_f64();
        let mut old = Prepared(old);
        report(&old, "inserted", took)?;
        let t = Instant::now();
        // Sabse badi list average ke 2 guna se neeche aane tak (ya itni koshish).
        for _ in 0..nlist {
            if old.0.metrics().imbalance < 2.0 || !old.0.split_largest() {
                break;
            }
        }
        report(&old, "split", t.elapsed().as_secs_f64())?;
        drop(old);
        let (fresh, took) = build(&rows)?;
        report(&Prepared(fresh), "retrained", took)?;
    }
    Ok(())
}
