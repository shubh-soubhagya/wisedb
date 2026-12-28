//! Harness end-to-end (10k synthetic) aur recall ka unit test.

use wisedb_model::{FlatIndex, Metric, SearchStats, VamanaParams};
use wisedb_vecbench::data::{read_fvecs, recall, synthetic, write_fvecs};
use wisedb_vecbench::index::{make, BuildParams};
use wisedb_vecbench::quant;
use wisedb_vecbench::run::{sweep, Config};
use wisedb_vecbench::{disk, drift, index::Lists};

#[test]
fn recall_counts_only_the_first_k() {
    assert_eq!(recall(&[1, 2, 3, 4], &[1, 2, 3, 4], 4), 1.0);
    assert_eq!(recall(&[1, 2, 3, 4], &[1, 9, 3, 8], 4), 0.5);
    // k=1: sirf pehla maayne rakhta hai (jawab mein sahi id doosre number par = 0).
    assert_eq!(recall(&[1, 2], &[2, 1], 1), 0.0);
    // Dohraaya id do baar nahi ginta.
    assert_eq!(recall(&[1, 2], &[1, 1], 2), 0.5);
    // Kam nateeje: baaki miss.
    assert_eq!(recall(&[1, 2], &[], 2), 0.0);
    // Truth k se chhota (chhota dataset): truth ki lambai se bhaag.
    assert_eq!(recall(&[1, 2], &[2, 1], 10), 1.0);
}

#[test]
fn fvecs_round_trip_and_bad_header_rejected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("a.fvecs");
    let m = synthetic(20, 7, 3, 1);
    write_fvecs(&path, &m).expect("likho");
    assert_eq!(read_fvecs(&path, usize::MAX).expect("padho"), m);
    assert_eq!(read_fvecs(&path, 5).expect("padho").len(), 5);
    // Bahut bada dim = galat file, allocation nahi.
    std::fs::write(&path, u32::MAX.to_le_bytes()).expect("likho");
    assert!(read_fvecs(&path, 1).is_err());
}

#[test]
fn synthetic_sweep_end_to_end() {
    let base = synthetic(10_000, 16, 50, 7);
    let queries = synthetic(50, 16, 50, 7); // wahi centres
    let mut flat = FlatIndex::new(16, Metric::L2);
    for i in 0..base.len() {
        flat.insert(i as u64, base.row(i).to_vec()).expect("insert");
    }
    let gt: Vec<Vec<u32>> = (0..queries.len())
        .map(|q| {
            let hits = flat.search(queries.row(q), 100, None).expect("search");
            hits.into_iter().map(|h| h.0 as u32).collect()
        })
        .collect();
    let dir = tempfile::tempdir().expect("temp dir");
    let cfg = Config {
        dataset: "syn".into(),
        metric: Metric::L2,
        variants: ["flat", "hnsw_flat", "ivf_flat@x1", "ivf_pq"]
            .map(String::from)
            .to_vec(),
        ms: vec![8],
        efcs: vec![60],
        efs: vec![10, 80],
        threads: 2,
        runs: 1,
        flat_queries: 20,
        recall100: true,
        out: dir.path().to_path_buf(),
        build_threads: 2,
        targets: vec![0.9],
    };
    sweep(&cfg, &base, &queries, &gt).expect("sweep");
    let read = |p: &str| std::fs::read_to_string(dir.path().join("syn").join(p)).expect(p);
    // Exact index ki recall 1.0.
    let exact = read("flat/exact.csv");
    let row: Vec<&str> = exact.lines().nth(1).expect("row").split(',').collect();
    assert_eq!(row[8], "1.0000", "flat recall@10: {exact}");
    // HNSW: do ef points, bade ef par achhi recall aur zyada distance computations.
    let hnsw = read("hnsw_flat/M8_efc60.csv");
    let rows: Vec<Vec<&str>> = hnsw
        .lines()
        .skip(1)
        .map(|l| l.split(',').collect())
        .collect();
    assert_eq!(rows.len(), 2);
    let num = |r: usize, c: usize| rows[r][c].parse::<f64>().expect("number");
    assert!(num(1, 8) >= num(0, 8) && num(1, 8) > 0.9, "recall: {hnsw}");
    assert!(num(1, 15) > num(0, 15), "distance counter: {hnsw}");
    assert!(num(1, 15) < 10_000.0, "graph brute force se sasta: {hnsw}");
    // Auto-tune ki report: chuna hua ef test queries par target ke aas-paas.
    let tune = read("hnsw_flat/tune_M8_efc60.csv");
    let line: Vec<&str> = tune.lines().nth(1).expect("row").split(',').collect();
    assert!(line[2].parse::<f64>().expect("recall") > 0.8, "{tune}");
    // IVF: 100 lists; 80 dekhne par lagbhag sab milta hai, 10 dekhne par kam kaam.
    let lists = read("ivf_flat@x1/lists.csv");
    let rows: Vec<Vec<&str>> = lists
        .lines()
        .skip(1)
        .map(|l| l.split(',').collect())
        .collect();
    let num = |r: usize, c: usize| rows[r][c].parse::<f64>().expect("number");
    assert!(num(1, 8) > 0.99 && num(0, 8) > 0.9, "recall: {lists}");
    assert!(num(0, 15) < num(1, 15) / 3.0, "distance counter: {lists}");
    // Jo variant bana nahi wo n/a, crash nahi.
    assert!(read("ivf_pq/na.csv").contains("n/a"));
    // Chart banta hai.
    let svg = dir.path().join("c.svg");
    let s = wisedb_vecbench::chart::read_series(
        &dir.path().join("syn/hnsw_flat/M8_efc60.csv"),
        "hnsw",
        "qps_1t",
    )
    .expect("series");
    wisedb_vecbench::chart::draw(&svg, "test", &[s]).expect("chart");
    assert!(std::fs::read_to_string(svg).expect("svg").contains("<svg"));
}

