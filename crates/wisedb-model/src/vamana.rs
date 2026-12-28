//! Vamana graph (Day 65): ek hi layer ka graph jise SSD par rakhna sasta hai, aur us par bana DiskANN index.
//!
//! - **Graph** (`vamana/build.rs`): har node ke zyada se zyada `r` padosi. Padosi *robust prune* se chunte hain: `alpha`
//!   guna se paas wala raasta pehle se ho to naya link nahi. `alpha > 1` kuch lambe links bachata hai, isliye search kam
//!   kadmon mein pahunchti hai: disk par har kadam ek read hai.
//! - **[`Vamana`]**: graph aur vectors dono RAM mein (harness mein HNSW se tulna, aur NSG jaisa roop [`VamanaParams::nsg`]).
//! - **[`DiskIndex`]** (`vamana/disk.rs`): graph + poore vectors SSD par, RAM mein sirf PQ codes, entry aur garam nodes.
//! - **`DiskAnn`** (`vamana/live.rs`): disk file + RAM mein naye vectors ka chhota graph; database yahi chalata hai.
//!
//! Sab kuch squared L2 mein chalta hai: cosine aur dot ke vectors pehle us jagah le jaaye jaate hain jahan L2 ka kram wahi ho
//! (`vamana/space.rs`). Lautaya distance hamesha asli vectors se.
//!
//! Faisle aur naap: `docs/decisions/0065-diskann-vamana.md`.

use std::cell::Cell;
use std::sync::atomic::AtomicBool;

use crate::error::{ModelError, Result};
use crate::hnsw::SearchStats;
use crate::hnsw_store::Aligned;
use crate::quant::Work;
use crate::schema::Metric;
use crate::vector::is_finite;

mod build;
mod disk;
mod live;
mod make;
mod space;
#[cfg(test)]
mod tests;
use build::{build, walk, Graph, Scratch};
pub use disk::{DiskIndex, DiskOptions, DiskSearch, DiskStats};
pub use live::DiskAnnMetrics;
pub(crate) use live::{is_disk_file, remove_disk_files, DiskAnn};
pub use make::{DiskBuilder, DiskTarget};
use space::Space;

/// Search ki beam (`L`) na di ho to.
pub const DEFAULT_SEARCH_LIST: usize = 64;

/// Itni ya kam matching rows ho to sab par exact distance disk graph ke filtered walk se sasta hai. `rows` = table ki rows.
pub fn prefilter_threshold_disk(rows: u64, k: usize, l: usize) -> usize {
    // Walk mein lagbhag `max(l, 3k * rows / matched)` reads, exact mein `matched` reads: dono barabar kahan.
    let cross = (3.0 * k as f64 * rows as f64).sqrt() as usize;
    cross.max(l).min(rows as usize)
}

/// Graph ke parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VamanaParams {
    /// Har node ke zyada se zyada padosi.
    pub r: usize,
    /// Build ke waqt beam.
    pub l: usize,
    /// Prune kitna dheela: **squared** doori par lagta hai (Microsoft ke DiskANN jaisa). 1 = sirf seedha paas wala raasta.
    pub alpha: f32,
    /// Do chakkar: pehla `alpha` 1 par, dusra asli `alpha` par. `false` = ek hi.
    pub two_pass: bool,
    /// Nodes jodne ka kram, sample waghera. Ek thread + wahi seed = wahi graph.
    pub seed: u64,
}

impl Default for VamanaParams {
    fn default() -> Self {
        Self {
            r: 64,
            l: 100,
            alpha: 1.2,
            two_pass: true,
            seed: 0x5EED,
        }
    }
}

impl VamanaParams {
    /// NSG jaisa graph isi machinery se: MRNG prune (`alpha` 1), ek chakkar, shuruaat medoid se, aur har node tak raasta
    /// pakka. Asli NSG pehle poora kNN graph banata hai; yahan candidates seedhe build ki search se aate hain.
    pub fn nsg(r: usize, l: usize) -> Self {
        Self {
            r,
            l,
            alpha: 1.0,
            two_pass: false,
            ..Self::default()
        }
    }

    // Bekaar values se bachao: khaali beam ya 1 padosi wala graph juda nahi rehta.
    fn checked(self) -> Result<Self> {
        if self.r < 2 || self.l == 0 || !self.alpha.is_finite() || self.alpha < 1.0 {
            return Err(ModelError::InvalidSchema(
                "vamana: r >= 2, l >= 1 aur alpha >= 1 chahiye".into(),
            ));
        }
        Ok(self)
    }
}

