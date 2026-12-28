//! HNSW (Hierarchical Navigable Small World) approximate nearest-neighbour index, aur uska exact saathi `FlatIndex`.
//!
//! Paper: Malkov & Yashunin. Ye module **sirf algorithm** hai: memory mein, storage se bekhabar, `u64` ids par.
//! Storage se jodna (rebuild, commit hook) agle din ka kaam hai.
//!
//! Yaad rakhne layak baatein:
//! - Har node ko random **level** milta hai (`floor(-ln(u) * 1/ln(M))`): zyada layers wale kam hote hain, upar ki layers
//!   "express highway" ki tarah door tak chhalaang lagwati hain.
//! - **Insert**: upar se greedy utro, neeche ki har layer par `ef_construction` beam se candidates lo, **heuristic**
//!   se `M` achhe (alag-alag disha ke) neighbours chuno, dono taraf link banao, jis neighbour ki list `M_max` se badi
//!   ho jaye use dobara heuristic se chhota karo.
//! - **Search**: upar se greedy, layer 0 par `ef` wala beam, phir top-`k`.
//! - **Delete = soft**: node graph mein rehta hai (raaste ke kaam aata hai) par nateejon mein nahi aata.
//! - Randomness **seeded** (splitmix64): same seed + same inserts = same graph; tests reproducible.
//! - Mutation `&mut self`, search `&self`: concurrency ka locking upar ka layer sambhalega.

//!
//! # Speed (Day 59)
//! Memory layout `hnsw_store.rs` mein, distance kernels `simd.rs` mein. Har optimization [`HnswOptions`] ka ek flag hai,
//! taaki A/B naapa ja sake (nateeje `docs/vector-research.md`).

use std::cell::Cell;
use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use crate::error::{ModelError, Result};
use crate::hnsw_store::{Links, Vectors};
use crate::schema::Metric;
use crate::simd::{self, Kernels, Kind};
use crate::vector::{distance, is_finite, score_cosine};

mod acorn;
mod build;
mod codes;
mod groups;
pub(crate) mod persist;
mod tune;
use codes::{Codes, Query};
use groups::Groups;
pub use tune::Reorder;
pub(crate) use tune::{smallest_ef, tune_on, Lend};
/// Graph ke parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HnswParams {
    /// Har node ke (upar ki layers par) max neighbours `M`. Layer 0 par `2 * M`. Bada = behtar recall, zyada memory.
    pub m: usize,
    /// Insert ke waqt beam ki chaudai. Bada = behtar graph, dheemi insert.
    pub ef_construction: usize,
    /// Random levels ka seed.
    pub seed: u64,
}

impl Default for HnswParams {
    fn default() -> Self {
        Self {
            m: 16,
            ef_construction: 200,
            seed: 0x5EED,
        }
    }
}

/// Ek search ka hisaab (benchmark ke counters).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStats {
    /// Kitni baar do vectors ke beech distance nikala.
    pub distance_computations: u64,
    /// Kitne graph nodes pehli baar dekhe gaye.
    pub nodes_visited: u64,
    /// Priority queues par push + pop.
    pub heap_ops: u64,
}

// (distance, node) jodi: distance se order (total_cmp, NaN se bhi safe), barabari par node se (deterministic).
#[derive(Clone, Copy, Debug)]
struct Cand {
    d: f32,
    n: u32,
}
impl PartialEq for Cand {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Cand {}
impl PartialOrd for Cand {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Cand {
    fn cmp(&self, o: &Self) -> Ordering {
        self.d.total_cmp(&o.d).then(self.n.cmp(&o.n))
    }
}

// splitmix64: chhota, tez, seed se poori tarah deterministic.
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    // (0, 1]: ln(0) se bachne ke liye 0 nahi.
    fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 1.0) / (1u64 << 53) as f64
    }
}

/// Day 59 ke speed flags. Default = jo naap mein jeete; [`HnswOptions::legacy`] = Day 58 wala purana raasta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HnswOptions {
    /// Saare vectors ek 64-byte aligned buffer mein.
    pub flat_vectors: bool,
    /// Layer-0 neighbours pakke slots wale ek `Vec<u32>` mein.
    pub flat_links: bool,
    /// Thread-local visited list (epoch) aur heaps dobara use: search mein sirf jawab ka allocation.
    pub visited_pool: bool,
    /// CPU ka sabse tez distance kernel (AVX2 / AVX-512 / NEON); `false` = portable.
    pub simd: bool,
    /// Cosine: insert aur query par normalize, phir sirf dot.
    pub normalize_cosine: bool,
    /// Agle padosiyon ke vectors pehle se cache mein mangwao.
    pub prefetch: bool,
    /// `ef <= 64` par results ke liye `BinaryHeap` ki jagah sorted array.
    pub sorted_queue: bool,
    /// Vectors half precision (f16) mein rakho (memory aadhi, thoda recall kam). Cargo feature `vec-f16` chahiye.
    pub f16: bool,
    /// Early termination (Day 60): itne expansions tak results na sudhrein to search ruk jaati hai. `0` = band.
    /// Sirf search par asar (graph build par nahi).
    pub patience: usize,
}

impl Default for HnswOptions {
    fn default() -> Self {
        Self {
            flat_vectors: true,
            flat_links: true,
            visited_pool: true,
            simd: true,
            normalize_cosine: true,
            prefetch: true,
            sorted_queue: false,
            f16: false,
            patience: 0,
        }
    }
}

