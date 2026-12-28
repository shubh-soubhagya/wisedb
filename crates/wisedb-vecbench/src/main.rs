//! `vecbench`: dataset par variants ka sweep, aur chart.
//!
//! ```text
//! vecbench run --data <dir> --name sift1m --metric l2 [--variants flat,hnsw_flat] [--m 16] [--efc 200]
//!              [--ef 10,20,40] [--threads N] [--runs 3] [--limit N] [--flat-queries 100] [--recall100]
//!              [--out results] [--build-threads 1] [--targets 0.9,0.95]
//! vecbench run ... --base all --variants legacy,legacy+simd,all   # ek build, kai layouts (A/B)
//! vecbench run ... --quant none,sq8,pq,pq16,binary --rerank 1,2,4,8,16,beam   # ek graph, kai quantizers (Day 62)
//! vecbench run ... --filter none,sq8 --gamma 2,4 --m 16 --efc 200   # filtered search ke modes (Day 63)
//! vecbench run ... --variants ivf_flat@x1,ivf_flat@x4 --ef 1,2,4,8   # IVF: lists = guna * sqrt(n), ef = nprobe (Day 64)
//! vecbench run ... --drift x4 --ef 4,8,16   # IVF: aadhe data par train, baaki insert, split, retrain
//! vecbench run ... --variants vamana,nsg,hnsw_flat --m 16 --efc 100   # ek layer ke graph RAM mein, R = 2M (Day 65)
//! vecbench run ... --disk <folder> --r 64 --l 100 --beams 1,2,4,8 --direct 1 [--cache N] [--build-mb N]   # DiskANN (Day 65)
//! vecbench chart <out.svg> <title> <label=file.csv>... [--col qps_1t|qps_mt]
//! ```
//! `<dir>` mein `base.fvecs`, `query.fvecs`, `gt.ivecs`. `--limit` se base chhota karo to ground truth yahin
//! brute force se dobara banta hai.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rayon::prelude::*;
use wisedb_model::{FlatIndex, Metric, Quantization, VamanaParams};
use wisedb_vecbench::ab::ab;
use wisedb_vecbench::data::{read_fvecs, read_ivecs, Matrix};
use wisedb_vecbench::index::{Lists, ALL_VARIANTS};
use wisedb_vecbench::run::{sweep, Config};
use wisedb_vecbench::{chart, disk, drift, filter, quant, sys};

// "10,20" -> [10, 20].
fn list(s: &str) -> Result<Vec<usize>, String> {
    s.split(',')
        .map(|x| x.trim().parse().map_err(|_| format!("number nahi: {x}")))
        .collect()
}

// Subset lene par file ka ground truth bekaar: brute force se top-100.
fn ground_truth(base: &Matrix, queries: &Matrix, metric: Metric) -> Result<Vec<Vec<u32>>, String> {
    let mut flat = FlatIndex::new(base.dim, metric);
    for i in 0..base.len() {
        flat.insert(i as u64, base.row(i).to_vec())
            .map_err(|e| e.to_string())?;
    }
    (0..queries.len())
        .into_par_iter()
        .map(|q| {
            let hits = flat
                .search(queries.row(q), 100, None)
                .map_err(|e| e.to_string())?;
            Ok(hits.into_iter().map(|(id, _)| id as u32).collect())
        })
        .collect()
}