// Vector ki lambai aur values theek hain?
fn check_vec(dim: usize, v: &[f32]) -> Result<()> {
    if v.len() != dim {
        return Err(ModelError::TypeMismatch(format!(
            "dim {dim} chahiye, {} mila",
            v.len()
        )));
    }
    if !is_finite(v) {
        return Err(ModelError::TypeMismatch("NaN/infinity vector".into()));
    }
    Ok(())
}

thread_local! {
    // Har thread ki apni kaapi, taaki har query par memory na maangni pade.
    static SCRATCH: Cell<Option<Box<Scratch>>> = const { Cell::new(None) };
}

fn with_scratch<T>(f: impl FnOnce(&mut Scratch) -> T) -> T {
    let mut s = SCRATCH.with(Cell::take).unwrap_or_default();
    let out = f(&mut s);
    SCRATCH.with(|c| c.set(Some(s)));
    out
}

/// Vamana graph aur uske vectors, dono RAM mein. Sirf bulk build: naye vector jodne ka raasta `DiskAnn` mein hai.
#[derive(Debug)]
pub struct Vamana {
    space: Space,
    points: Aligned,
    graph: Graph,
}

impl Vamana {
    /// `n` vectors (`row(i)`) ka graph. Ids = `0..n`.
    pub fn build<'a>(
        dim: usize,
        metric: Metric,
        params: VamanaParams,
        n: usize,
        row: impl Fn(usize) -> &'a [f32],
        threads: usize,
    ) -> Result<Self> {
        let params = params.checked()?;
        let mut space = Space::new(dim, metric)?;
        for i in 0..n {
            check_vec(dim, row(i))?;
            space.note(row(i));
        }
        let mut points = Aligned::new(space.dims());
        points.reserve_exact(n);
        let mut buf = Vec::new();
        for i in 0..n {
            space.place(row(i), &mut buf);
            points.push(&buf);
        }
        let stop = AtomicBool::new(false);
        let work = Work {
            threads,
            stop: &stop,
        };
        // `stop` kabhi nahi lagta, isliye `None` yahan aa hi nahi sakta.
        let graph = build(&points, &params, space.kernels, &work)
            .ok_or_else(|| ModelError::InvalidSchema("vamana build ruk gaya".into()))?;
        Ok(Self {
            space,
            points,
            graph,
        })
    }

    /// Vectors ki ginti.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Khaali?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Vectors + links ki RAM.
    pub fn memory_bytes(&self) -> usize {
        self.points.memory_bytes() + self.graph.memory_bytes()
    }

    /// Ek node ke average padosi.
    pub fn mean_degree(&self) -> f64 {
        let links: usize = (0..self.len() as u32)
            .map(|n| self.graph.get(n).len())
            .sum();
        links as f64 / self.len().max(1) as f64
    }

    /// Entry se kitne nodes tak raasta hai (sab hone chahiye).
    pub fn reachable(&self) -> usize {
        self.graph.reachable()
    }

    /// Sabse nazdeek `k`: `(id, distance)`, paas wala pehle (barabari par chhota id). `l` = beam (`max(l, k)`).
    pub fn search(
        &self,
        query: &[f32],
        k: usize,
        l: usize,
        st: &mut SearchStats,
    ) -> Result<Vec<(u64, f32)>> {
        check_vec(self.space.dim, query)?;
        if k == 0 || self.is_empty() {
            return Ok(Vec::new());
        }
        let mut aim = Vec::new();
        self.space.aim(query, &mut aim);
        let mut found = with_scratch(|sc| {
            let l = l.max(k);
            let starts = [self.graph.entry];
            let list = |n: u32, out: &mut Vec<u32>| out.extend_from_slice(self.graph.get(n));
            walk(
                &self.points,
                self.space.kernels,
                &aim,
                &starts,
                l,
                &list,
                sc,
                st,
            );
            // Beam pehle se kram mein hai: distance asli roop mein sirf `k` ka.
            sc.beam
                .nearest(k)
                .map(|n| {
                    let d = self.space.measured(query, self.points.get(n as usize));
                    (u64::from(n), d)
                })
                .collect::<Vec<_>>()
        });
        found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        Ok(found)
    }
}
