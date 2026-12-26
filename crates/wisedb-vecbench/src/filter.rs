//! Day 63: filtered search. Har vector ka ek label, query ka filter `label == x`; ek hi data par saare modes.
//!
//! Workloads (`Workload::name`):
//! - `random`: label ka vector se koi rishta nahi (tenant id, tareekh jaisa).
//! - `near`: label = k-means cluster, aur query apne **sabse paas** wale cluster ko maangti hai (filter aur query ek hi
//!   baat kehte hain, jaise topic = sports aur query bhi khel ki).
//! - `far`: wahi labels, par query **sabse door** wale cluster ko maangti hai. Graph ke liye sabse mushkil.
//!
//! Filter yahan RAM ki ek array se dekha jaata hai aur rerank RAM wale f32 se: DB ke andar dono mehnge hain, isliye
//! `filters_per_query` bhi likhte hain. DB ka asli raasta `bench_ann_filter` naapta hai.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::time::Instant;

use rayon::prelude::*;
use wisedb_model::simd::{self, Kernels};
use wisedb_model::{Hnsw, HnswParams, Metric, Quantization, SearchStats};

use crate::data::{recall, Matrix};
use crate::quant::unit;
use crate::run::Config;

const K: usize = 10;
/// Random label ke hisse; bacha hua data ek aur label mein.
pub const RANDOM_LEVELS: [f64; 5] = [0.001, 0.01, 0.05, 0.2, 0.5];
const CLUSTER_LEVELS: [f64; 4] = [0.01, 0.05, 0.2, 0.5];
// Ek point (mode, ef) par ek run mein itna waqt; kam se kam `MIN_QUERIES` phir bhi.
const POINT_SECONDS: f64 = 1.0;
const MIN_QUERIES: usize = 50;
// Is se chhota label ka apna graph nahi: seedha brute force.
const GRAPH_FROM: usize = 1_000;

/// Rows ke labels.
pub struct Labels {
    /// Row -> label.
    pub of: Vec<u32>,
    /// Label -> uski rows.
    pub rows: Vec<Vec<u32>>,
}

impl Labels {
    fn new(of: Vec<u32>, count: usize) -> Self {
        let mut rows = vec![Vec::new(); count];
        for (i, &l) in of.iter().enumerate() {
            rows[l as usize].push(i as u32);
        }
        Self { of, rows }
    }

    /// `n` rows, label `i` ka hissa `levels[i]`; bacha hua data aakhri label mein.
    pub fn random(n: usize, levels: &[f64]) -> Self {
        let of = (0..n as u64)
            .map(|i| {
                // splitmix64 ka aakhri hissa: row number se seedha ek barabar bikhra number.
                let mut z = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                let mut u = ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64;
                for (l, &s) in levels.iter().enumerate() {
                    if u < s {
                        return l as u32;
                    }
                    u -= s;
                }
                levels.len() as u32
            })
            .collect();
        Self::new(of, levels.len() + 1)
    }

    /// k-means ke `count` clusters. Saath mein centres.
    pub fn clusters(base: &Matrix, count: usize) -> (Self, Matrix) {
        let kernels = simd::detect();
        let sample = (count * 50).clamp(1_000, 50_000).min(base.len());
        let step = base.len() / sample.max(1);
        let picked: Vec<usize> = (0..sample).map(|i| i * step.max(1)).collect();
        let mut centres = Matrix {
            dim: base.dim,
            data: Vec::new(),
        };
        for c in 0..count {
            centres
                .data
                .extend_from_slice(base.row(picked[c * sample / count]));
        }
        for _ in 0..8 {
            let of: Vec<u32> = picked
                .par_iter()
                .map(|&i| order(kernels, &centres, base.row(i))[0].1)
                .collect();
            let mut sum = vec![0f32; centres.data.len()];
            let mut size = vec![0f32; count];
            for (&i, &c) in picked.iter().zip(&of) {
                size[c as usize] += 1.0;
                let at = c as usize * base.dim;
                for (s, x) in sum[at..at + base.dim].iter_mut().zip(base.row(i)) {
                    *s += x;
                }
            }
            for (c, &rows) in size.iter().enumerate() {
                if rows > 0.0 {
                    for d in c * base.dim..(c + 1) * base.dim {
                        centres.data[d] = sum[d] / rows;
                    }
                }
            }
        }
        let of = (0..base.len())
            .into_par_iter()
            .map(|i| order(kernels, &centres, base.row(i))[0].1)
            .collect();
        (Self::new(of, count), centres)
    }
}

