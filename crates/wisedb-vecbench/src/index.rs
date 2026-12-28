//! `VectorIndex` trait aur variants ki registry. Aage ke din (Day 62-65) bas naya variant yahan register karenge.

use wisedb_model::{
    default_nlist, FlatIndex, Hnsw, HnswOptions, HnswParams, Ivf, IvfParams, Metric, Reorder,
    SearchStats, Vamana, VamanaParams,
};

use crate::data::Matrix;

/// Harness ke saare variants ke naam. Jo abhi nahi bana wo report mein "n/a" aata hai.
pub const ALL_VARIANTS: &[&str] = &[
    "flat",
    "ivf_flat",
    "ivf_sq8",
    "ivf_pq",
    "hnsw_flat",
    "hnsw_sq8",
    "hnsw_pq",
    "nsg",
    "vamana",
    "diskann",
    "post_filter",
    "pre_filter",
    "acorn1",
    "acorn_gamma",
    "per_value",
];

/// Ek build ke parameters.
#[derive(Clone, Debug)]
pub struct BuildParams {
    /// Distance metric.
    pub metric: Metric,
    /// Graph ka `M`.
    pub m: usize,
    /// Build ke waqt beam.
    pub ef_construction: usize,
    /// Build ke threads (1 = deterministic).
    pub threads: usize,
}

/// Benchmark hone wala index. Ids = base matrix mein row number.
pub trait VectorIndex: Send + Sync {
    /// Saare vectors se index banao.
    fn build(&mut self, base: &Matrix) -> Result<(), String>;
    /// Top-`k` ids (nazdeek pehle). `ef` graph wale index ki beam, IVF ka `nprobe` (flat ise ignore karta hai).
    fn search(&self, q: &[f32], k: usize, ef: usize, st: &mut SearchStats) -> Vec<u32>;
    /// Index ki RAM (vectors samet) ka andaaza.
    fn memory_bytes(&self) -> usize;
    /// Kya `ef` se nateeja badalta hai? (nahi to sweep mein ek hi point)
    fn uses_ef(&self) -> bool {
        true
    }
    /// Recall target (0..=1) ke liye index ka chuna `ef`. `None` = ye index tune nahi karta.
    fn tune_ef(&self, _target: f64) -> Option<usize> {
        None
    }
}

// Exact brute force.
struct Flat(FlatIndex, usize);

impl VectorIndex for Flat {
    fn build(&mut self, base: &Matrix) -> Result<(), String> {
        for i in 0..base.len() {
            self.0
                .insert(i as u64, base.row(i).to_vec())
                .map_err(|e| e.to_string())?;
        }
        self.1 = base.len() * (base.dim * 4 + 48); // vector + BTreeMap entry ka overhead
        Ok(())
    }
    fn search(&self, q: &[f32], k: usize, _ef: usize, st: &mut SearchStats) -> Vec<u32> {
        st.distance_computations += self.0.len() as u64; // brute force: har vector
        self.0
            .search(q, k, None)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id as u32)
            .collect()
    }
    fn memory_bytes(&self) -> usize {
        self.1
    }
    fn uses_ef(&self) -> bool {
        false
    }
}

// Current HNSW-Flat.
struct HnswFlat {
    params: BuildParams,
    options: HnswOptions,
    reorder: Option<Reorder>,
    graph: Option<Hnsw>,
}

