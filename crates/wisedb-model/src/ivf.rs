//! IVF-Flat (inverted file) index: vectors `nlist` lists mein bante hote hain, har list ka ek centroid (k-means,
//! `ivf/kmeans.rs`).
//!
//! - **Search:** query ke `nprobe` sabse paas wale centroids ki lists poori scan, top-`k`. `nprobe = nlist` = brute force,
//!   bilkul wahi jawab ([`crate::FlatIndex`]).
//! - **Lists:** har list ke vectors ek aligned buffer mein ek ke baad ek, taaki SIMD scan ko memory seedhi line mein mile.
//! - **Insert:** sabse paas wale centroid ki list ke ant mein. **Delete:** tombstone bit; jagah compaction par khaali.
//! - **Drift:** data badalne par centroids purane padte hain. Naap aur ilaaj `ivf/upkeep.rs` mein.
//!
//! HNSW se: build bahut tez, memory kam (links nahi), par usi recall par query aam taur par dheemi. Kab kaunsa:
//! `docs/decisions/0059`.
//!
//! Ye module sirf algorithm hai: storage, transactions aur locking `ann.rs` / `indexer.rs` mein.

use std::collections::{BinaryHeap, HashMap};
use std::sync::atomic::AtomicBool;

use crate::error::{ModelError, Result};
use crate::hnsw::{OrdF32, SearchStats};
use crate::hnsw_store::Aligned;
use crate::quant::Work;
use crate::schema::Metric;
use crate::simd::{self, Kernels};
use crate::vector::is_finite;

mod kmeans;
mod persist;
#[cfg(test)]
mod tests;
mod tune;
mod upkeep;
use kmeans::Owner;
pub(crate) use kmeans::{normalize, spread, KMeans, Rng};
pub(crate) use tune::{nprobe_for_k, nprobe_for_share, tune_on};
use upkeep::Drift;
pub use upkeep::IvfMetrics;
pub(crate) use upkeep::Rework;

/// `nprobe` na diya ho to: 1M SIFT par recall@10 ~0.97, HNSW ke default (`ef` 64) jitni.
pub const DEFAULT_NPROBE: usize = 64;
// Isse kam vectors par (khud `nlist` na bataya ho to) ek hi list: poora scan waise bhi microseconds ka hai.
const ONE_LIST_BELOW: usize = 1_000;
// Training sample kam se kam itna, ya har centroid par itne vectors.
const TRAIN_MIN: usize = 100_000;
const TRAIN_PER_LIST: usize = 50;
// Bulk load ke vectors itne-itne ke tukdon mein: lists mein baante hue tukde turant free hote hain.
const STAGE: usize = 4_096;

/// Index ke parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IvfParams {
    /// Kitni lists. `0` = training ke waqt ke vectors se ([`default_nlist`]). Vectors isse kam hon to utni hi.
    pub nlist: usize,
    /// k-means ka seed: wahi data + wahi seed = wahi index.
    pub seed: u64,
    /// k-means har chakkar mein sample ka ek hissa hi dekhe (bahut bade data par tez, thoda mota).
    pub mini_batch: bool,
}

impl Default for IvfParams {
    fn default() -> Self {
        Self {
            nlist: 0,
            seed: 0x5EED,
            mini_batch: false,
        }
    }
}

/// `n` vectors ke liye default lists: `4 * sqrt(n)`; 1,000 se kam par ek hi.
pub fn default_nlist(n: usize) -> usize {
    if n < ONE_LIST_BELOW {
        1
    } else {
        (4.0 * (n as f64).sqrt()) as usize
    }
}

// Ek list: sab kuch insert ke kram mein. Compaction / split ke alawa sirf ant mein judta hai.
#[derive(Debug)]
struct List {
    ids: Vec<u64>,
    vectors: Aligned,
    // Cosine mein har vector ki lambai (warna khaali): vectors asli roop mein hi rehte hain, taaki distance theek wahi
    // nikle jo brute force ka hai.
    norms: Vec<f32>,
    // Tombstone bitmap.
    dead: Vec<u64>,
    dead_count: usize,
}

