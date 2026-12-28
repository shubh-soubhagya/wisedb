//! Day 65: DiskANN ka naap. File ek baar banti hai (`--disk <folder>`; pehle se ho to wahi khulti hai), phir OS cache ke
//! saath (`buffered`) aur uske bina (`direct`, sirf Windows) wahi queries, alag beam aur `L` par.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use wisedb_model::quant::Work;
use wisedb_model::{
    DiskBuilder, DiskIndex, DiskOptions, DiskSearch, DiskStats, DiskTarget, SearchStats,
    VamanaParams,
};

use crate::data::Matrix;
use crate::index::VectorIndex;
use crate::run::{measure, wait_ready, Config};
use crate::sys::peak_rss_bytes;

/// CSV ka header.
pub const HEADER: &str = "io,cache_nodes,beam,l,n,dim,queries,runs,recall10,qps_1t,qps_mt,threads,p50_us,p99_us,reads_per_query,rounds_per_query,cache_hits_per_query,kb_per_query,code_dist_per_query,ram_bytes_per_vec,file_mb";

/// Kya-kya naapna hai.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Har kadam kitne nodes.
    pub beams: Vec<usize>,
    /// OS cache ke bina bhi naapo.
    pub direct: bool,
    /// Garam nodes (`None` = default).
    pub cache_nodes: Option<usize>,
    /// Build ke waqt RAM ki seema (`None` = default).
    pub memory: Option<usize>,
}

/// Khula hua disk index, ek beam par.
pub struct Opened {
    /// Index.
    pub index: DiskIndex,
    /// Har kadam kitne nodes.
    pub beam: usize,
}

impl Opened {
    fn find(&self, q: &[f32], k: usize, l: usize, st: &mut DiskStats) -> Vec<u32> {
        let s = DiskSearch {
            k,
            l,
            beam: self.beam,
        };
        // Naap mein kharab file chup-chaap 0 recall na dikhaye.
        let hits = self.index.search(q, &s, None, st).expect("disk search");
        hits.into_iter().map(|(id, _)| id as u32).collect()
    }
}

impl VectorIndex for Opened {
    fn build(&mut self, _base: &Matrix) -> Result<(), String> {
        Err("index pehle se bana hai".into())
    }
    fn search(&self, q: &[f32], k: usize, ef: usize, _st: &mut SearchStats) -> Vec<u32> {
        self.find(q, k, ef, &mut DiskStats::default())
    }
    fn memory_bytes(&self) -> usize {
        self.index.memory_bytes()
    }
}

// File banao (seconds aur shards ke saath), ya pehle se ho to kuch nahi.
fn prepare(
    target: &DiskTarget,
    params: VamanaParams,
    plan: &Plan,
    cfg: &Config,
    base: &Matrix,
) -> Result<(), String> {
    if target.path().exists() {
        println!("purani file: {}", target.path().display());
        return Ok(());
    }
    let text = |e: wisedb_model::ModelError| e.to_string();
    fs::create_dir_all(&target.dir).map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut b = DiskBuilder::new(target.clone(), base.dim, cfg.metric, params).map_err(text)?;
    if let Some(bytes) = plan.memory {
        b.set_memory(bytes);
    }
    for i in 0..base.len() {
        b.push(base.row(i)).map_err(text)?;
    }
    let shards = b.shards();
    let stop = AtomicBool::new(false);
    let work = Work {
        threads: cfg.build_threads,
        stop: &stop,
    };
    let index = b.finish(&work, &DiskOptions::default()).map_err(text)?;
    let index = index.ok_or("build ruk gaya")?;
    index.set_keep(true);
    let line = format!(
        "{},{},{shards},{},{:.1},{}",
        params.r,
        params.l,
        cfg.build_threads,
        started.elapsed().as_secs_f64(),
        peak_rss_bytes() >> 20
    );
    println!("build r,l,shards,threads,s,peak_rss_mb: {line}");
    let header = "r,l,shards,threads,build_s,peak_rss_mb";
    fs::write(target.dir.join("build.csv"), format!("{header}\n{line}\n"))
        .map_err(|e| e.to_string())
}

/// Build (zaroorat ho to) aur poora sweep; CSV `out/<dataset>/disk/<naam>.csv`, naam = `dir` ka aakhri hissa.
pub fn sweep(
    cfg: &Config,
    dir: &Path,
    params: VamanaParams,
    plan: &Plan,
    base: &Matrix,
    queries: &Matrix,
    gt: &[Vec<u32>],
) -> io::Result<()> {
    let target = DiskTarget {
        dir: dir.to_path_buf(),
        index_id: 0,
        number: 1,
    };
    prepare(&target, params, plan, cfg, base).map_err(io::Error::other)?;
    wait_ready()?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.threads)
        .build()
        .map_err(io::Error::other)?;
    let out = cfg.out.join(&cfg.dataset).join("disk");
    fs::create_dir_all(&out)?;
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let mut file = fs::File::create(out.join(format!("{name}.csv")))?;
    writeln!(file, "{HEADER}")?;
    for direct in [false, true] {
        if direct && !plan.direct {
            continue;
        }
        let options = DiskOptions {
            direct,
            cache_nodes: plan.cache_nodes,
        };
        let at = Instant::now();
        let index = DiskIndex::open(&target, &options).map_err(io::Error::other)?;
        let (per_block, open_s) = (index.block(), at.elapsed().as_secs_f64());
        println!("direct={direct}: khula {open_s:.2}s mein, block {per_block:?}");
        let mut opened = Opened { index, beam: 1 };
        for &beam in &plan.beams {
            opened.beam = beam;
            for &l in &cfg.efs {
                let nq = queries.len();
                let p = measure(&opened, queries, gt, nq, l, cfg, &pool);
                // Ginti alag pass mein: naap ke beech hisaab nahi.
                let mut st = DiskStats::default();
                (0..nq).for_each(|i| drop(opened.find(queries.row(i), 10, l, &mut st)));
                let per = |x: u64| x as f64 / nq as f64;
                let line = format!(
                    "{},{},{beam},{l},{},{},{nq},{},{:.4},{:.0},{:.0},{},{:.0},{:.0},{:.1},{:.1},{:.1},{:.0},{:.0},{},{}",
                    if direct { "direct" } else { "buffered" },
                    plan.cache_nodes.map_or("auto".into(), |c| c.to_string()),
                    base.len(),
                    base.dim,
                    cfg.runs,
                    p.recall10,
                    p.qps_1t,
                    p.qps_mt,
                    cfg.threads,
                    p.p50_us,
                    p.p99_us,
                    per(st.reads),
                    per(st.rounds),
                    per(st.cache_hits),
                    per(st.bytes) / 1024.0,
                    per(st.code_distances),
                    opened.index.memory_bytes() / base.len().max(1),
                    opened.index.file_bytes() >> 20,
                );
                println!("{line}");
                writeln!(file, "{line}")?;
                file.flush()?;
            }
        }
    }
    Ok(())
}