impl HnswOptions {
    /// Saare flags band: Day 58 wala behaviour (benchmark ka "pehle").
    pub fn legacy() -> Self {
        Self {
            flat_vectors: false,
            flat_links: false,
            visited_pool: false,
            simd: false,
            normalize_cosine: false,
            prefetch: false,
            sorted_queue: false,
            f16: false,
            patience: 0,
        }
    }
}

// Sorted-array results sirf itne tak ke `ef` par.
const SORTED_MAX_EF: usize = 64;
// Node ka sabse ooncha mumkin layer.
const MAX_LEVEL: usize = 32;
// Prefetch: abhi wale se itne aage ke padosi ka vector mangwao.
const PREFETCH_AHEAD: usize = 3;

// Ek search ki "kaapi": buffers jo har query par dobara use hote hain.
#[derive(Default)]
struct Scratch {
    // Visited: node `n` dekha gaya agar `stamp[n] == epoch`. Nayi search = epoch + 1, poora array saaf nahi karna.
    stamp: Vec<u16>,
    epoch: u16,
    // Purana raasta: har search par naya bitset.
    bits: Vec<u64>,
    cands: BinaryHeap<Reverse<Cand>>, // sabse nazdeek pehle
    heap: BinaryHeap<Cand>,           // results: sabse door upar
    sorted: Vec<Cand>,                // results: ascending (small ef)
    todo: Vec<u32>,                   // is expansion ke naye padosi
    found: Vec<Cand>,                 // search_layer ka jawab (ascending)
    query: Query,                     // normalize kiya hua query, aur uski table
    decode: Vec<f32>,                 // f16 -> f32
}

impl Scratch {
    // Nayi layer-search: `n` nodes ke liye visited khaali.
    fn begin(&mut self, n: usize, pooled: bool) {
        if pooled {
            if self.stamp.len() < n {
                self.stamp.resize(n, 0);
            }
            self.epoch = self.epoch.wrapping_add(1);
            if self.epoch == 0 {
                // u16 ghoom gaya: purane stamps naye epoch jaise dikh sakte hain, isliye ek baar saaf.
                self.stamp.fill(0);
                self.epoch = 1;
            }
        } else {
            self.bits = vec![0u64; n.div_ceil(64)];
        }
    }

    // Node ko dekha mark karo; pehle se dekha tha to `true`.
    #[inline]
    fn seen(&mut self, n: u32, pooled: bool) -> bool {
        if pooled {
            let s = &mut self.stamp[n as usize];
            let was = *s == self.epoch;
            *s = self.epoch;
            was
        } else {
            let (w, b) = (n as usize / 64, n % 64);
            let was = self.bits[w] >> b & 1 == 1;
            self.bits[w] |= 1 << b;
            was
        }
    }
}

thread_local! {
    // Har thread ki apni kaapi: lock nahi, aur sab `Hnsw` isi ko share karte hain.
    static SCRATCH: Cell<Option<Box<Scratch>>> = const { Cell::new(None) };
}

// `take`/`set`: `f` ke andar dobara search ho (filter closure se) to use nayi kaapi milti hai, panic nahi.
fn with_scratch<T>(pooled: bool, f: impl FnOnce(&mut Scratch) -> T) -> T {
    let mut s = if pooled {
        SCRATCH.with(Cell::take).unwrap_or_default()
    } else {
        Box::default()
    };
    let out = f(&mut s);
    if pooled {
        SCRATCH.with(|c| c.set(Some(s)));
    }
    out
}

// Beam ke results: sabse achhe `ef` candidates.
struct Results<'a> {
    heap: &'a mut BinaryHeap<Cand>,
    sorted: &'a mut Vec<Cand>,
    use_sorted: bool,
    ef: usize,
}

impl Results<'_> {
    fn len(&self) -> usize {
        if self.use_sorted {
            self.sorted.len()
        } else {
            self.heap.len()
        }
    }

    fn worst(&self) -> Option<Cand> {
        if self.use_sorted {
            self.sorted.last().copied()
        } else {
            self.heap.peek().copied()
        }
    }

    // Jodo; `ef` se zyada ho to sabse door wala bahar.
    fn push(&mut self, c: Cand) {
        if self.use_sorted {
            let at = self.sorted.partition_point(|x| *x < c);
            self.sorted.insert(at, c);
            self.sorted.truncate(self.ef);
        } else {
            self.heap.push(c);
            if self.heap.len() > self.ef {
                self.heap.pop();
            }
        }
    }
}

// Search ko neighbour lists kahan se milti hain: asli storage, ya parallel build ke lock wali lists.
trait Adjacency {
    // Node ki `layer` wali list `f` ko do (lock ho to `f` ke chalne tak).
    fn each<R>(&self, n: u32, layer: usize, f: impl FnOnce(&[u32]) -> R) -> R;

    // Agle expansion wali list cache mein mangwao.
    fn prefetch_list(&self, _n: u32) {}
}

impl Adjacency for Links {
    #[inline]
    fn each<R>(&self, n: u32, layer: usize, f: impl FnOnce(&[u32]) -> R) -> R {
        f(self.get(n, layer))
    }

    #[inline]
    fn prefetch_list(&self, n: u32) {
        self.prefetch(n);
    }
}

// Ek layer par naye node ke links: `own` = uski list, `full` = jin padosiyon ki list bhari thi unka naya roop.
#[derive(Debug)]
struct LayerPlan {
    layer: usize,
    own: Vec<u32>,
    // (padosi, plan ke waqt uski list, naya roop). List beech mein badli ho to likhte waqt dobara chunte hain.
    full: Vec<(u32, Vec<u32>, Vec<u32>)>,
}