impl List {
    fn new(dim: usize) -> Self {
        Self {
            ids: Vec::new(),
            vectors: Aligned::new(dim),
            norms: Vec::new(),
            dead: Vec::new(),
            dead_count: 0,
        }
    }

    fn len(&self) -> usize {
        self.ids.len()
    }

    fn live(&self) -> usize {
        self.ids.len() - self.dead_count
    }

    #[inline]
    fn is_dead(&self, i: usize) -> bool {
        self.dead[i / 64] >> (i % 64) & 1 == 1
    }

    fn kill(&mut self, i: usize) {
        self.dead[i / 64] |= 1 << (i % 64);
        self.dead_count += 1;
    }

    fn reserve(&mut self, extra: usize, cosine: bool) {
        self.ids.reserve_exact(extra);
        self.vectors.reserve_exact(extra);
        if cosine {
            self.norms.reserve_exact(extra);
        }
        self.dead
            .reserve_exact((self.ids.len() + extra).div_ceil(64) - self.dead.len());
    }

    // `norm` sirf cosine mein `Some`.
    fn push(&mut self, id: u64, v: &[f32], norm: Option<f32>) {
        if self.ids.len() == self.ids.capacity() {
            // Dugna nahi: chhoti lists mein aadhi RAM khaali padi rehti.
            self.reserve(self.ids.len() / 4 + 4, norm.is_some());
        }
        if self.ids.len().is_multiple_of(64) {
            self.dead.push(0);
        }
        self.ids.push(id);
        self.vectors.push(v);
        self.norms.extend(norm);
    }

    // Zinda rows ki jagah.
    fn alive(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.len()).filter(|&i| !self.is_dead(i))
    }

    fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.ids.capacity() * 8
            + self.vectors.memory_bytes()
            + self.norms.capacity() * 4
            + self.dead.capacity() * 8
    }
}

// Id kis list mein kahan.
#[derive(Clone, Copy, Debug)]
struct Place {
    list: u32,
    at: u32,
}

/// [`Ivf::plan_insert`] ka nateeja: list chun li, bas jodna baaki.
#[derive(Debug)]
#[must_use = "`finish_insert` ke bina vector index mein nahi jaata"]
pub(crate) struct PlannedAppend {
    vector: Vec<f32>,
    owner: Owner,
}

/// IVF-Flat index.
#[derive(Debug)]
pub struct Ivf {
    params: IvfParams,
    metric: Metric,
    dim: usize,
    kernels: &'static Kernels,
    // Hamesha kam se kam ek (training se pehle: zero vector). Cosine mein unit length.
    centroids: Aligned,
    lists: Vec<List>,
    places: HashMap<u64, Place>,
    // Bulk load ke vectors jo abhi kisi list mein nahi ([`Self::link`] baantega). Search inhe nahi dekhti.
    staged: Vec<(Vec<u64>, Aligned)>,
    drift: Drift,
}

impl Ivf {
    /// Khaali index. `dim >= 1` chahiye.
    pub fn new(dim: usize, metric: Metric, params: IvfParams) -> Result<Self> {
        if dim == 0 {
            return Err(ModelError::InvalidSchema("ivf: dim >= 1 chahiye".into()));
        }
        let mut centroids = Aligned::new(dim);
        centroids.push(&vec![0.0; dim]);
        Ok(Self {
            params,
            metric,
            dim,
            kernels: simd::detect(),
            centroids,
            lists: vec![List::new(dim)],
            places: HashMap::new(),
            staged: Vec::new(),
            drift: Drift::default(),
        })
    }

    /// Live vectors ki ginti.
    pub fn len(&self) -> usize {
        self.places.len() + self.staged.iter().map(|s| s.0.len()).sum::<usize>()
    }

    /// Koi live vector nahi?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Vectors ki lambai.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Abhi kitni lists hain.
    pub fn nlist(&self) -> usize {
        self.lists.len()
    }

