//! Day 62: quantization. Graph **ek baar** (f32 par) banta hai; har quantizer usi ke links rakh kar vectors ko codes
//! mein badalta hai, phir har `rerank` guna par wahi `ef` sweep. Runs mein quantizers baari-baari (garmi / background
//! load kisi ek ka favour na kare).
//!
//! Rerank yahan **RAM mein rakhe f32** (base matrix) se hai: ye sabse tez mumkin haalat hai. DB rerank storage se karta
//! hai (dheema, par f32 RAM mein nahi): uska naap `bench_ann_quant`.

use std::fs;
use std::io::{self, Write};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use wisedb_model::quant::{Codec, Pq, Work};
use wisedb_model::simd;
use wisedb_model::{Hnsw, HnswOptions, HnswParams, Metric, Quantization, SearchStats};

use crate::data::Matrix;
use crate::index::VectorIndex;
use crate::run::{csv_line, measure, median_points, Config, Point, HEADER};

/// `none`, `sq8`, `binary`, `pq` (default `m`) ya `pq<m>`: us `dim` ka untrained codec (`none` = andar ka `None`).
pub fn parse_codec(name: &str, dim: usize) -> Option<Option<Codec>> {
    let kind = match name {
        "none" => Quantization::None,
        "sq8" => Quantization::Sq8,
        "pq" => Quantization::Pq,
        "binary" => Quantization::Binary,
        _ => {
            let m = name.strip_prefix("pq")?.parse().ok()?;
            return Some(Some(Codec::Pq(Pq::new(dim, m))));
        }
    };
    Some(Codec::new(kind, dim))
}

/// `rerank`: beam ke saare candidates.
pub const BEAM: usize = usize::MAX;

/// Quantized graph + RAM wale f32 se rerank.
pub struct Reranked {
    /// Graph (codes ya f32).
    pub graph: Arc<Hnsw>,
    /// Asli vectors, `id` = row. Cosine ke liye pehle se unit length.
    pub base: Arc<Matrix>,
    /// Metric.
    pub metric: Metric,
    /// Itne guna candidates dobara score (`0` = rerank nahi: graph ka andaaza hi jawab; [`BEAM`] = poori beam).
    pub rerank: usize,
}

impl VectorIndex for Reranked {
    fn build(&mut self, _base: &Matrix) -> Result<(), String> {
        Err("graph pehle se bana hai".into())
    }
    fn search(&self, q: &[f32], k: usize, ef: usize, st: &mut SearchStats) -> Vec<u32> {
        let take = if self.rerank == BEAM {
            ef.max(k)
        } else {
            k * self.rerank.max(1)
        };
        let hits = self
            .graph
            .search_with_stats(q, take, ef, None, st)
            .unwrap_or_default();
        if self.rerank == 0 {
            return hits.into_iter().map(|h| h.0 as u32).collect();
        }
        let kernels = simd::detect();
        let mut scored: Vec<(f32, u32)> = hits
            .into_iter()
            .map(|(id, _)| {
                let v = self.base.row(id as usize);
                let d = match self.metric {
                    Metric::L2 => (kernels.l2sq)(q, v),
                    Metric::Dot | Metric::Cosine => -(kernels.dot)(q, v),
                };
                (d, id as u32)
            })
            .collect();
        scored.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        scored.truncate(k);
        scored.into_iter().map(|(_, id)| id).collect()
    }
    fn memory_bytes(&self) -> usize {
        self.graph.memory_bytes() // rerank wale f32 iske bahar hain
    }
}

/// Cosine: har row unit length (zero vector waisa hi).
pub fn unit(mut out: Matrix) -> Matrix {
    let dim = out.dim.max(1);
    for row in out.data.chunks_mut(dim) {
        let norm = row.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            row.iter_mut().for_each(|x| *x /= norm);
        }
    }
    out
}