fn run(args: &[String]) -> Result<(), String> {
    let mut opt: HashMap<&str, &str> = HashMap::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let key = a
            .strip_prefix("--")
            .ok_or_else(|| format!("anjaana: {a}"))?;
        if key == "recall100" {
            opt.insert(key, "1");
        } else {
            let v = it.next().ok_or_else(|| format!("{a} ki value nahi"))?;
            opt.insert(key, v);
        }
    }
    let get = |k: &str, d: &str| opt.get(k).map_or_else(|| d.to_string(), |v| v.to_string());
    let num = |k: &str, d: usize| list(&get(k, &d.to_string())).map(|v| v[0]);
    let dir = PathBuf::from(opt.get("data").ok_or("--data chahiye")?);
    let metric = match get("metric", "l2").as_str() {
        "l2" => Metric::L2,
        "cosine" => Metric::Cosine,
        "dot" => Metric::Dot,
        m => return Err(format!("metric? {m}")),
    };
    let io = |e: std::io::Error| e.to_string();
    let limit = num("limit", usize::MAX)?;
    let mut base = read_fvecs(&dir.join("base.fvecs"), limit).map_err(io)?;
    let nq = num("queries", usize::MAX)?;
    let queries = read_fvecs(&dir.join("query.fvecs"), nq).map_err(io)?;
    let file_gt = read_ivecs(&dir.join("gt.ivecs"), nq).map_err(io)?;
    // File ka ground truth poore base ke liye hai: koi id `base` se bahar ho to base kata hua hai.
    let cut = file_gt.iter().flatten().any(|&i| i as usize >= base.len());
    base.truncate(limit);
    // Filter ka apna ground truth hota hai.
    let gt = if opt.contains_key("filter") {
        Vec::new()
    } else if cut {
        println!("subset {}: ground truth brute force se...", base.len());
        ground_truth(&base, &queries, metric)?
    } else {
        file_gt
    };
    let cfg = Config {
        dataset: get("name", "dataset"),
        metric,
        variants: get("variants", &ALL_VARIANTS.join(","))
            .split(',')
            .map(str::to_string)
            .collect(),
        ms: list(&get("m", "8,16,32,48"))?,
        efcs: list(&get("efc", "100,200,400"))?,
        efs: list(&get("ef", "10,20,40,80,160,320,640"))?,
        threads: num(
            "threads",
            std::thread::available_parallelism().map_or(1, |n| n.get()),
        )?,
        runs: num("runs", 3)?,
        flat_queries: num("flat-queries", 100)?,
        recall100: opt.contains_key("recall100"),
        out: PathBuf::from(get("out", "results")),
        build_threads: num("build-threads", 1)?,
        targets: opt
            .get("targets")
            .map(|t| {
                t.split(',')
                    .map(|x| x.parse().map_err(|_| format!("target? {x}")))
                    .collect::<Result<Vec<f64>, String>>()
            })
            .transpose()?
            .unwrap_or_default(),
    };
    println!(
        "{}: {} x {}d, {} queries",
        cfg.dataset,
        base.len(),
        base.dim,
        queries.len()
    );
    if let Some(kinds) = opt.get("filter") {
        let kinds = kinds
            .split(',')
            .map(|k| match k {
                "none" => Ok(Quantization::None),
                "sq8" => Ok(Quantization::Sq8),
                "pq" => Ok(Quantization::Pq),
                "binary" => Ok(Quantization::Binary),
                _ => Err(format!("quantizer? {k}")),
            })
            .collect::<Result<Vec<_>, String>>()?;
        // `--gamma 0`: gamma aur per-label graphs ke bina.
        let mut gammas = list(&get("gamma", "2,4"))?;
        gammas.retain(|&g| g > 1);
        filter::sweep(&cfg, &kinds, &gammas, base, queries).map_err(io)?;
        println!("peak RSS {} MB", sys::peak_rss_bytes() >> 20);
        return Ok(());
    }
    if let Some(spec) = opt.get("drift") {
        let lists = Lists::parse(spec).ok_or_else(|| format!("lists? {spec}"))?;
        let nlist = lists.count(base.len());
        drift::sweep(&cfg, nlist, &base, &queries, &gt).map_err(io)?;
        println!("peak RSS {} MB", sys::peak_rss_bytes() >> 20);
        return Ok(());
    }
    if let Some(dir) = opt.get("disk") {
        let params = VamanaParams {
            r: num("r", 64)?,
            l: num("l", 100)?,
            ..VamanaParams::default()
        };
        let given = |k: &str| opt.get(k).map(|_| num(k, 0)).transpose();
        let plan = disk::Plan {
            beams: list(&get("beams", "1,2,4,8"))?,
            direct: num("direct", 0)? != 0,
            cache_nodes: given("cache")?,
            memory: given("build-mb")?.map(|mb| mb << 20),
        };
        disk::sweep(&cfg, Path::new(dir), params, &plan, &base, &queries, &gt).map_err(io)?;
        println!("peak RSS {} MB", sys::peak_rss_bytes() >> 20);
        return Ok(());
    }
    match (opt.get("quant"), opt.get("base")) {
        (Some(codecs), _) => {
            let codecs: Vec<String> = codecs.split(',').map(str::to_string).collect();
            // `beam` = beam ke saare candidates.
            let reranks =
                get("rerank", "1,2,4,8,16,beam").replace("beam", &quant::BEAM.to_string());
            let reranks = list(&reranks)?;
            quant::sweep(&cfg, &codecs, &reranks, &base, &queries, &gt).map_err(io)?;
        }
        // `--base <spec>`: ek graph, `--variants` wale specs baari-baari usi par.
        (None, Some(spec)) => ab(&cfg, spec, &cfg.variants, &base, &queries, &gt).map_err(io)?,
        (None, None) => sweep(&cfg, &base, &queries, &gt).map_err(io)?,
    }
    println!("peak RSS {} MB", sys::peak_rss_bytes() >> 20);
    Ok(())
}

fn draw(args: &[String]) -> Result<(), String> {
    let mut col = "qps_1t".to_string();
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--col" {
            col = it.next().ok_or("--col ki value nahi")?.clone();
        } else {
            rest.push(a.as_str());
        }
    }
    let [out, title, files @ ..] = rest.as_slice() else {
        return Err("chart <out.svg> <title> <label=file.csv>...".into());
    };
    let series: Vec<chart::Series> = files
        .iter()
        .map(|f| {
            let (label, path) = f.split_once('=').ok_or("label=file.csv chahiye")?;
            chart::read_series(Path::new(path), label, &col).map_err(|e| e.to_string())
        })
        .collect::<Result<_, String>>()?;
    chart::draw(Path::new(out), title, &series).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("chart") => draw(&args[1..]),
        _ => Err("use: vecbench run ... | vecbench chart ...".into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