    /// Parameters.
    pub fn params(&self) -> IvfParams {
        self.params
    }

    /// Delete ho chuke vectors jo abhi bhi lists mein jagah le rahe hain.
    pub fn dead(&self) -> usize {
        self.lists.iter().map(|l| l.dead_count).sum()
    }

    /// Index ki RAM: vectors, ids, centroids, id ka naksha.
    pub fn memory_bytes(&self) -> usize {
        let lists: usize = self.lists.iter().map(List::memory_bytes).sum();
        let staged: usize = self
            .staged
            .iter()
            .map(|(ids, v)| ids.capacity() * 8 + v.memory_bytes())
            .sum();
        // Hash table: har slot (id, place) + 1 control byte, aur 7/8 tak hi bharta hai.
        let map = self.places.capacity() * 8 / 7 * (std::mem::size_of::<(u64, Place)>() + 1);
        lists + staged + map + self.centroids.memory_bytes()
    }

    fn cosine(&self) -> bool {
        self.metric == Metric::Cosine
    }

    fn check_vec(&self, v: &[f32]) -> Result<()> {
        if v.len() != self.dim {
            return Err(ModelError::TypeMismatch(format!(
                "dim {} chahiye, {} mila",
                self.dim,
                v.len()
            )));
        }
        if !is_finite(v) {
            return Err(ModelError::TypeMismatch("NaN/infinity vector".into()));
        }
        Ok(())
    }

    // Vector ki lambai, usi kernel se jisse `score_cosine` nikaalta hai (last bit tak wahi).
    fn norm(&self, v: &[f32]) -> Option<f32> {
        self.cosine().then(|| (self.kernels.dot)(v, v).sqrt())
    }

