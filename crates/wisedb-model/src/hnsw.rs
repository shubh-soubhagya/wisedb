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

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use crate::error::{ModelError, Result};
use crate::schema::Metric;
use crate::vector::{distance, is_finite};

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

/// Approximate nearest-neighbour graph.
#[derive(Debug)]
pub struct Hnsw {
    params: HnswParams,
    metric: Metric,
    dim: usize,
    // Node `i` ka sab kuch: external id, vector, soft-delete flag, aur har layer ke neighbours.
    ids: Vec<u64>,
    vectors: Vec<Vec<f32>>,
    deleted: Vec<bool>,
    neighbours: Vec<Vec<Vec<u32>>>, // neighbours[node][layer]
    by_id: HashMap<u64, u32>,       // external id -> abhi ka (live) node
    entry: Option<(u32, usize)>,    // (node, top layer)
    live: usize,
    rng_state: u64,
    // Graph ki RAM ka andaaza, har insert par badhta hai (soft delete se ghat-ta nahi: node RAM mein rehta hai).
    bytes: usize,
}

impl Hnsw {
    /// Khaali graph. `m >= 2`, `ef_construction >= m`, `dim >= 1` chahiye.
    pub fn new(dim: usize, metric: Metric, params: HnswParams) -> Result<Self> {
        if dim == 0 || params.m < 2 || params.ef_construction < params.m {
            return Err(ModelError::InvalidSchema(
                "hnsw params: dim>=1, m>=2, ef_construction>=m".into(),
            ));
        }
        Ok(Self {
            rng_state: params.seed,
            params,
            metric,
            dim,
            ids: Vec::new(),
            vectors: Vec::new(),
            deleted: Vec::new(),
            neighbours: Vec::new(),
            by_id: HashMap::new(),
            entry: None,
            live: 0,
            bytes: 0,
        })
    }

    /// Live (soft-delete na hue) vectors ki ginti.
    pub fn len(&self) -> usize {
        self.live
    }