/// `cfg.ms[0]` / `cfg.efcs[0]` wala ek graph, us par `codecs` x `reranks` x `cfg.efs`. `none` par rerank ka matlab
/// nahi (ek hi baar). CSV: `out/<dataset>/<codec>_x<rerank>.csv`, aur `quantize.csv` (train + encode ka waqt, bytes).
pub fn sweep(
    cfg: &Config,
    codecs: &[String],
    reranks: &[usize],
    base: &Matrix,
    queries: &Matrix,
    gt: &[Vec<u32>],
) -> io::Result<()> {
    let other = |e: String| io::Error::other(e);
    // Galat naam lambi build se pehle pakdo.
    let parsed: Vec<Option<Codec>> = codecs
        .iter()
        .map(|c| parse_codec(c, base.dim).ok_or_else(|| other(format!("codec? {c}"))))
        .collect::<io::Result<_>>()?;
    let (base, queries) = if cfg.metric == Metric::Cosine {
        (unit(base.clone()), unit(queries.clone()))
    } else {
        (base.clone(), queries.clone())
    };
    let base = Arc::new(base);
    let (m, efc) = (cfg.ms[0], cfg.efcs[0]);
    let params = HnswParams {
        m,
        ef_construction: efc,
        ..HnswParams::default()
    };
    let mut graph = Hnsw::new(base.dim, cfg.metric, params).map_err(|e| other(e.to_string()))?;
    let items = (0..base.len())
        .map(|i| (i as u64, base.row(i).to_vec()))
        .collect();
    let t = Instant::now();
    graph
        .insert_bulk(items, cfg.build_threads)
        .map_err(|e| other(e.to_string()))?;
    let build_s = t.elapsed().as_secs_f64();
    println!("graph: {} vectors {build_s:.1}s mein", base.len());

    let dir = cfg.out.join(&cfg.dataset);
    fs::create_dir_all(&dir)?;
    let mut text =
        String::from("codec,n,dim,build_threads,build_s,quantize_s,graph_bytes_per_vec\n");
    let mut graphs = Vec::new();
    let stop = AtomicBool::new(false);
    for (name, codec) in codecs.iter().zip(parsed) {
        let mut g = graph
            .relayout(HnswOptions::default())
            .map_err(|e| other(e.to_string()))?;
        let t = Instant::now();
        if let Some(codec) = codec {
            let work = Work {
                threads: cfg.build_threads,
                stop: &stop,
            };
            g.quantize_with(codec, &work)
                .map_err(|e| other(e.to_string()))?;
        }
        let quantize_s = t.elapsed().as_secs_f64();
        let bytes = g.memory_bytes() / base.len().max(1);
        println!("{name}: {quantize_s:.1}s, {bytes} bytes/vector");
        text.push_str(&format!(
            "{name},{},{},{},{build_s:.1},{quantize_s:.1},{bytes}\n",
            base.len(),
            base.dim,
            cfg.build_threads
        ));
        graphs.push(Arc::new(g));
    }
    drop(graph);
    fs::write(dir.join("quantize.csv"), text)?;

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.threads)
        .build()
        .map_err(io::Error::other)?;
    let one = Config {
        runs: 1,
        recall100: false,
        ..cfg.clone()
    };
    // (codec, rerank) -> [ef] -> har run ka point.
    let cases: Vec<(usize, usize)> = (0..codecs.len())
        .flat_map(|c| {
            let list = if codecs[c] == "none" {
                &[0][..]
            } else {
                reranks
            };
            list.iter().map(move |&r| (c, r))
        })
        .collect();
    let mut samples: Vec<Vec<Vec<Point>>> = vec![vec![Vec::new(); cfg.efs.len()]; cases.len()];
    for run in 0..cfg.runs.max(1) {
        let mut order: Vec<usize> = (0..cases.len()).collect();
        if run % 2 == 1 {
            order.reverse();
        }
        for i in order {
            let (c, rerank) = cases[i];
            let index = Reranked {
                graph: Arc::clone(&graphs[c]),
                base: Arc::clone(&base),
                metric: cfg.metric,
                rerank,
            };
            for (e, &ef) in cfg.efs.iter().enumerate() {
                let least = if rerank == BEAM { 0 } else { 10 * rerank };
                // Beam `k * rerank` se chhoti ho hi nahi sakti: dohraaya naap chhodo.
                if ef < least && cfg.efs.get(e + 1).is_some_and(|&next| next <= least) {
                    continue;
                }
                let p = measure(&index, &queries, gt, queries.len(), ef, &one, &pool);
                samples[i][e].push(p);
            }
        }
        println!("run {run} done");
    }
    for (i, &(c, rerank)) in cases.iter().enumerate() {
        let (name, least) = if rerank == BEAM {
            (format!("{}_xbeam", codecs[c]), 0)
        } else {
            (format!("{}_x{rerank}", codecs[c]), 10 * rerank)
        };
        let mut file = fs::File::create(dir.join(format!("{name}.csv")))?;
        writeln!(file, "{HEADER}")?;
        for (e, &ef) in cfg.efs.iter().enumerate() {
            if samples[i][e].is_empty() {
                continue;
            }
            let p = median_points(&samples[i][e]);
            let bytes = graphs[c].memory_bytes() / base.len().max(1);
            let ef = ef.max(least);
            let line = csv_line(
                cfg,
                &name,
                (m, efc, ef),
                &base,
                queries.len(),
                &p,
                build_s,
                bytes,
            );
            writeln!(file, "{line}")?;
            println!(
                "{name} ef={ef} recall@10={:.4} qps1={:.0} qpsN={:.0}",
                p.recall10, p.qps_1t, p.qps_mt
            );
        }
    }
    Ok(())
}