    // Vectors centroid se milane wale roop mein: cosine ho to unit length.
    fn prepared<'a>(&self, from: impl Iterator<Item = &'a [f32]>) -> Aligned {
        let mut out = Aligned::new(self.dim);
        let mut buf = Vec::with_capacity(self.dim);
        for v in from {
            buf.clear();
            buf.extend_from_slice(v);
            if self.cosine() {
                normalize(&mut buf);
            }
            out.push(&buf);
        }
        out
    }

    // ---- likhna

    /// Vector jodo (id pehle se ho to badlo).
    pub fn insert(&mut self, id: u64, vector: &[f32]) -> Result<()> {
        let plan = self.plan_insert(vector)?;
        self.finish_insert(id, plan);
        Ok(())
    }

    /// Insert ka mehnga hissa (sabse paas wala centroid), index badle bina.
    pub(crate) fn plan_insert(&self, vector: &[f32]) -> Result<PlannedAppend> {
        self.check_vec(vector)?;
        let one = self.prepared(std::iter::once(vector));
        let mut owner = [(0, 0.0)];
        kmeans::nearest(self.kernels, &self.centroids, &one, 0, &mut owner);
        Ok(PlannedAppend {
            vector: vector.to_vec(),
            owner: owner[0],
        })
    }

    /// Insert ka chhota hissa: list ke ant mein likhna.
    pub(crate) fn finish_insert(&mut self, id: u64, plan: PlannedAppend) {
        // Beech mein centroids badal gaye hon to list purani ho sakti hai, par hoti zaroor hai (`nlist` ghat-ta nahi).
        self.append(id, &plan.vector, plan.owner);
        self.drift.note(plan.owner.1);
    }

    fn append(&mut self, id: u64, vector: &[f32], (list, _): Owner) {
        self.delete(id);
        let norm = self.norm(vector);
        let to = &mut self.lists[list as usize];
        let at = to.len() as u32;
        to.push(id, vector, norm);
        self.places.insert(id, Place { list, at });
    }

    /// Hatao (tombstone); tha to `true`.
    pub fn delete(&mut self, id: u64) -> bool {
        let Some(p) = self.places.remove(&id) else {
            return false;
        };
        self.lists[p.list as usize].kill(p.at as usize);
        true
    }

    /// Bulk load: vector jodo par list mein abhi nahi ([`Self::link`] ke baad search ko dikhega). `id` naya hona chahiye.
    pub(crate) fn push_unlinked(&mut self, id: u64, vector: &[f32]) -> Result<()> {
        self.check_vec(vector)?;
        if self.staged.last().is_none_or(|s| s.0.len() >= STAGE) {
            let mut vectors = Aligned::new(self.dim);
            vectors.reserve_exact(STAGE);
            self.staged.push((Vec::with_capacity(STAGE), vectors));
        }
        if let Some((ids, vectors)) = self.staged.last_mut() {
            ids.push(id);
            vectors.push(vector);
        }
        Ok(())
    }

    /// Kai vectors ek saath. Khaali index ho to isi data se centroids bhi seekhe jaate hain. Koi vector galat ho to kuch
    /// nahi judta.
    pub fn insert_bulk(&mut self, items: Vec<(u64, Vec<f32>)>, threads: usize) -> Result<()> {
        for (_, v) in &items {
            self.check_vec(v)?;
        }
        for (id, v) in items {
            self.push_unlinked(id, &v)?;
        }
        self.link(threads, &AtomicBool::new(false));
        Ok(())
    }

    /// Jode hue vectors ko lists mein baanto; index mein pehle se kuch na ho to pehle k-means. `false` = `stop` se roka
    /// gaya, index adhoora hai: phenk do.
    pub(crate) fn link(&mut self, threads: usize, stop: &AtomicBool) -> bool {
        let work = Work { threads, stop };
        let fresh = self.places.is_empty() && self.dead() == 0;
        if fresh && !self.staged.is_empty() {
            let Some(centroids) = self.learn(&work) else {
                return false;
            };
            self.lists = (0..centroids.len()).map(|_| List::new(self.dim)).collect();
            self.centroids = centroids;
        }
        let staged = std::mem::take(&mut self.staged);
        let mut owners: Vec<Vec<Owner>> = Vec::with_capacity(staged.len());
        for (ids, vectors) in &staged {
            let mut out = vec![(0, 0.0); ids.len()];
            let unit;
            let points = if self.cosine() {
                unit = self.prepared((0..ids.len()).map(|i| vectors.get(i)));
                &unit
            } else {
                vectors
            };
            if !kmeans::assign(self.kernels, &self.centroids, points, &mut out, &work) {
                return false;
            }
            owners.push(out);
        }
        let mut sizes = vec![0usize; self.lists.len()];
        owners
            .iter()
            .flatten()
            .for_each(|o| sizes[o.0 as usize] += 1);
        let cosine = self.cosine();
        for (list, &size) in self.lists.iter_mut().zip(&sizes) {
            list.reserve(size, cosine);
        }
        self.places.reserve(sizes.iter().sum());
        let mut error = 0.0;
        for ((ids, vectors), owners) in staged.into_iter().zip(owners) {
            for (i, (id, owner)) in ids.into_iter().zip(owners).enumerate() {
                self.append(id, vectors.get(i), owner);
                error += f64::from(owner.1);
                if !fresh {
                    self.drift.note(owner.1);
                }
            }
        }
        if fresh {
            self.drift = Drift::after_training(self.len(), error, self.imbalance());
        }
        true
    }

    // Jode hue vectors ke sample se centroids.
    fn learn(&self, work: &Work<'_>) -> Option<Aligned> {
        let n = self.len();
        let k = match self.params.nlist {
            0 => default_nlist(n),
            k => k.min(n),
        };
        let size = TRAIN_MIN.max(k.saturating_mul(TRAIN_PER_LIST));
        let picked = kmeans::spread(n, size, self.params.seed);
        // Aakhri ke alawa har tukda poora `STAGE` ka hai.
        let sample = self.prepared(
            picked
                .iter()
                .map(|&i| self.staged[i / STAGE].1.get(i % STAGE)),
        );
        let opts = KMeans {
            k,
            seed: self.params.seed,
            spherical: self.cosine(),
            mini_batch: self.params.mini_batch,
            kernels: self.kernels,
        };
        opts.train(&sample, work)
    }

    // ---- padhna

    // Lists query se paas wali pehle, sirf `nprobe`. Khaali lists nahi: unpar ek probe bekaar jaata.
    fn ranked(&self, query: &[f32], nprobe: usize) -> Vec<u32> {
        let mut order: Vec<(f32, u32)> = self
            .lists
            .iter()
            .enumerate()
            .filter(|(_, l)| l.live() > 0)
            .map(|(i, _)| {
                let c = self.centroids.get(i);
                let d = match self.metric {
                    Metric::L2 => (self.kernels.l2sq)(query, c),
                    // Cosine mein centroid unit length ka hai, aur query ki lambai se kram nahi badalta.
                    Metric::Dot | Metric::Cosine => -(self.kernels.dot)(query, c),
                };
                (d, i as u32)
            })
            .collect();
        let by = |a: &(f32, u32), b: &(f32, u32)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
        if nprobe < order.len() {
            order.select_nth_unstable_by(nprobe.max(1) - 1, by);
            order.truncate(nprobe.max(1));
        }
        order.sort_unstable_by(by);
        order.into_iter().map(|x| x.1).collect()
    }

    /// Sabse nazdeek `k`, `nprobe` lists mein se: `(id, distance)` ascending (barabari par chhota id). `filter` sirf un
    /// vectors par chalta hai jo ab tak ke top-`k` mein aa sakte hain.
    pub fn search(
        &self,
        query: &[f32],
        k: usize,
        nprobe: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
    ) -> Result<Vec<(u64, f32)>> {
        self.search_with_stats(query, k, nprobe, filter, &mut SearchStats::default())
    }

    /// [`Self::search`], saath mein `st` mein counters jodta hai.
    pub fn search_with_stats(
        &self,
        query: &[f32],
        k: usize,
        nprobe: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
        st: &mut SearchStats,
    ) -> Result<Vec<(u64, f32)>> {
        self.probe(query, k, nprobe, filter, false, st)
    }

    /// [`Self::search`]; `ties` ho to `k`-wein ke barabar doori wale **saare** (tab `k` se zyada bhi): caller barabari
    /// apne kram (pk) se todta hai.
    pub(crate) fn probe(
        &self,
        query: &[f32],
        k: usize,
        nprobe: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
        ties: bool,
        st: &mut SearchStats,
    ) -> Result<Vec<(u64, f32)>> {
        self.check_vec(query)?;
        if k == 0 || self.places.is_empty() {
            return Ok(Vec::new());
        }
        let mut best = Best::new(k, ties, self.metric);
        st.distance_computations += self.lists.len() as u64;
        for l in self.ranked(query, nprobe) {
            let list = &self.lists[l as usize];
            st.distance_computations += list.len() as u64;
            st.nodes_visited += list.len() as u64;
            self.scan(list, query, |i, raw| {
                if raw > best.cut || list.is_dead(i) {
                    return;
                }
                let id = list.ids[i];
                let d = match self.metric {
                    Metric::L2 => raw.sqrt(),
                    Metric::Dot | Metric::Cosine => raw,
                };
                if best.wants(d, id) && filter.is_none_or(|f| f(id)) {
                    best.push(d, id);
                    st.heap_ops += 1;
                }
            });
        }
        Ok(best.finish())
    }

    // List ke har vector ka score `f(jagah, score)` ko (chhota = nazdeek; L2 abhi squared). Baaki dono metric mein score
    // `vector::distance` wala hi hai.
    #[inline]
    fn scan(&self, list: &List, query: &[f32], mut f: impl FnMut(usize, f32)) {
        let k = self.kernels;
        match self.metric {
            Metric::L2 => (0..list.len()).for_each(|i| f(i, (k.l2sq)(query, list.vectors.get(i)))),
            Metric::Dot => (0..list.len()).for_each(|i| f(i, -(k.dot)(query, list.vectors.get(i)))),
            Metric::Cosine => {
                let q = (k.dot)(query, query).sqrt();
                for (i, &norm) in list.norms.iter().enumerate() {
                    let d = if q == 0.0 || norm == 0.0 {
                        1.0 // zero vector ka angle tay nahi
                    } else {
                        let dot = (k.dot)(query, list.vectors.get(i));
                        1.0 - (dot / (q * norm)).clamp(-1.0, 1.0)
                    };
                    f(i, d);
                }
            }
        }
    }

    /// Testing: andar ke niyam.
    #[doc(hidden)]
    pub fn check_invariants(&self) -> std::result::Result<(), String> {
        if self.lists.len() != self.centroids.len() || self.lists.is_empty() {
            return Err("lists aur centroids ki ginti alag".into());
        }
        let mut live = 0;
        for (l, list) in self.lists.iter().enumerate() {
            let n = list.len();
            let norms = if self.cosine() { n } else { 0 };
            if list.vectors.len() != n || list.norms.len() != norms {
                return Err(format!("list {l}: vectors ids jitne nahi"));
            }
            if list.dead.len() != n.div_ceil(64) || list.alive().count() != list.live() {
                return Err(format!("list {l}: tombstone ginti galat"));
            }
            for i in list.alive() {
                match self.places.get(&list.ids[i]) {
                    Some(p) if (p.list as usize, p.at as usize) == (l, i) => live += 1,
                    _ => return Err(format!("list {l}: id {} kahin aur", list.ids[i])),
                }
            }
        }
        if live != self.places.len() {
            return Err("koi id kisi list mein nahi".into());
        }
        Ok(())
    }
}