/// Saath mein plan hue inserts (Kaam D) mein se ek ka plan itne nodes purana ho to bhi chalta hai.
const PLAN_WINDOW: u32 = 16;

/// [`Hnsw::plan_insert`] ka nateeja: insert ka saara hisaab, bas likhna baaki.
#[derive(Debug)]
#[must_use = "`finish_insert` ke bina vector graph mein nahi jaata"]
pub(crate) struct PlannedInsert {
    idx: u32,
    // Is se pehle kitne aur inserts saath mein plan hue the (0 = akela).
    ahead: usize,
    group: u32,
    level: usize,
    rng_state: u64,
    q: Vec<f32>,
    // Quantized graph: node ki code row aur uska quantization error.
    code: Option<(Vec<u8>, f32)>,
    layers: Vec<LayerPlan>,
}

impl PlannedInsert {
    /// Kis group ke liye bana.
    pub(crate) fn group(&self) -> u32 {
        self.group
    }
}

/// Approximate nearest-neighbour graph.
#[derive(Debug)]
pub struct Hnsw {
    params: HnswParams,
    options: HnswOptions,
    metric: Metric,
    dim: usize,
    kernels: &'static Kernels,
    // Node `i` ka sab kuch: external id, vector, soft-delete flag, aur har layer ke neighbours.
    ids: Vec<u64>,
    vectors: Vectors,
    // Day 62: `Some` = vectors ki jagah codes (tab `vectors` khaali rehta hai).
    codes: Option<Codes>,
    deleted: Vec<bool>,
    links: Links,
    by_id: HashMap<u64, u32>,    // external id -> abhi ka (live) node
    entry: Option<(u32, usize)>, // (node, top layer); groups wale graph mein hamesha `None`
    // Day 63: `Some` = kai alag chhote graphs, har ek ka apna entry.
    groups: Option<Groups>,
    live: usize,
    rng_state: u64,
    // Graph ki RAM ka andaaza, har insert par badhta hai (soft delete se ghat-ta nahi: node RAM mein rehta hai).
    bytes: usize,
}

impl Hnsw {
    /// Khaali graph. `m >= 2`, `ef_construction >= m`, `dim >= 1` chahiye.
    pub fn new(dim: usize, metric: Metric, params: HnswParams) -> Result<Self> {
        Self::with_options(dim, metric, params, HnswOptions::default())
    }

    /// [`Self::new`], apne speed flags ke saath.
    pub fn with_options(
        dim: usize,
        metric: Metric,
        params: HnswParams,
        options: HnswOptions,
    ) -> Result<Self> {
        if dim == 0 || params.m < 2 || params.ef_construction < params.m {
            return Err(ModelError::InvalidSchema(
                "hnsw params: dim>=1, m>=2, ef_construction>=m".into(),
            ));
        }
        #[allow(unused_mut)] // feature ke bina badalta nahi
        let mut vectors = Vectors::new(options.flat_vectors, dim);
        if options.f16 {
            #[cfg(feature = "vec-f16")]
            {
                vectors = Vectors::F16(Vec::new(), dim);
            }
            #[cfg(not(feature = "vec-f16"))]
            return Err(ModelError::InvalidSchema(
                "f16 storage ke liye cargo feature `vec-f16` chahiye".into(),
            ));
        }
        let kernels = match simd::kernels(Kind::Portable) {
            Some(k) if !options.simd => k,
            _ => simd::detect(),
        };
        Ok(Self {
            rng_state: params.seed,
            links: Links::new(options.flat_links, params.m * 2),
            params,
            options,
            metric,
            dim,
            kernels,
            ids: Vec::new(),
            vectors,
            codes: None,
            deleted: Vec::new(),
            by_id: HashMap::new(),
            entry: None,
            groups: None,
            live: 0,
            bytes: 0,
        })
    }

    /// Live (soft-delete na hue) vectors ki ginti.
    pub fn len(&self) -> usize {
        self.live
    }

    /// Vectors ki lambai.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Koi live vector nahi?
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Graph RAM mein lagbhag kitne bytes leta hai (soft-deleted nodes samet).
    pub fn memory_bytes(&self) -> usize {
        self.bytes
    }

    /// Kaunsa distance kernel chal raha hai.
    pub fn kernel(&self) -> Kind {
        self.kernels.kind
    }

    /// Is id ka live vector hai?
    pub fn contains(&self, id: u64) -> bool {
        self.by_id.contains_key(&id)
    }

    fn max_links(&self, layer: usize) -> usize {
        if layer == 0 {
            self.params.m * 2
        } else {
            self.params.m
        }
    }

    // Agle node ka level aur uske baad ki rng state (state badalta nahi: caller likhta hai).
    fn draw_level(&self) -> (usize, u64) {
        self.draw_level_from(self.rng_state)
    }

    fn draw_level_from(&self, state: u64) -> (usize, u64) {
        let mut rng = Rng(state);
        let u = rng.unit();
        let ml = 1.0 / (self.params.m as f64).ln();
        let level = ((-u.ln() * ml).floor() as usize).min(MAX_LEVEL);
        (level, rng.0)
    }

    // Cosine ko dot bana sakte hain?
    fn normalizes(&self) -> bool {
        self.metric == Metric::Cosine && self.options.normalize_cosine
    }