    /// Koi live vector nahi?
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Graph RAM mein lagbhag kitne bytes leta hai (soft-deleted nodes samet).
    pub fn memory_bytes(&self) -> usize {
        self.bytes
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

    fn random_level(&mut self) -> usize {
        let mut rng = Rng(self.rng_state);
        let u = rng.unit();
        self.rng_state = rng.0;
        let ml = 1.0 / (self.params.m as f64).ln();
        ((-u.ln() * ml).floor() as usize).min(32)
    }

    fn dist_to(&self, q: &[f32], n: u32) -> f32 {
        distance(self.metric, q, &self.vectors[n as usize])
    }

    fn dist_nodes(&self, a: u32, b: u32) -> f32 {
        distance(
            self.metric,
            &self.vectors[a as usize],
            &self.vectors[b as usize],
        )
    }

    // Layer `layer` par greedy: jab tak koi closer neighbour mile, wahan jao.
    fn greedy(&self, q: &[f32], mut cur: Cand, layer: usize, st: &mut SearchStats) -> Cand {
        loop {
            let mut best = cur;
            for &nb in &self.neighbours[cur.n as usize][layer] {
                st.distance_computations += 1; // har padosi ka ek distance
                let c = Cand {
                    d: self.dist_to(q, nb),
                    n: nb,
                };
                if c < best {
                    best = c;
                }
            }
            if best == cur {
                return cur;
            }
            cur = best;
        }
    }

    // Layer par beam search. `accept` batata hai ki node nateeje mein ginna hai ya nahi (traverse sab hote hain).
    fn search_layer(
        &self,
        q: &[f32],
        eps: &[Cand],
        ef: usize,
        layer: usize,
        accept: &dyn Fn(u32) -> bool,
        st: &mut SearchStats,
    ) -> Vec<Cand> {
        let mut visited = vec![0u64; self.ids.len().div_ceil(64)];
        let mut seen = |n: u32| -> bool {
            let (w, b) = (n as usize / 64, n % 64);
            let was = visited[w] >> b & 1 == 1;
            visited[w] |= 1 << b;
            was
        };
        let mut cands: BinaryHeap<Reverse<Cand>> = BinaryHeap::new(); // sabse nazdeek pehle
        let mut results: BinaryHeap<Cand> = BinaryHeap::new(); // sabse door upar
        for &ep in eps {
            if !seen(ep.n) {
                st.nodes_visited += 1;
                st.heap_ops += 1; // candidate push
                cands.push(Reverse(ep));
                if accept(ep.n) {
                    results.push(ep);
                    if results.len() > ef {
                        results.pop();
                    }
                }
            }
        }
        while let Some(Reverse(c)) = cands.pop() {
            st.heap_ops += 1; // candidate pop
            if results.len() >= ef && results.peek().is_some_and(|worst| c > *worst) {
                break; // baaki sab candidates results ke sabse door se bhi door hain
            }
            for &nb in &self.neighbours[c.n as usize][layer] {
                if seen(nb) {
                    continue;
                }
                st.nodes_visited += 1;
                st.distance_computations += 1;
                let cand = Cand {
                    d: self.dist_to(q, nb),
                    n: nb,
                };
                let full = results.len() >= ef;
                if !full || results.peek().is_some_and(|worst| cand < *worst) {
                    st.heap_ops += 1;
                    cands.push(Reverse(cand));
                    if accept(nb) {
                        st.heap_ops += 1;
                        results.push(cand);
                        if results.len() > ef {
                            results.pop();
                        }
                    }
                }
            }
        }
        results.into_sorted_vec()
    }

    // Heuristic (paper ka Algorithm 4): candidate tabhi lo jab wo query ke, pehle chune hue sabhi se zyada nazdeek ho.
    // Isse neighbours alag-alag disha mein faile rehte hain (clusters ke beech ka raasta bachta hai).
    // Baad mein jagah bache to hataye hue (pruned) bhi bhar do: connectivity behtar.
    fn select(&self, sorted: &[Cand], m: usize) -> Vec<Cand> {
        let mut chosen: Vec<Cand> = Vec::with_capacity(m);
        let mut pruned = Vec::new();
        for &c in sorted {
            if chosen.len() >= m {
                break;
            }
            if chosen.iter().all(|s| self.dist_nodes(c.n, s.n) > c.d) {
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
        self.check_vec(&vector)?;
        if self.by_id.contains_key(&id) {
            self.delete(id);
        }
        let level = self.random_level();
        let idx = u32::try_from(self.ids.len())
            .map_err(|_| ModelError::InvalidSchema("hnsw: 2^32 nodes se zyada".into()))?;
        // Node ka andaaza: vector, har layer ki neighbour list (layer 0 par 2m, upar m), aur maps/flags ka overhead.
        let m = self.params.m;
        self.bytes += vector.len() * std::mem::size_of::<f32>()
            + (2 * m + level * m) * std::mem::size_of::<u32>()
            + (level + 1) * std::mem::size_of::<Vec<u32>>()
            + 64;
        self.ids.push(id);
        self.vectors.push(vector);
        self.deleted.push(false);
        self.neighbours.push(vec![Vec::new(); level + 1]);
        self.by_id.insert(id, idx);
        self.live += 1;

        let Some((entry, top)) = self.entry else {
            self.entry = Some((idx, level));
            return Ok(());
        };
        let q = self.vectors[idx as usize].clone();
        // Upar ki layers (jahan naya node nahi hai): sirf greedy.
        let mut cur = Cand {
            d: self.dist_to(&q, entry),
            n: entry,
        };
        let mut st = SearchStats::default(); // insert ke counters koi nahi padhta
        for layer in ((level + 1)..=top).rev() {
            cur = self.greedy(&q, cur, layer, &mut st);
        }
        // Jahan naya node hai: beam search + link.
        let mut eps = vec![cur];
        for layer in (0..=level.min(top)).rev() {
            // Naye node ko apne aap se na milao.
            let found = self.search_layer(
                &q,
                &eps,
                self.params.ef_construction,
                layer,
                &|n| n != idx,
                &mut st,
            );
            let chosen = self.select(&found, self.params.m);
            self.neighbours[idx as usize][layer] = chosen.iter().map(|c| c.n).collect();
            for c in &chosen {
                self.link_back(c.n, idx, layer);
            }
            eps = found;
        }
        if level > top {
            self.entry = Some((idx, level));
        }
        Ok(())
    }

    // `from` ki layer-list mein `to` jodo; list `max_links` se bade ho jaye to heuristic se chhota karo.
    fn link_back(&mut self, from: u32, to: u32, layer: usize) {
        let max = self.max_links(layer);
        if self.neighbours[from as usize][layer].contains(&to) {
            return;
        }
        self.neighbours[from as usize][layer].push(to);
        if self.neighbours[from as usize][layer].len() > max {
            let mut sorted: Vec<Cand> = self.neighbours[from as usize][layer]
                .iter()
                .map(|&n| Cand {
                    d: self.dist_nodes(from, n),
                    n,
                })
                .collect();
            sorted.sort();
            let kept = self.select(&sorted, max);
            self.neighbours[from as usize][layer] = kept.iter().map(|c| c.n).collect();
        }
    }

    /// Soft delete: nateejon se hatao (graph mein raaste ke liye rehta hai). Tha to `true`.
    pub fn delete(&mut self, id: u64) -> bool {
        match self.by_id.remove(&id) {
            Some(idx) => {
                self.deleted[idx as usize] = true;
                self.live -= 1;
                true
            }
            None => false,
        }
    }

    /// Sabse nazdeek `k` live vectors: `(id, distance)` ascending (barabari par chhota id pehle).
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
        self.check_vec(query)?;
        let Some((entry, top)) = self.entry else {
            return Ok(Vec::new());
        };
        if k == 0 || self.live == 0 {
            return Ok(Vec::new());
        }
        let mut cur = Cand {
            d: self.dist_to(query, entry),
            n: entry,
        };
        st.distance_computations += 1; // entry point ka distance
        for layer in (1..=top).rev() {
            cur = self.greedy(query, cur, layer, st);
        }
        let accept =
            |n: u32| !self.deleted[n as usize] && filter.is_none_or(|f| f(self.ids[n as usize]));
        let found = self.search_layer(query, &[cur], ef.max(k), 0, &accept, st);
        let mut out: Vec<(u64, f32)> = found
            .into_iter()
            .map(|c| (self.ids[c.n as usize], c.d))
            .collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        out.truncate(k);
        Ok(out)
    }

    /// Testing: graph ke niyam (link valid, layer ke andar, degree limit, self-link nahi).
    #[doc(hidden)]
    pub fn check_invariants(&self) -> std::result::Result<(), String> {
        for (i, layers) in self.neighbours.iter().enumerate() {
            for (l, list) in layers.iter().enumerate() {
                if list.len() > self.max_links(l) {
                    return Err(format!("node {i} layer {l}: {} links > max", list.len()));
                }
                for &n in list {
                    if n as usize == i {
                        return Err(format!("node {i}: self-link"));
                    }
                    if self
                        .neighbours
                        .get(n as usize)
                        .is_none_or(|nl| nl.len() <= l)
                    {
                        return Err(format!("node {i} layer {l}: link {n} us layer mein nahi"));
                    }
                }
            }
        }
        match self.entry {
            Some((e, top)) if self.neighbours[e as usize].len() == top + 1 => {
                let max = self.neighbours.iter().map(Vec::len).max().unwrap_or(0);
                if max == top + 1 {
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
struct OrdF32(f32);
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