/// `hnsw_flat@<spec>` ka spec: `all` (default flags) ya `legacy` (sab band), uske baad `+flag` / `-flag`.
/// Flags: `vec`, `links`, `pool`, `simd`, `norm`, `prefetch`, `sorted`, `f16`, `patienceN`. Jaise `legacy+simd`,
/// `all-prefetch`, `all+patience16`. (`+bfs` / `+rcm` [`parse_spec`] sambhalta hai.)
pub fn parse_options(spec: &str) -> Option<HnswOptions> {
    let end = spec.find(['+', '-']).unwrap_or(spec.len());
    let mut o = match &spec[..end] {
        "all" => HnswOptions::default(),
        "legacy" => HnswOptions::legacy(),
        _ => return None,
    };
    let mut rest = &spec[end..];
    while !rest.is_empty() {
        let on = rest.starts_with('+');
        let end = rest[1..].find(['+', '-']).map_or(rest.len(), |i| i + 1);
        let flag = match &rest[1..end] {
            "vec" => &mut o.flat_vectors,
            "links" => &mut o.flat_links,
            "pool" => &mut o.visited_pool,
            "simd" => &mut o.simd,
            "norm" => &mut o.normalize_cosine,
            "prefetch" => &mut o.prefetch,
            "sorted" => &mut o.sorted_queue,
            "f16" => &mut o.f16,
            other => {
                let n = other.strip_prefix("patience")?.parse().ok()?;
                o.patience = if on { n } else { 0 };
                rest = &rest[end..];
                continue;
            }
        };
        *flag = on;
        rest = &rest[end..];
    }
    Some(o)
}

/// [`parse_options`] + build ke baad wala reorder (`+bfs` / `+rcm`, spec ke aakhir mein).
pub fn parse_spec(spec: &str) -> Option<(HnswOptions, Option<Reorder>)> {
    let (rest, reorder) = if let Some(rest) = spec.strip_suffix("+bfs") {
        (rest, Some(Reorder::Bfs))
    } else if let Some(rest) = spec.strip_suffix("+rcm") {
        (rest, Some(Reorder::Rcm))
    } else {
        (spec, None)
    };
    Some((parse_options(rest)?, reorder))
}

impl VectorIndex for HnswFlat {
    fn build(&mut self, base: &Matrix) -> Result<(), String> {
        let params = HnswParams {
            m: self.params.m,
            ef_construction: self.params.ef_construction,
            ..HnswParams::default()
        };
        let mut g = Hnsw::with_options(base.dim, self.params.metric, params, self.options)
            .map_err(|e| e.to_string())?;
        let items = (0..base.len())
            .map(|i| (i as u64, base.row(i).to_vec()))
            .collect();
        g.insert_bulk(items, self.params.threads)
            .map_err(|e| e.to_string())?;
        if let Some(kind) = self.reorder {
            g.reorder(kind);
        }
        self.graph = Some(g);
        Ok(())
    }
    fn search(&self, q: &[f32], k: usize, ef: usize, st: &mut SearchStats) -> Vec<u32> {
        let Some(g) = &self.graph else {
            return Vec::new();
        };
        g.search_with_stats(q, k, ef, None, st)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id as u32)
            .collect()
    }
    fn memory_bytes(&self) -> usize {
        self.graph.as_ref().map_or(0, Hnsw::memory_bytes)
    }
    fn tune_ef(&self, target: f64) -> Option<usize> {
        self.graph.as_ref()?.tune_ef(target, 10, 200)
    }
}

/// Pehle se bana graph (A/B: ek build, kai layouts).
pub struct Prebuilt(pub Hnsw);

impl VectorIndex for Prebuilt {
    fn build(&mut self, _base: &Matrix) -> Result<(), String> {
        Err("graph pehle se bana hai".into())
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
        self.0.tune_ef(target, 10, 200)
    }
}

// IVF-Flat; `ef` = `nprobe`.
struct IvfFlat {
    params: BuildParams,
    lists: Lists,
    index: Option<Ivf>,
}

/// `ivf_flat@<spec>`: kitni lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lists {
    /// Library ka default ([`default_nlist`]).
    Auto,
    /// `x4` = `4 * sqrt(n)`.
    PerRoot(usize),
    /// Seedhi ginti.
    Fixed(usize),
}

impl Lists {
    /// `all` / `x<guna>` / ginti.
    pub fn parse(spec: &str) -> Option<Self> {
        Some(match (spec, spec.strip_prefix('x')) {
            ("all", _) => Self::Auto,
            (_, Some(times)) => Self::PerRoot(times.parse().ok()?),
            _ => Self::Fixed(spec.parse().ok()?),
        })
    }