    // Andar ka score (chhota = nazdeek). L2 yahan squared hai: order wahi, sqrt bahar jaate waqt.
    #[inline]
    fn score(&self, a: &[f32], b: &[f32]) -> f32 {
        match self.metric {
            Metric::L2 => (self.kernels.l2sq)(a, b),
            Metric::Dot => -(self.kernels.dot)(a, b),
            // Dono unit length: cos = dot. Zero vector ka dot 0, to distance 1.0 (purana niyam).
            Metric::Cosine if self.options.normalize_cosine => {
                1.0 - (self.kernels.dot)(a, b).clamp(-1.0, 1.0)
            }
            Metric::Cosine => score_cosine(self.kernels, a, b),
        }
    }

    // Query / naya vector -> andar wala roop: (cosine ho to) unit length.
    fn prepare(&self, v: &[f32], out: &mut Vec<f32>) {
        out.clear();
        out.extend_from_slice(v);
        if self.normalizes() {
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 0.0 {
                out.iter_mut().for_each(|x| *x /= norm);
            }
        }
    }

    // Query se node `n` ka score.
    #[inline]
    fn score_to(&self, q: &Query, n: u32, decode: &mut Vec<f32>) -> f32 {
        match &self.codes {
            None => self.score(&q.v, self.vectors.get(n, decode)),
            Some(codes) => codes.score_to(self.metric, q, n),
        }
    }

    // Node ka vector (ya code) cache mein mangwao.
    #[inline]
    fn prefetch_node(&self, n: u32) {
        match &self.codes {
            None => self.vectors.prefetch(n),
            Some(codes) => codes.prefetch(n),
        }
    }

    fn score_nodes(&self, a: u32, b: u32) -> f32 {
        if let Some(codes) = &self.codes {
            return codes.score_nodes(self.metric, a, b);
        }
        match (self.vectors.slice(a), self.vectors.slice(b)) {
            (Some(x), Some(y)) => self.score(x, y),
            // f16: dono ko pehle f32 banao (sirf build ke waqt, allocation chalega).
            _ => {
                let (mut x, mut y) = (Vec::new(), Vec::new());
                let x = self.vectors.get(a, &mut x);
                self.score(x, self.vectors.get(b, &mut y))
            }
        }
    }

    // Layer `layer` par greedy: jab tak koi closer neighbour mile, wahan jao.
    fn greedy<G: Adjacency>(
        &self,
        g: &G,
        q: &Query,
        mut cur: Cand,
        layer: usize,
        st: &mut SearchStats,
        decode: &mut Vec<f32>,
    ) -> Cand {
        loop {
            let mut best = cur;
            g.each(cur.n, layer, |list| {
                for &nb in list {
                    st.distance_computations += 1; // har padosi ka ek distance
                    let c = Cand {
                        d: self.score_to(q, nb, decode),
                        n: nb,
                    };
                    if c < best {
                        best = c;
                    }
                }
            });
            if best == cur {
                return cur;
            }
            cur = best;
        }
    }

    // Layer par beam search; jawab `sc.found` mein (ascending). `accept` batata hai ki node nateeje mein ginna hai ya
    // nahi (traverse sab hote hain). Itne (`limit`) nodes dekhne par bhi `ef` nateeje na mile hon to ruk kar `false`.
    #[allow(clippy::too_many_arguments)]
    fn search_layer<G: Adjacency>(
        &self,
        g: &G,
        q: &Query,
        eps: &[Cand],
        ef: usize,
        layer: usize,
        patience: usize,
        accept: &dyn Fn(u32) -> bool,
        limit: u64,
        st: &mut SearchStats,
        sc: &mut Scratch,
    ) -> bool {
        let pooled = self.options.visited_pool;
        sc.begin(self.ids.len(), pooled);
        // Buffers scratch se nikalte hain (borrow alag rahe), kaam ke baad wapas rakhte hain.
        let mut cands = std::mem::take(&mut sc.cands);
        let mut heap = std::mem::take(&mut sc.heap);
        let mut sorted = std::mem::take(&mut sc.sorted);
        let mut todo = std::mem::take(&mut sc.todo);
        let mut decode = std::mem::take(&mut sc.decode);
        cands.clear();
        heap.clear();
        sorted.clear();
        let mut results = Results {
            heap: &mut heap,
            sorted: &mut sorted,
            use_sorted: self.options.sorted_queue && ef <= SORTED_MAX_EF,
            ef,
        };
        for &ep in eps {
            if !sc.seen(ep.n, pooled) {
                st.nodes_visited += 1;
                st.heap_ops += 1; // candidate push
                cands.push(Reverse(ep));
                if accept(ep.n) {
                    results.push(ep);
                }
            }
        }
        // Early termination: lagatar kitne expansions se results nahi sudhre (`patience` 0 = band; build mein 0).
        let mut stale = 0;
        let mut finished = true;
        let started = st.nodes_visited;
        while let Some(Reverse(c)) = cands.pop() {
            st.heap_ops += 1; // candidate pop
            if results.len() >= ef && results.worst().is_some_and(|worst| c > worst) {
                break; // baaki sab candidates results ke sabse door se bhi door hain
            }
            if st.nodes_visited - started > limit && results.len() < ef {
                finished = false;
                break;
            }
            // Pehle sirf naye padosi chhaanto, taaki prefetch unhi ka ho jinka distance nikalna hai.
            todo.clear();
            g.each(c.n, layer, |list| {
                for &nb in list {
                    if !sc.seen(nb, pooled) {
                        todo.push(nb);
                    }
                }
            });
            let mut improved = false;
            if self.options.prefetch {
                for &nb in todo.iter().take(PREFETCH_AHEAD) {
                    self.prefetch_node(nb);
                }
            }
            for (i, &nb) in todo.iter().enumerate() {
                if self.options.prefetch {
                    if let Some(&ahead) = todo.get(i + PREFETCH_AHEAD) {
                        self.prefetch_node(ahead);
                    }
                }
                st.nodes_visited += 1;
                st.distance_computations += 1;
                let cand = Cand {
                    d: self.score_to(q, nb, &mut decode),
                    n: nb,
                };
                let full = results.len() >= ef;
                if !full || results.worst().is_some_and(|worst| cand < worst) {
                    st.heap_ops += 1;
                    cands.push(Reverse(cand));
                    if accept(nb) {
                        st.heap_ops += 1;
                        results.push(cand);
                        improved = true;
                    }
                }
            }
            stale = if improved { 0 } else { stale + 1 };
            if patience > 0 && stale >= patience && results.len() >= ef {
                break;
            }
            // Agla expansion shayad yahi hoga: uski neighbour list abhi se mangwa lo.
            if self.options.prefetch && layer == 0 {
                if let Some(Reverse(next)) = cands.peek() {
                    g.prefetch_list(next.n);
                }
            }
        }
        sc.found.clear();
        if results.use_sorted {
            sc.found.extend_from_slice(results.sorted);
        } else {
            sc.found.extend(results.heap.drain());
            sc.found.sort_unstable(); // `Cand` ka order total hai, to unstable bhi deterministic
        }
        sc.cands = cands;
        sc.heap = heap;
        sc.sorted = sorted;
        sc.todo = todo;
        sc.decode = decode;
        finished
    }

