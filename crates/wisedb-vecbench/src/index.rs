//! `VectorIndex` trait aur variants ki registry. Aage ke din (Day 62-65) bas naya variant yahan register karenge.

use wisedb_model::{FlatIndex, Hnsw, HnswParams, Metric, SearchStats};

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
}

/// Benchmark hone wala index. Ids = base matrix mein row number.
pub trait VectorIndex: Send + Sync {
    /// Saare vectors se index banao.
    fn build(&mut self, base: &Matrix) -> Result<(), String>;
    /// Top-`k` ids (nazdeek pehle). `ef` graph wale index ki beam hai (flat ise ignore karta hai).
    fn search(&self, q: &[f32], k: usize, ef: usize, st: &mut SearchStats) -> Vec<u32>;
    /// Index ki RAM (vectors samet) ka andaaza.
    fn memory_bytes(&self) -> usize;
    /// Kya `ef` se nateeja badalta hai? (nahi to sweep mein ek hi point)
    fn uses_ef(&self) -> bool {
        true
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
    graph: Option<Hnsw>,
}

impl VectorIndex for HnswFlat {
    fn build(&mut self, base: &Matrix) -> Result<(), String> {
        let params = HnswParams {
            m: self.params.m,
            ef_construction: self.params.ef_construction,
            ..HnswParams::default()
        };
        let mut g = Hnsw::new(base.dim, self.params.metric, params).map_err(|e| e.to_string())?;
        for i in 0..base.len() {
            g.insert(i as u64, base.row(i).to_vec())
                .map_err(|e| e.to_string())?;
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
}

/// Variant banao. `None` = abhi implement nahi hua (report mein "n/a").
pub fn make(variant: &str, params: &BuildParams, dim: usize) -> Option<Box<dyn VectorIndex>> {
    match variant {
        "flat" => Some(Box::new(Flat(FlatIndex::new(dim, params.metric), 0))),
        "hnsw_flat" => Some(Box::new(HnswFlat {
            params: params.clone(),
            graph: None,
        })),
        _ => None,
    }
}