// `v` se centres, paas se door.
fn order(kernels: &Kernels, centres: &Matrix, v: &[f32]) -> Vec<(f32, u32)> {
    let mut all: Vec<(f32, u32)> = (0..centres.len())
        .map(|c| ((kernels.l2sq)(centres.row(c), v), c as u32))
        .collect();
    all.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    all
}

/// Ek filter workload.
pub struct Workload {
    /// `random` / `near` / `far`.
    pub name: String,
    /// Maanga gaya hissa.
    pub level: f64,
    /// Kaunsi `Labels` (list mein jagah).
    pub labels: usize,
    /// Har query ka label.
    pub want: Vec<u32>,
}

/// Saare label sets aur workloads.
pub fn workloads(base: &Matrix, queries: &Matrix) -> (Vec<Labels>, Vec<Workload>) {
    let mut labels = vec![Labels::random(base.len(), &RANDOM_LEVELS)];
    let mut out: Vec<Workload> = RANDOM_LEVELS
        .iter()
        .enumerate()
        .map(|(l, &level)| Workload {
            name: "random".into(),
            level,
            labels: 0,
            want: vec![l as u32; queries.len()],
        })
        .collect();
    let kernels = simd::detect();
    for level in CLUSTER_LEVELS {
        let count = (1.0 / level).round() as usize;
        let (l, centres) = Labels::clusters(base, count);
        labels.push(l);
        let filled = &labels[labels.len() - 1].rows;
        let orders: Vec<Vec<(f32, u32)>> = (0..queries.len())
            .map(|q| {
                let mut o = order(kernels, &centres, queries.row(q));
                o.retain(|c| filled[c.1 as usize].len() >= K); // khaali cluster ka koi matlab nahi
                o
            })
            .collect();
        for name in ["near", "far"] {
            let want = orders
                .iter()
                .map(|o| {
                    let hit = if name == "near" { o.first() } else { o.last() };
                    hit.map_or(0, |c| c.1)
                })
                .collect();
            out.push(Workload {
                name: name.into(),
                level,
                labels: labels.len() - 1,
                want,
            });
        }
    }
    (labels, out)
}

/// Kaise dhoondein.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Maanne wali rows par seedha exact distance.
    Pre,
    /// Poora graph ghoomo, sirf maanne wale nateeje mein (Day 62 tak ka DB).
    Post,
    /// `Post`, par maanne wale paas na milein to `Acorn1` (`Hnsw::search_filtered`).
    Switch,
    /// Bina filter ki search, `ef / hissa` candidates, phir unpar filter.
    Over,
    /// 2-hop (usi graph par).
    Acorn1,
    /// `M * gamma` wala graph (list mein jagah), sirf 1-hop.
    Gamma(usize),
    /// Har label ka apna graph.
    PerValue,
}

/// Mode ka naam: `pre`, `post`, `switch`, `over`, `acorn1`, `gamma<N>`, `per_value`.
pub fn mode_name(mode: Mode) -> String {
    match mode {
        Mode::Pre => "pre".into(),
        Mode::Post => "post".into(),
        Mode::Switch => "switch".into(),
        Mode::Over => "over".into(),
        Mode::Acorn1 => "acorn1".into(),
        Mode::Gamma(g) => format!("gamma{g}"),
        Mode::PerValue => "per_value".into(),
    }
}

/// Ek label set par saare modes chalane ka saamaan.
pub struct Bench<'a> {
    /// Asli vectors (cosine ho to unit).
    pub base: &'a Matrix,
    /// Metric.
    pub metric: Metric,
    /// Graph `M` par.
    pub graph: &'a Hnsw,
    /// `(gamma, M * gamma wala graph)`.
    pub gammas: &'a [(usize, Hnsw)],
    /// Labels.
    pub labels: &'a Labels,
    /// Label -> uska graph (chhota label ho to nahi).
    pub parts: &'a HashMap<u32, Hnsw>,
}