// Ab tak ke sabse paas ke `k`.
struct Best {
    k: usize,
    metric: Metric,
    heap: BinaryHeap<(OrdF32, u64)>, // sabse door upar
    // `Some` = heap ke sabse door wale jitni hi doori wale baaki sab.
    ties: Option<Vec<(OrdF32, u64)>>,
    // Isse bada kaccha score kabhi andar nahi aata (heap bharne tak infinity).
    cut: f32,
}

impl Best {
    fn new(k: usize, ties: bool, metric: Metric) -> Self {
        Self {
            k,
            metric,
            heap: BinaryHeap::new(),
            ties: ties.then(Vec::new),
            cut: f32::INFINITY,
        }
    }

    #[inline]
    fn wants(&self, d: f32, id: u64) -> bool {
        if self.heap.len() < self.k {
            return true;
        }
        let item = (OrdF32(d), id);
        self.heap
            .peek()
            .is_some_and(|w| item < *w || self.ties.is_some() && item.0 == w.0)
    }

    // `wants` ho chuka ho.
    fn push(&mut self, d: f32, id: u64) {
        self.heap.push((OrdF32(d), id));
        if self.heap.len() > self.k {
            let out = self.heap.pop();
            let worst = self.heap.peek();
            if let (Some(ties), Some(out), Some(worst)) = (&mut self.ties, out, worst) {
                if out.0 != worst.0 {
                    ties.clear();
                } else {
                    ties.push(out);
                }
            }
        }
        if self.heap.len() == self.k {
            if let Some(w) = self.heap.peek() {
                self.cut = match self.metric {
                    // Squared mein, golai ki gunjaish ke saath: sahi faisla `wants` karta hai.
                    Metric::L2 => w.0 .0 * w.0 .0 * 1.000_001,
                    Metric::Dot | Metric::Cosine => w.0 .0,
                };
            }
        }
    }

    fn finish(self) -> Vec<(u64, f32)> {
        let mut all = self.heap.into_vec();
        all.extend(self.ties.into_iter().flatten());
        all.sort_unstable();
        all.into_iter().map(|(d, id)| (id, d.0)).collect()
    }
}