#[test]
fn unknown_variant_is_none() {
    let p = BuildParams {
        metric: Metric::L2,
        m: 8,
        ef_construction: 40,
        threads: 1,
    };
    assert!(make("diskann", &p, 4).is_none());
    let mut idx = make("hnsw_flat", &p, 4).expect("hnsw");
    idx.build(&synthetic(100, 4, 4, 3)).expect("build");
    let mut st = SearchStats::default();
    assert_eq!(idx.search(&[0.0; 4], 5, 20, &mut st).len(), 5);
    assert!(st.distance_computations > 0 && st.nodes_visited > 0 && st.heap_ops > 0);
}

// Ablation spec: galat flag chupchaap ignore na ho.
#[test]
fn option_spec_parsing() {
    use wisedb_model::HnswOptions;
    use wisedb_vecbench::index::parse_options;
    assert_eq!(parse_options("all"), Some(HnswOptions::default()));
    assert_eq!(parse_options("legacy"), Some(HnswOptions::legacy()));
    let got = parse_options("legacy+simd+vec").expect("spec");
    assert!(got.simd && got.flat_vectors && !got.flat_links && !got.prefetch);
    let got = parse_options("all-prefetch").expect("spec");
    assert!(!got.prefetch && got.simd);
    for bad in ["", "al", "all+warp", "all+", "legacy-"] {
        assert_eq!(parse_options(bad), None, "{bad}");
    }
}

// Khiska hua data: purane centroids par wahi `nprobe` kam laata hai, retrain ke baad wapas.
#[test]
fn drift_sweep_shows_what_a_retrain_gives_back() {
    assert_eq!(Lists::parse("x4").map(|l| l.count(10_000)), Some(400));
    assert_eq!(Lists::parse("50").map(|l| l.count(10_000)), Some(50));
    assert_eq!(Lists::parse("xx"), None);
    let base = synthetic(4_000, 16, 40, 7);
    let queries = synthetic(40, 16, 40, 7);
    let mut flat = FlatIndex::new(16, Metric::L2);
    for i in 0..base.len() {
        flat.insert(i as u64, base.row(i).to_vec()).expect("insert");
    }
    let gt: Vec<Vec<u32>> = (0..queries.len())
        .map(|q| {
            let hits = flat.search(queries.row(q), 10, None).expect("search");
            hits.into_iter().map(|h| h.0 as u32).collect()
        })
        .collect();
    let dir = tempfile::tempdir().expect("temp dir");
    let cfg = Config {
        dataset: "syn".into(),
        metric: Metric::L2,
        variants: vec![],
        ms: vec![],
        efcs: vec![],
        efs: vec![4, 60],
        threads: 2,
        runs: 1,
        flat_queries: 0,
        recall100: false,
        out: dir.path().to_path_buf(),
        build_threads: 2,
        targets: vec![],
    };
    drift::sweep(&cfg, 60, &base, &queries, &gt).expect("sweep");
    let text = std::fs::read_to_string(dir.path().join("syn/drift.csv")).expect("csv");
    let cell = |order: &str, state: &str, nprobe: &str, at: usize| -> f64 {
        let line = text.lines().find(|l| {
            let c: Vec<&str> = l.split(',').collect();
            (c[0], c[1], c[3]) == (order, state, nprobe)
        });
        let line = line.expect("row");
        line.split(',')
            .nth(at)
            .expect("cell")
            .parse()
            .expect("number")
    };
    for order in ["random", "shifted"] {
        for state in ["inserted", "split", "retrained"] {
            assert_eq!(cell(order, state, "60", 4), 1.0, "saari lists: {text}");
        }
        assert_eq!(cell(order, "retrained", "4", 9), 1.0, "{text}");
    }
    // Khiska hua data centroids se door hota hai.
    assert!(cell("shifted", "inserted", "4", 9) > cell("random", "inserted", "4", 9));
}