impl Bench<'_> {
    // Candidates ko asli distance se kram do.
    fn exact(&self, q: &[f32], ids: impl Iterator<Item = u32>, st: &mut SearchStats) -> Vec<u32> {
        let kernels = simd::detect();
        // Top-k ka chhota sorted buffer: brute force mein poori list sort nahi karni.
        let mut top: Vec<(f32, u32)> = Vec::with_capacity(K + 1);
        for id in ids {
            let v = self.base.row(id as usize);
            let d = match self.metric {
                Metric::L2 => (kernels.l2sq)(q, v),
                Metric::Dot | Metric::Cosine => -(kernels.dot)(q, v),
            };
            st.distance_computations += 1;
            if top.len() == K && (d, id) >= top[K - 1] {
                continue;
            }
            let at = top.partition_point(|x| *x < (d, id));
            top.insert(at, (d, id));
            top.truncate(K);
        }
        top.into_iter().map(|t| t.1).collect()
    }

    // Graph ke nateeje -> jawab. Quantized ho to rerank.
    fn finish(&self, g: &Hnsw, q: &[f32], hits: Vec<(u64, f32)>, st: &mut SearchStats) -> Vec<u32> {
        let ids = hits.into_iter().map(|h| h.0 as u32);
        if g.quantization().is_none() {
            ids.take(K).collect()
        } else {
            self.exact(q, ids, st)
        }
    }

    /// `mode` se label `want` wale top-10. `filters` = filter kitni baar poocha.
    pub fn search(
        &self,
        mode: Mode,
        q: &[f32],
        want: u32,
        ef: usize,
        st: &mut SearchStats,
        filters: &Cell<u64>,
    ) -> Vec<u32> {
        let labels = &self.labels.of;
        let accept = |id: u64| {
            filters.set(filters.get() + 1);
            labels[id as usize] == want
        };
        let rows = &self.labels.rows[want as usize];
        // Har maanne wali row alag jagah se: raasta tootne par dobara shuru karne ko.
        let seeds: Vec<u64> = (0..8)
            .filter_map(|i| rows.get(i * rows.len() / 8).map(|&r| u64::from(r)))
            .collect();
        let take = |g: &Hnsw| g.quantization().candidates(K, ef);
        let acorn = |g: &Hnsw, two_hop: bool, st: &mut SearchStats| {
            let hits = g
                .search_acorn(q, take(g), ef, &accept, &seeds, two_hop, st)
                .unwrap_or_default();
            self.finish(g, q, hits, st)
        };
        match mode {
            Mode::Pre => self.exact(q, rows.iter().copied(), st),
            Mode::Post => {
                let hits = self
                    .graph
                    .search_with_stats(q, take(self.graph), ef, Some(&accept), st)
                    .unwrap_or_default();
                self.finish(self.graph, q, hits, st)
            }
            Mode::Switch => {
                let g = self.graph;
                let share = rows.len() as f64 / labels.len() as f64;
                let (hits, _) = g
                    .search_filtered(q, take(g), ef, &accept, share, &seeds, st)
                    .unwrap_or_default();
                self.finish(g, q, hits, st)
            }
            Mode::Over => {
                let part = rows.len() as f64 / labels.len() as f64;
                let wide = (ef as f64 / part) as usize;
                let mut hits = self
                    .graph
                    .search_with_stats(q, wide, wide, None, st)
                    .unwrap_or_default();
                hits.retain(|h| accept(h.0));
                hits.truncate(take(self.graph));
                self.finish(self.graph, q, hits, st)
            }
            Mode::Acorn1 => acorn(self.graph, true, st),
            Mode::Gamma(gamma) => match self.gammas.iter().find(|g| g.0 == gamma) {
                Some((_, g)) => acorn(g, false, st),
                None => Vec::new(),
            },
            Mode::PerValue => match self.parts.get(&want) {
                Some(g) => {
                    let hits = g
                        .search_with_stats(q, take(g), ef, None, st)
                        .unwrap_or_default();
                    self.finish(g, q, hits, st)
                }
                None => self.exact(q, rows.iter().copied(), st),
            },
        }
    }
}

// Kuch rows ka graph; id = row number.
fn build(
    cfg: &Config,
    base: &Matrix,
    rows: impl Iterator<Item = u32>,
    m: usize,
) -> io::Result<Hnsw> {
    let params = HnswParams {
        m,
        ef_construction: cfg.efcs[0].max(m),
        ..HnswParams::default()
    };
    let other = |e: wisedb_model::ModelError| io::Error::other(e.to_string());
    let mut g = Hnsw::new(base.dim, cfg.metric, params).map_err(other)?;
    let items = rows
        .map(|r| (u64::from(r), base.row(r as usize).to_vec()))
        .collect();
    g.insert_bulk(items, cfg.build_threads).map_err(other)?;
    Ok(g)
}

#[derive(Clone, Default)]
struct Sample {
    recall: f64,
    qps: Vec<f64>,
    p99: Vec<f64>,
    dist: f64,
    filters: f64,
    queries: usize,
}