    // Heuristic (paper ka Algorithm 4): candidate tabhi lo jab wo query ke, pehle chune hue sabhi se zyada nazdeek ho.
    // Isse neighbours alag-alag disha mein faile rehte hain (clusters ke beech ka raasta bachta hai).
    // Baad mein jagah bache to hataye hue (pruned) bhi bhar do: connectivity behtar.
    fn select(&self, sorted: &[Cand], m: usize, pair: &impl Fn(u32, u32) -> f32) -> Vec<Cand> {
        let mut chosen: Vec<Cand> = Vec::with_capacity(m);
        let mut pruned = Vec::new();
        for &c in sorted {
            if chosen.len() >= m {
                break;
            }
            if chosen.iter().all(|s| pair(c.n, s.n) > c.d) {
                chosen.push(c);
            } else {
                pruned.push(c);
            }
        }
        for c in pruned {
            if chosen.len() >= m {
                break;
            }
            chosen.push(c);
        }
        chosen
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

    /// Vector jodo. Is `id` ka pehle se ho to purana soft-delete hota hai (update).
    pub fn insert(&mut self, id: u64, vector: Vec<f32>) -> Result<()> {
        let plan = self.plan_insert(&vector, 0)?;
        self.finish_insert(id, plan)
    }

    /// Insert ka mehnga hissa (beam search + heuristic), graph badle bina: iske dauran searches chalti rehti hain.
    /// Nateeja [`Self::finish_insert`] ko do. `group`: groups wale graph mein vector ka group (warna 0).
    pub(crate) fn plan_insert(&self, vector: &[f32], group: u32) -> Result<PlannedInsert> {
        self.check_vec(vector)?;
        let mut q = Vec::new();
        self.prepare(vector, &mut q);
        self.plan_prepared(q, group, 0)
    }

    /// [`Self::plan_insert`], par maan kar ki isse pehle `ahead` aur inserts likhe jaayenge (Kaam D: kai plan saath).
    pub(crate) fn plan_insert_ahead(
        &self,
        vector: &[f32],
        group: u32,
        ahead: usize,
    ) -> Result<PlannedInsert> {
        self.check_vec(vector)?;
        let mut q = Vec::new();
        self.prepare(vector, &mut q);
        self.plan_prepared(q, group, ahead)
    }

    // `q` = andar wala (normalize ho chuka) vector.
    fn plan_prepared(&self, v: Vec<f32>, group: u32, ahead: usize) -> Result<PlannedInsert> {
        let idx = self.next_index()?.saturating_add(ahead as u32);
        // Har insert ek baar rng aage badhata hai: `ahead` wale ka level wahi jo ek-ek daalne par milta.
        let mut rng = self.rng_state;
        for _ in 0..ahead {
            rng = self.draw_level_from(rng).1;
        }
        let (level, rng_state) = self.draw_level_from(rng);
        let mut q = Query {
            v,
            ..Query::default()
        };
        self.fill_table(&mut q);
        let layers = with_scratch(self.options.visited_pool, |sc| {
            self.plan_links(idx, group, level, &q, sc)
        });
        Ok(PlannedInsert {
            idx,
            ahead,
            group,
            level,
            rng_state,
            code: self.codes.as_ref().map(|c| c.encode_row(&q.v)),
            q: q.v,
            layers,
        })
    }

    /// Insert ka chhota hissa: sirf memory mein likhna (koi distance nahi). Bas isi ke liye write lock chahiye.
    pub(crate) fn finish_insert(&mut self, id: u64, plan: PlannedInsert) -> Result<()> {
        // Plan ke baad koi aur node jud gaya ho to purana plan us node ko nahi jaanta: dobara banao. Saath mein plan hue
        // (`ahead` > 0) aapas mein na judein to chalta hai; khaali plan (tab graph khaali tha) nahi.
        let next = self.next_index()?;
        let usable = plan.idx == next
            || (plan.ahead > 0 && !plan.layers.is_empty() && plan.idx.abs_diff(next) < PLAN_WINDOW);
        let mut plan = if usable {
            plan
        } else {
            self.plan_prepared(plan.q, plan.group, 0)?
        };
        if plan.idx != next {
            for layer in &mut plan.layers {
                for (_, _, list) in &mut layer.full {
                    for n in list.iter_mut().filter(|n| **n == plan.idx) {
                        *n = next;
                    }
                }
            }
            plan.idx = next;
        }
        self.rng_state = plan.rng_state;
        self.push_prepared(id, plan.group, &plan.q, plan.code, plan.level);
        self.install_links(plan.idx, plan.group, plan.level, plan.layers);
        Ok(())
    }

    // Agle node ka andar wala id.
    fn next_index(&self) -> Result<u32> {
        u32::try_from(self.ids.len())
            .map_err(|_| ModelError::InvalidSchema("hnsw: 2^32 nodes se zyada".into()))
    }

    // Node ko storage mein jodo (graph mein link abhi nahi).
    fn push_node(&mut self, id: u64, vector: &[f32], group: u32) -> Result<()> {
        self.next_index()?;
        let (level, rng_state) = self.draw_level();
        self.rng_state = rng_state;
        let mut q = Vec::new();
        self.prepare(vector, &mut q);
        let code = self.codes.as_ref().map(|c| c.encode_row(&q));
        self.push_prepared(id, group, &q, code, level);
        Ok(())
    }

    // Taiyaar vector `q` wala node arrays mein jodo.
    fn push_prepared(
        &mut self,
        id: u64,
        group: u32,
        q: &[f32],
        code: Option<(Vec<u8>, f32)>,
        level: usize,
    ) {
        if self.by_id.contains_key(&id) {
            self.delete(id);
        }
        let idx = self.ids.len() as u32; // caller ne `next_index` se seema dekh li
        self.ids.push(id);
        match (&mut self.codes, code) {
            (Some(codes), Some((row, error))) => codes.push(&row, error),
            _ => self.vectors.push(q),
        }
        self.deleted.push(false);
        self.join_group(idx, group);
        self.links.push_node(level);
        self.count_node(level);
        self.by_id.insert(id, idx);
        self.live += 1;
    }

    // Ek node ki RAM ka andaaza jodo: vector, neighbour lists, aur maps/flags ka overhead.
    fn count_node(&mut self, level: usize) {
        let vector = match &self.codes {
            None => self.vectors.bytes_per_node(self.dim),
            Some(codes) => codes.bytes_per_node(),
        };
        self.bytes += vector + self.links.bytes_per_node(level, self.params.m) + 40;
        if self.is_grouped() {
            self.bytes += 8; // node -> group, aur group ki list mein node
        }
    }

    // Node `idx` ke liye har layer ke links tay karo, kuch badle bina. `idx` storage mein ho ya na ho, dono chalta hai.
    // Ek layer ke naye links doosri layer ki search nahi badalte, isliye saari layers ek saath tay ho sakti hain.
    fn plan_links(
        &self,
        idx: u32,
        group: u32,
        level: usize,
        q: &Query,
        sc: &mut Scratch,
    ) -> Vec<LayerPlan> {
        let Some((entry, top)) = self.entry_of(group) else {
            return Vec::new(); // pehla node: kisi se judna nahi
        };
        let mut st = SearchStats::default(); // insert ke counters koi nahi padhta
        let mut cur = Cand {
            d: self.score_to(q, entry, &mut sc.decode),
            n: entry,
        };
        // Upar ki layers (jahan naya node nahi hai): sirf greedy.
        for layer in ((level + 1)..=top).rev() {
            cur = self.greedy(&self.links, q, cur, layer, &mut st, &mut sc.decode);
        }
        // Do nodes ka score, jinme se ek abhi storage mein na aaya naya node ho sakta hai.
        let pair = |a: u32, b: u32| {
            let mut decode = Vec::new(); // sirf f16 storage mein bharta hai
            if b == idx {
                self.score_to(q, a, &mut decode)
            } else if a == idx {
                self.score_to(q, b, &mut decode)
            } else {
                self.score_nodes(a, b)
            }
        };
        // Jahan naya node hai: beam search + link.
        let mut eps = vec![cur];
        let mut plan = Vec::with_capacity(level.min(top) + 1);
        for layer in (0..=level.min(top)).rev() {
            let ef = self.params.ef_construction;
            self.search_layer(
                &self.links,
                q,
                &eps,
                ef,
                layer,
                0,
                &|n| n != idx, // naye node ko apne aap se na milao
                u64::MAX,
                &mut st,
                sc,
            );
            std::mem::swap(&mut eps, &mut sc.found);
            let own: Vec<u32> = self
                .select(&eps, self.params.m, &pair)
                .iter()
                .map(|c| c.n)
                .collect();
            let max = self.max_links(layer);
            let mut full = Vec::new();
            for &from in &own {
                let list = self.links.get(from, layer);
                if list.len() >= max && !list.contains(&idx) {
                    // Jagah nahi: naye node samet heuristic se dobara chuno.
                    let mut all = list.to_vec();
                    all.push(idx);
                    full.push((from, list.to_vec(), self.shrink(from, &all, max, &pair)));
                }
            }
            plan.push(LayerPlan { layer, own, full });
        }
        plan
    }

    // Tay kiye hue links graph mein likho; node sabse ooncha ho to wahi naya entry.
    fn install_links(&mut self, idx: u32, group: u32, level: usize, plan: Vec<LayerPlan>) {
        for LayerPlan { layer, own, full } in plan {
            self.links.set(idx, layer, &own);
            let max = self.max_links(layer);
            for &from in &own {
                let list = self.links.get(from, layer);
                if list.contains(&idx) {
                    continue;
                }
                if list.len() < max {
                    self.links.push(from, layer, idx, max);
                    continue;
                }
                // Bhari list: plan wala roop tabhi jab list tab se badli nahi, warna abhi wali se dobara chuno.
                let new = match full.iter().find(|(n, seen, _)| *n == from && seen == list) {
                    Some((_, _, new)) => new.clone(),
                    None => {
                        let mut all = list.to_vec();
                        all.push(idx);
                        self.shrink(from, &all, max, &|a, b| self.score_nodes(a, b))
                    }
                };
                self.links.set(from, layer, &new);
            }
        }
        if self.entry_of(group).is_none_or(|(_, top)| level > top) {
            self.set_entry(group, (idx, level));
        }
    }

    // `from` ke candidates `list` mein se heuristic se `max` chuno. `pair` = do nodes ka score.
    fn shrink(
        &self,
        from: u32,
        list: &[u32],
        max: usize,
        pair: &impl Fn(u32, u32) -> f32,
    ) -> Vec<u32> {
        let mut sorted: Vec<Cand> = list
            .iter()
            .map(|&n| Cand {
                d: pair(from, n),
                n,
            })
            .collect();
        sorted.sort();
        self.select(&sorted, max, pair)
            .iter()
            .map(|c| c.n)
            .collect()
    }

    /// Soft-delete ho chuke nodes, jo abhi bhi RAM aur raaston mein hain.
    pub fn dead(&self) -> usize {
        self.ids.len() - self.live
    }

    /// Soft delete: nateejon se hatao (graph mein raaste ke liye rehta hai). Tha to `true`.
    pub fn delete(&mut self, id: u64) -> bool {
        match self.by_id.remove(&id) {
            Some(idx) => {
                self.deleted[idx as usize] = true;
                self.leave_group(idx);
                self.live -= 1;
                true
            }
            None => false,
        }
    }

    /// Sabse nazdeek `k` live vectors: `(id, distance)` ascending (barabari par chhota id pehle). Quantized graph
    /// ([`Self::quantize_with`]) mein distance **andaaza** hai: zyada candidates maang kar asli vectors se dobara score karo.
    /// `ef` beam ki chaudai (`max(ef, k)` use hota hai): bada = behtar recall, dheemi. `filter` ho to sirf wahi ids
    /// nateeje mein aate hain jinke liye true ho (graph phir bhi poora traverse hota hai).
    pub fn search(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
    ) -> Result<Vec<(u64, f32)>> {
        let mut st = SearchStats::default(); // counters yahan kaam ke nahi
        self.search_with_stats(query, k, ef, filter, &mut st)
    }

    /// [`Self::search`], saath mein `st` mein counters jodta hai.
    pub fn search_with_stats(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
        st: &mut SearchStats,
    ) -> Result<Vec<(u64, f32)>> {
        let found = self.search_limited(query, k, ef, filter, u64::MAX, st)?;
        Ok(found.unwrap_or_default()) // bina seema ke hamesha `Some`
    }

    // `search_with_stats`, par `limit` nodes dekhne tak `ef` nateeje na mile hon to `None`.
    fn search_limited(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
        limit: u64,
        st: &mut SearchStats,
    ) -> Result<Option<Vec<(u64, f32)>>> {
        self.check_vec(query)?;
        if k == 0 || self.live == 0 {
            return Ok(Some(Vec::new()));
        }
        if let Some(groups) = &self.groups {
            return Ok(Some(self.search_all_groups(
                groups,
                query,
                (k, ef),
                filter,
                st,
            )));
        }
        let Some(entry) = self.entry else {
            return Ok(Some(Vec::new()));
        };
        Ok(self.search_from(entry, query, (k, ef), filter, limit, st))
    }

    // Ek graph ki poori search, uske `entry` se. `query` jaanchi ja chuki ho.
    fn search_from(
        &self,
        (entry, top): (u32, usize),
        query: &[f32],
        (k, ef): (usize, usize),
        filter: Option<&dyn Fn(u64) -> bool>,
        limit: u64,
        st: &mut SearchStats,
    ) -> Option<Vec<(u64, f32)>> {
        let accept =
            |n: u32| !self.deleted[n as usize] && filter.is_none_or(|f| f(self.ids[n as usize]));
        with_scratch(self.options.visited_pool, |sc| {
            let mut q = std::mem::take(&mut sc.query);
            self.prepare_query(query, &mut q);
            let mut cur = Cand {
                d: self.score_to(&q, entry, &mut sc.decode),
                n: entry,
            };
            st.distance_computations += 1; // entry point ka distance
            for layer in (1..=top).rev() {
                cur = self.greedy(&self.links, &q, cur, layer, st, &mut sc.decode);
            }
            let patience = self.options.patience;
            let finished = self.search_layer(
                &self.links,
                &q,
                &[cur],
                ef.max(k),
                0,
                patience,
                &accept,
                limit,
                st,
                sc,
            );
            let out = self.take_found(sc, q, k);
            finished.then_some(out)
        })
    }

    // `sc.found` (ascending) se bahar ka jawab: asli ids aur asli paimane ke distance. `q` ki kaapi wapas scratch mein.
    fn take_found(&self, sc: &mut Scratch, q: Query, k: usize) -> Vec<(u64, f32)> {
        let scale = q.scale.unwrap_or(1.0);
        sc.query = q;
        // Jawab ka yahi ek allocation.
        let mut out: Vec<(u64, f32)> = Vec::with_capacity(sc.found.len());
        out.extend(sc.found.iter().map(|c| {
            let d = if self.metric == Metric::L2 {
                c.d.max(0.0).sqrt() // code ka andaaza 0 se neeche ja sakta hai
            } else {
                c.d / scale // wapas asli query ke paimane par
            };
            (self.ids[c.n as usize], d)
        }));
        out.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        out.truncate(k);
        out
    }

    /// **Wahi graph**, doosre speed flags / layout ke saath (A/B naapne ke liye: build dobara nahi). Stored vectors se
    /// banta hai, isliye normalize ho chuke graph se bina-normalize wala nahi ban sakta.
    pub fn relayout(&self, options: HnswOptions) -> Result<Self> {
        if self.codes.is_some() {
            return Err(ModelError::InvalidSchema(
                "quantized graph mein f32 vectors nahi: pehle relayout, phir quantize".into(),
            ));
        }
        if self.is_grouped() {
            return Err(ModelError::InvalidSchema(
                "groups wale graph ka relayout nahi".into(),
            ));
        }
        if self.normalizes() && !options.normalize_cosine {
            return Err(ModelError::InvalidSchema(
                "normalize hue vectors se asli vectors wapas nahi bante".into(),
            ));
        }
        let mut out = Self::with_options(self.dim, self.metric, self.params, options)?;
        let (mut decode, mut v) = (Vec::new(), Vec::new());
        for n in 0..self.ids.len() as u32 {
            out.prepare(self.vectors.get(n, &mut decode), &mut v);
            out.vectors.push(&v);
            let level = self.links.level(n);
            out.links.push_node(level);
            out.count_node(level);
        }
        // Lists tab jab saare nodes maujood hon.
        for n in 0..self.ids.len() as u32 {
            for l in 0..=self.links.level(n) {
                out.links.set(n, l, self.links.get(n, l));
            }
        }
        out.ids = self.ids.clone();
        out.deleted = self.deleted.clone();
        out.by_id = self.by_id.clone();
        out.entry = self.entry;
        out.live = self.live;
        out.rng_state = self.rng_state;
        Ok(out)
    }

    /// Testing: graph ke niyam (link valid, layer ke andar, degree limit, self-link nahi).
    #[doc(hidden)]
    pub fn check_invariants(&self) -> std::result::Result<(), String> {
        let count = self.links.len();
        if count != self.ids.len() {
            return Err(format!("links {count} nodes ke, ids {}", self.ids.len()));
        }
        let mut highest = 0;
        for i in 0..count as u32 {
            highest = highest.max(self.links.level(i));
            for l in 0..=self.links.level(i) {
                let list = self.links.get(i, l);
                if list.len() > self.max_links(l) {
                    return Err(format!("node {i} layer {l}: {} links > max", list.len()));
                }
                for &n in list {
                    if n == i {
                        return Err(format!("node {i}: self-link"));
                    }
                    if n as usize >= count || self.links.level(n) < l {
                        return Err(format!("node {i} layer {l}: link {n} us layer mein nahi"));
                    }
                }
            }
        }
        if let Some(groups) = &self.groups {
            return self.check_groups(groups);
        }
        match self.entry {
            Some((e, top)) if self.links.level(e) == top => {
                if highest == top {
                    Ok(())
                } else {
                    Err("entry sabse oonche layer par nahi".into())
                }
            }
            None if self.ids.is_empty() => Ok(()),
            _ => Err("entry point galat".into()),
        }
    }
}
/// Exact (brute-force) index: HNSW ki recall naapne ka ground truth, aur chhote filtered sets ke liye.
#[derive(Debug)]
pub struct FlatIndex {
    metric: Metric,
    dim: usize,
    items: BTreeMap<u64, Vec<f32>>,
}

impl FlatIndex {
    /// Khaali index.
    pub fn new(dim: usize, metric: Metric) -> Self {
        Self {
            metric,
            dim,
            items: BTreeMap::new(),
        }
    }