    /// `n` vectors ke liye ginti.
    pub fn count(self, n: usize) -> usize {
        match self {
            Self::Auto => default_nlist(n),
            Self::PerRoot(times) => (times as f64 * (n as f64).sqrt()) as usize,
            Self::Fixed(count) => count,
        }
    }
}

impl VectorIndex for IvfFlat {
    fn build(&mut self, base: &Matrix) -> Result<(), String> {
        let params = IvfParams {
            nlist: self.lists.count(base.len()),
            ..IvfParams::default()
        };
        let mut ivf = Ivf::new(base.dim, self.params.metric, params).map_err(|e| e.to_string())?;
        let items = (0..base.len())
            .map(|i| (i as u64, base.row(i).to_vec()))
            .collect();
        ivf.insert_bulk(items, self.params.threads)
            .map_err(|e| e.to_string())?;
        self.index = Some(ivf);
        Ok(())
    }
    fn search(&self, q: &[f32], k: usize, ef: usize, st: &mut SearchStats) -> Vec<u32> {
        let Some(ivf) = &self.index else {
            return Vec::new();
        };
        ivf.search_with_stats(q, k, ef, None, st)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id as u32)
            .collect()
    }
    fn memory_bytes(&self) -> usize {
        self.index.as_ref().map_or(0, Ivf::memory_bytes)
    }
    fn tune_ef(&self, target: f64) -> Option<usize> {
        Some(self.index.as_ref()?.tune_nprobe(target, 10, 200, 1))
    }
}

// Ek layer ka graph, RAM mein: Vamana ya NSG jaisa. HNSW ki layer 0 ke barabar links ke liye `R = 2M`; `L` = ef_construction.
struct Flatten {
    params: BuildParams,
    nsg: bool,
    graph: Option<Vamana>,
}

impl VectorIndex for Flatten {
    fn build(&mut self, base: &Matrix) -> Result<(), String> {
        let (r, l) = (self.params.m * 2, self.params.ef_construction);
        let params = if self.nsg {
            VamanaParams::nsg(r, l)
        } else {
            VamanaParams {
                r,
                l,
                ..VamanaParams::default()
            }
        };
        let row = |i: usize| base.row(i);
        let (n, threads) = (base.len(), self.params.threads);
        let g = Vamana::build(base.dim, self.params.metric, params, n, row, threads)
            .map_err(|e| e.to_string())?;
        println!(
            "  average padosi {:.1}, entry se pahunch {} / {n}",
            g.mean_degree(),
            g.reachable()
        );
        self.graph = Some(g);
        Ok(())
    }
    fn search(&self, q: &[f32], k: usize, ef: usize, st: &mut SearchStats) -> Vec<u32> {
        let Some(g) = &self.graph else {
            return Vec::new();
        };
        g.search(q, k, ef, st)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id as u32)
            .collect()
    }
    fn memory_bytes(&self) -> usize {
        self.graph.as_ref().map_or(0, Vamana::memory_bytes)
    }
}

/// Variant banao. `None` = abhi implement nahi hua (report mein "n/a"). `hnsw_flat@<spec>` = [`parse_options`],
/// `ivf_flat@<spec>` = [`Lists::parse`].
pub fn make(variant: &str, params: &BuildParams, dim: usize) -> Option<Box<dyn VectorIndex>> {
    let (name, spec) = variant.split_once('@').unwrap_or((variant, "all"));
    match name {
        "flat" => Some(Box::new(Flat(FlatIndex::new(dim, params.metric), 0))),
        "ivf_flat" => Some(Box::new(IvfFlat {
            params: params.clone(),
            lists: Lists::parse(spec)?,
            index: None,
        })),
        "vamana" | "nsg" => Some(Box::new(Flatten {
            params: params.clone(),
            nsg: name == "nsg",
            graph: None,
        })),
        "hnsw_flat" => {
            let (options, reorder) = parse_spec(spec)?;
            Some(Box::new(HnswFlat {
                params: params.clone(),
                options,
                reorder,
                graph: None,
            }))
        }
        _ => None,
    }
}