fn median(v: &[f64]) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// Poora sweep: `out/<dataset>/<quantizer>/<workload>_<level>.csv` aur `graphs.csv` (build ka waqt, bytes). Jo workload
/// file pehle se hai use chhod deta hai (dobara chala sakte ho). `gammas` khaali = sirf ek graph par chalne wale modes
/// (RAM kam ho tab): tab har label ka graph bhi nahi.
pub fn sweep(
    cfg: &Config,
    kinds: &[Quantization],
    gammas: &[usize],
    mut base: Matrix,
    mut queries: Matrix,
) -> io::Result<()> {
    if cfg.metric == Metric::Cosine {
        (base, queries) = (unit(base), unit(queries));
    }
    let other = |e: wisedb_model::ModelError| io::Error::other(e.to_string());
    let dir = cfg.out.join(&cfg.dataset);
    fs::create_dir_all(&dir)?;
    let t = Instant::now();
    let (labels, loads) = workloads(&base, &queries);
    println!("labels {:.1}s", t.elapsed().as_secs_f64());
    // Ground truth: maanne wali rows par brute force.
    let kernels = simd::detect();
    let truth: Vec<Vec<Vec<u32>>> = loads
        .iter()
        .map(|w| {
            (0..queries.len())
                .into_par_iter()
                .map(|i| {
                    let q = queries.row(i);
                    let mut all: Vec<(f32, u32)> = labels[w.labels].rows[w.want[i] as usize]
                        .iter()
                        .map(|&r| {
                            let v = base.row(r as usize);
                            let d = match cfg.metric {
                                Metric::L2 => (kernels.l2sq)(q, v),
                                Metric::Dot | Metric::Cosine => -(kernels.dot)(q, v),
                            };
                            (d, r)
                        })
                        .collect();
                    all.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                    all.into_iter().take(K).map(|x| x.1).collect()
                })
                .collect()
        })
        .collect();
    let mut info = String::from("graph,quantizer,build_s,bytes_per_vec\n");
    let mut timed = |name: String, m: usize| -> io::Result<Hnsw> {
        let t = Instant::now();
        let g = build(cfg, &base, 0..base.len() as u32, m)?;
        let s = t.elapsed().as_secs_f64();
        println!("{name}: {s:.1}s");
        info.push_str(&format!(
            "{name},none,{s:.1},{}\n",
            g.memory_bytes() / base.len().max(1)
        ));
        Ok(g)
    };
    let m = cfg.ms[0];
    let mut graph = timed("base".into(), m)?;
    let mut gamma_graphs = Vec::new();
    for &g in gammas {
        gamma_graphs.push((g, timed(format!("gamma{g}"), m * g)?));
    }
    // Har label set ke wahi labels ke graph jo kisi query ko chahiye.
    let mut parts: Vec<HashMap<u32, Hnsw>> = Vec::new();
    for (i, l) in labels.iter().enumerate() {
        let t = Instant::now();
        let mut wanted: Vec<u32> = loads
            .iter()
            .filter(|w| w.labels == i)
            .flat_map(|w| w.want.iter().copied())
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        let mut graphs = HashMap::new();
        for v in wanted.into_iter().filter(|_| !gammas.is_empty()) {
            let rows = &l.rows[v as usize];
            if rows.len() >= GRAPH_FROM {
                graphs.insert(v, build(cfg, &base, rows.iter().copied(), m)?);
            }
        }
        let s = t.elapsed().as_secs_f64();
        let (bytes, n) = graphs
            .values()
            .fold((0, 0), |(b, n), g| (b + g.memory_bytes(), n + g.len()));
        println!("per_value {i}: {} graphs {s:.1}s", graphs.len());
        info.push_str(&format!(
            "per_value{i} ({} graphs / {n} rows),none,{s:.1},{}\n",
            graphs.len(),
            bytes / n.max(1)
        ));
        parts.push(graphs);
    }
    for &kind in kinds {
        if !kind.is_none() {
            // Upar ke graphs hi compress: iske baad f32 graph nahi rehta, isliye `none` list mein pehle ho.
            let all = std::iter::once(&mut graph)
                .chain(gamma_graphs.iter_mut().map(|g| &mut g.1))
                .chain(parts.iter_mut().flat_map(HashMap::values_mut));
            for g in all {
                g.quantize(kind, cfg.build_threads).map_err(other)?;
            }
            let mut line = |name: String, g: &Hnsw| {
                info.push_str(&format!(
                    "{name},{kind:?},,{}\n",
                    g.memory_bytes() / base.len().max(1)
                ));
            };
            line("base".into(), &graph);
            for (g, h) in &gamma_graphs {
                line(format!("gamma{g}"), h);
            }
        }
        let folder = dir.join(format!("{kind:?}").to_lowercase());
        fs::create_dir_all(&folder)?;
        for (w, truth) in loads.iter().zip(&truth) {
            let path = folder.join(format!("{}_{}.csv", w.name, w.level));
            if path.exists() {
                continue;
            }
            let bench = Bench {
                base: &base,
                metric: cfg.metric,
                graph: &graph,
                gammas: &gamma_graphs,
                labels: &labels[w.labels],
                parts: &parts[w.labels],
            };
            let text = one(cfg, &bench, w, &queries, truth, gammas);
            // Poora hone par hi file: beech mein rukne par ye workload dobara chalega.
            let tmp = path.with_extension("tmp");
            let mut f = fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            drop(f);
            fs::rename(&tmp, &path)?;
            println!("{kind:?} {} {} done", w.name, w.level);
        }
    }
    fs::write(dir.join("graphs.csv"), info)
}