#[test]
fn quant_sweep_shows_what_rerank_gives_back() {
    let base = synthetic(3_000, 32, 40, 7);
    let queries = synthetic(40, 32, 40, 7);
    let mut flat = FlatIndex::new(32, Metric::L2);
    for i in 0..base.len() {
        flat.insert(i as u64, base.row(i).to_vec()).expect("insert");
    }
    let gt: Vec<Vec<u32>> = (0..queries.len())
        .map(|q| {
            let hits = flat.search(queries.row(q), 10, None).expect("search");
            hits.into_iter().map(|h| h.0 as u32).collect()
        })
        .collect();
    let dir = tempfile::tempdir().expect("temp dir");
    let cfg = Config {
        dataset: "syn".into(),
        metric: Metric::L2,
        variants: vec![],
        ms: vec![8],
        efcs: vec![60],
        efs: vec![100],
        threads: 2,
        runs: 1,
        flat_queries: 0,
        recall100: false,
        out: dir.path().to_path_buf(),
        build_threads: 2,
        targets: vec![],
    };
    let codecs = ["none", "sq8", "pq8", "binary"].map(String::from);
    let run = |codecs: &[String]| quant::sweep(&cfg, codecs, &[0, 8], &base, &queries, &gt);
    assert!(run(&["pq0x".into()]).is_err(), "galat naam");
    run(&codecs).expect("sweep");
    let read = |p: &str| std::fs::read_to_string(dir.path().join("syn").join(p)).expect(p);
    let recall = |p: &str| -> f64 {
        let text = read(p);
        let row: Vec<&str> = text.lines().nth(1).expect("row").split(',').collect();
        row[8].parse().expect("recall")
    };
    let exact = recall("none_x0.csv");
    assert!(exact > 0.95, "f32: {exact}");
    // Binary akele kamzor, rerank se wapas.
    let (raw, reranked) = (recall("binary_x0.csv"), recall("binary_x8.csv"));
    assert!(reranked > raw + 0.1, "binary: {raw} -> {reranked}");
    assert!(recall("sq8_x8.csv") > exact - 0.02);
    // Bytes: har quantizer f32 se chhota.
    let sizes: Vec<usize> = read("quantize.csv")
        .lines()
        .skip(1)
        .map(|l| l.rsplit(',').next().expect("bytes").parse().expect("n"))
        .collect();
    assert_eq!(sizes.len(), 4);
    assert!(sizes[1..].iter().all(|&b| b < sizes[0]), "{sizes:?}");
}

// Day 65: ek layer wale graph (RAM) aur DiskANN ka sweep, wahi data.
#[test]
fn graph_variants_and_the_disk_sweep_find_the_neighbours() {
    let base = synthetic(4_000, 16, 40, 7);
    let queries = synthetic(40, 16, 40, 7);
    let mut flat = FlatIndex::new(16, Metric::L2);
    for i in 0..base.len() {
        flat.insert(i as u64, base.row(i).to_vec()).expect("insert");
    }
    let gt: Vec<Vec<u32>> = (0..queries.len())
        .map(|q| {
            let hits = flat.search(queries.row(q), 10, None).expect("search");
            hits.into_iter().map(|h| h.0 as u32).collect()
        })
        .collect();
    let dir = tempfile::tempdir().expect("temp dir");
    let cfg = Config {
        dataset: "syn".into(),
        metric: Metric::L2,
        variants: ["vamana", "nsg"].map(String::from).to_vec(),
        ms: vec![8],
        efcs: vec![60],
        efs: vec![10, 80],
        threads: 2,
        runs: 1,
        flat_queries: 0,
        recall100: false,
        out: dir.path().to_path_buf(),
        build_threads: 2,
        targets: vec![],
    };
    sweep(&cfg, &base, &queries, &gt).expect("sweep");
    let rows = |p: &str| -> Vec<Vec<String>> {
        let text = std::fs::read_to_string(dir.path().join("syn").join(p)).expect(p);
        let split = |l: &str| l.split(',').map(String::from).collect();
        text.lines().skip(1).map(split).collect()
    };
    let num = |s: &String| s.parse::<f64>().expect("number");
    for name in ["vamana", "nsg"] {
        let got = rows(&format!("{name}/M8_efc60.csv"));
        assert!(num(&got[1][8]) > 0.95, "{name}: {got:?}");
    }
    let plan = disk::Plan {
        beams: vec![1, 4],
        direct: false,
        cache_nodes: Some(10),
        memory: None,
    };
    let params = VamanaParams {
        r: 16,
        l: 60,
        ..VamanaParams::default()
    };
    let at = dir.path().join("ix");
    let run = || disk::sweep(&cfg, &at, params, &plan, &base, &queries, &gt).expect("disk");
    run();
    let file = || std::fs::read_dir(&at).expect("dir").count();
    let (files, got) = (file(), rows("disk/ix.csv"));
    // beam 1 (L 10, 80), phir beam 4: recall theek; reads L ke saath badhein, rounds beam ke saath ghatein.
    assert_eq!(got.len(), 4);
    assert!(num(&got[1][8]) > 0.95 && num(&got[3][8]) > 0.95, "{got:?}");
    assert!(num(&got[1][14]) > num(&got[0][14]), "reads: {got:?}");
    assert!(num(&got[3][15]) < num(&got[1][15]) / 2.0, "rounds: {got:?}");
    // Doosri baar wahi file khulti hai, wahi recall.
    run();
    assert_eq!((file(), &rows("disk/ix.csv")[1][8]), (files, &got[1][8]));
}