    /// Live vectors ki ginti.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Khaali?
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Jodo / badlo.
    pub fn insert(&mut self, id: u64, vector: Vec<f32>) -> Result<()> {
        if vector.len() != self.dim || !is_finite(&vector) {
            return Err(ModelError::TypeMismatch(
                "flat index: dim ya NaN galat".into(),
            ));
        }
        self.items.insert(id, vector);
        Ok(())
    }

    /// Hatao; tha to `true`.
    pub fn delete(&mut self, id: u64) -> bool {
        self.items.remove(&id).is_some()
    }

    /// Exact top-`k`, `Hnsw::search` jaisa format (distance, phir id se order).
    pub fn search(
        &self,
        query: &[f32],
        k: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
    ) -> Result<Vec<(u64, f32)>> {
        if query.len() != self.dim || !is_finite(query) {
            return Err(ModelError::TypeMismatch(
                "flat index: query dim ya NaN galat".into(),
            ));
        }
        let mut heap: BinaryHeap<(OrdF32, u64)> = BinaryHeap::new();
        if k == 0 {
            return Ok(Vec::new());
        }
        for (&id, v) in &self.items {
            if filter.is_some_and(|f| !f(id)) {
                continue;
            }
            let item = (OrdF32(distance(self.metric, query, v)), id);
            if heap.len() < k {
                heap.push(item);
            } else if heap.peek().is_some_and(|w| item < *w) {
                heap.pop();
                heap.push(item);
            }
        }
        Ok(heap
            .into_sorted_vec()
            .into_iter()
            .map(|(d, id)| (id, d.0))
            .collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OrdF32(pub(crate) f32);
impl Eq for OrdF32 {}
impl PartialOrd for OrdF32 {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for OrdF32 {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.total_cmp(&o.0)
    }
}