// Ek workload ke saare (mode, ef), runs mein modes ka kram ulta karte hue.
fn one(
    cfg: &Config,
    bench: &Bench<'_>,
    w: &Workload,
    queries: &Matrix,
    truth: &[Vec<u32>],
    gammas: &[usize],
) -> String {
    let mut modes = vec![
        Mode::Pre,
        Mode::Post,
        Mode::Switch,
        Mode::Over,
        Mode::Acorn1,
    ];
    modes.extend(gammas.iter().map(|&g| Mode::Gamma(g)));
    if !gammas.is_empty() {
        modes.push(Mode::PerValue);
    }
    let mut points: Vec<Vec<Sample>> = vec![vec![Sample::default(); cfg.efs.len()]; modes.len()];
    let mut stop = vec![cfg.efs.len(); modes.len()];
    for run in 0..cfg.runs.max(1) {
        let mut turn: Vec<usize> = (0..modes.len()).collect();
        if run % 2 == 1 {
            turn.reverse();
        }
        for i in turn {
            for (e, &ef) in cfg.efs.iter().enumerate().take(stop[i]) {
                let mut st = SearchStats::default();
                let filters = Cell::new(0);
                let (mut lat, mut hits, mut asked) = (Vec::new(), 0.0, 0);
                // Garam karne ke liye kuch queries naap ke bahar.
                for (q, &want) in w.want.iter().enumerate().take(20) {
                    bench.search(modes[i], queries.row(q), want, ef, &mut st, &filters);
                }
                (st, _) = (SearchStats::default(), filters.replace(0));
                let all = Instant::now();
                for q in 0..queries.len() {
                    if q >= MIN_QUERIES && all.elapsed().as_secs_f64() > POINT_SECONDS {
                        break;
                    }
                    let t = Instant::now();
                    let got =
                        bench.search(modes[i], queries.row(q), w.want[q], ef, &mut st, &filters);
                    lat.push(t.elapsed().as_secs_f64());
                    hits += recall(&truth[q], &got, K);
                    asked += 1;
                }
                let n = asked.max(1) as f64;
                let p = &mut points[i][e];
                p.qps.push(n / lat.iter().sum::<f64>());
                lat.sort_by(f64::total_cmp);
                p.p99.push(lat[(lat.len() - 1) * 99 / 100] * 1e6);
                if run == 0 {
                    p.recall = hits / n;
                    p.dist = st.distance_computations as f64 / n;
                    p.filters = filters.get() as f64 / n;
                    p.queries = asked;
                    // Aage ke `ef` se kuch pata nahi chalega: recall poori, `ef` ka matlab nahi, ya bahut dheema.
                    let exact = modes[i] == Mode::Pre
                        || modes[i] == Mode::PerValue && bench.parts.is_empty();
                    if exact || p.recall >= 0.995 || p.qps[0] < 15.0 {
                        stop[i] = e + 1;
                        break;
                    }
                }
            }
        }
    }
    let wanted: HashSet<u32> = w.want.iter().copied().collect();
    // Query ke hisaab se ausat: bade cluster ko zyada queries maangti hain.
    let part = w
        .want
        .iter()
        .map(|&l| bench.labels.rows[l as usize].len() as f64)
        .sum::<f64>()
        / (w.want.len() * bench.labels.of.len()).max(1) as f64;
    let mut out = String::from(
        "workload,level,share,labels,mode,ef,n,queries,recall10,qps_1t,p99_us,dist_per_query,filters_per_query\n",
    );
    for (i, mode) in modes.iter().enumerate() {
        for (p, ef) in points[i].iter().zip(&cfg.efs).take(stop[i]) {
            out.push_str(&format!(
                "{},{},{part:.5},{},{},{ef},{},{},{:.4},{:.1},{:.0},{:.0},{:.0}\n",
                w.name,
                w.level,
                wanted.len(),
                mode_name(*mode),
                bench.labels.of.len(),
                p.queries,
                p.recall,
                median(&p.qps),
                median(&p.p99),
                p.dist,
                p.filters,
            ));
        }
    }
    out
}
