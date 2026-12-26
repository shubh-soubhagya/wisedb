//! Day 60: build ke baad ke kaam — locality ke liye nodes ka naya kram (BFS / RCM), aur recall target se `ef` chunna.

use std::collections::{BinaryHeap, HashSet, VecDeque};

use super::{with_scratch, Adjacency, Cand, Hnsw, Query, SearchStats};
use crate::hnsw_store::Links;

/// Nodes ka naya kram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reorder {
    /// Entry point se breadth-first: padosi memory mein bhi paas.
    Bfs,
    /// Reverse Cuthill-McKee: graph ki bandwidth kam karta hai.
    Rcm,
}

// Graph jisme node `skip` hai hi nahi: kisi list mein dikhta nahi, to search usse hokar ja bhi nahi sakti.
struct Without<'a> {
    links: &'a Links,
    skip: u32,
}

impl Adjacency for Without<'_> {
    fn each<R>(&self, n: u32, layer: usize, f: impl FnOnce(&[u32]) -> R) -> R {
        let list: Vec<u32> = self
            .links
            .get(n, layer)
            .iter()
            .copied()
            .filter(|&x| x != self.skip)
            .collect();
        f(&list)
    }
}

// `ef` ki upari seema: isse aage target na mile to yahi.
const MAX_EF: usize = 4096;
// Auto-tune is `k` ke recall par hota hai.
const TUNED_K: usize = 10;
// Bade `k` par beam kam se kam itni (bina target wali query ka default bhi yahi hai).
const LARGE_K_FLOOR: usize = 64;

// Ground truth mein ek udhaar par itne nodes: isse lambi der graph ka lock nahi pakda jaata.
const TRUTH_CHUNK: u32 = 2048;

// Tune ko graph thodi-thodi der ke liye udhaar dene wala: seedha `Hnsw`, ya lock ke peeche wala.
pub(crate) trait Lend: Sync {
    fn lend<R>(&self, f: impl FnOnce(&Hnsw) -> R) -> R;
}

impl Lend for Hnsw {
    fn lend<R>(&self, f: impl FnOnce(&Hnsw) -> R) -> R {
        f(self)
    }
}

impl Hnsw {
    /// Recall@10 par chune `tuned` `ef` ko `k` nateejon wali query ke liye badhao. `k <= 10` par `tuned` hi; upar
    /// `tuned * k / 10` (upar ko gol), kam se kam 64, zyada se zyada 4096. Search vaise bhi `max(ef, k)` leti hai.
    /// `k > 10` par target **naapa nahi** jaata, ye jaan-boojhkar udaar andaaza hai.
    pub fn ef_for_k(tuned: usize, k: usize) -> usize {
        if k <= TUNED_K {
            return tuned;
        }
        tuned
            .saturating_mul(k)
            .div_ceil(TUNED_K)
            .clamp(LARGE_K_FLOOR, MAX_EF)
    }

    /// Andar ke node ids ko `kind` ke kram mein badlo. Bahar ke ids aur jawab wahi rehte hain (sirf bilkul barabar
    /// distance wale alag kram mein traverse ho sakte hain). Kuch der ke liye vectors ki do copy RAM mein hoti hain.
    pub fn reorder(&mut self, kind: Reorder) {
        let n = self.ids.len();
        let Some((entry, top)) = self.entry else {
            return;
        };
        // Layer 0 ka graph, dono disha mein (RCM undirected graph par kaam karta hai).
        let mut adj: Vec<Vec<u32>> = (0..n as u32)
            .map(|i| self.links.get(i, 0).to_vec())
            .collect();
        if kind == Reorder::Rcm {
            for i in 0..n as u32 {
                for &j in self.links.get(i, 0) {
                    adj[j as usize].push(i);
                }
            }
            for list in &mut adj {
                list.sort_unstable();
                list.dedup();
            }
            // Kam degree wale padosi pehle.
            let degree: Vec<usize> = adj.iter().map(Vec::len).collect();
            for list in &mut adj {
                list.sort_by_key(|&j| (degree[j as usize], j));
            }
        }
        // `order[naya] = purana`.
        let mut order: Vec<u32> = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut starts: Vec<u32> = (0..n as u32).collect();
        match kind {
            Reorder::Bfs => starts.insert(0, entry),
            Reorder::Rcm => starts.sort_by_key(|&i| (adj[i as usize].len(), i)),
        }
        let mut queue = VecDeque::new();
        for s in starts {
            if seen[s as usize] {
                continue;
            }
            seen[s as usize] = true;
            queue.push_back(s);
            while let Some(c) = queue.pop_front() {
                order.push(c);
                for &nb in &adj[c as usize] {
                    if !seen[nb as usize] {
                        seen[nb as usize] = true;
                        queue.push_back(nb);
                    }
                }
            }
        }
        if kind == Reorder::Rcm {
            order.reverse();
        }
        drop(adj);
        let mut new_of = vec![0u32; n];
        for (new, &old) in order.iter().enumerate() {
            new_of[old as usize] = new as u32;
        }
        match &mut self.codes {
            Some(codes) => codes.reorder(&order),
            None => {
                let mut vectors = self.vectors.empty_like(self.dim);
                let mut buf = Vec::new();
                for &old in &order {
                    vectors.push(self.vectors.get(old, &mut buf));
                }
                self.vectors = vectors;
            }
        }
        let mut links = Links::new(self.options.flat_links, self.params.m * 2);
        let mut ids = Vec::with_capacity(n);
        let mut deleted = Vec::with_capacity(n);
        for &old in &order {
            links.push_node(self.links.level(old));
            ids.push(self.ids[old as usize]);
            deleted.push(self.deleted[old as usize]);
        }
        let mut list = Vec::new();
        for (new, &old) in order.iter().enumerate() {
            for l in 0..=self.links.level(old) {
                list.clear();
                list.extend(self.links.get(old, l).iter().map(|&x| new_of[x as usize]));
                links.set(new as u32, l, &list);
            }
        }
        for node in self.by_id.values_mut() {
            *node = new_of[*node as usize];
        }
        self.entry = Some((new_of[entry as usize], top));
        self.links = links;
        self.ids = ids;
        self.deleted = deleted;
    }

    /// Testing: jude hue nodes ke ids ka average farq (chhota = memory mein paas).
    #[doc(hidden)]
    pub fn mean_link_gap(&self) -> f64 {
        let (mut sum, mut count) = (0u64, 0u64);
        for n in 0..self.ids.len() as u32 {
            for &nb in self.links.get(n, 0) {
                sum += u64::from(n.abs_diff(nb));
                count += 1;
            }
        }
        sum as f64 / count.max(1) as f64
    }

    // Nodes `from..to` (bina `skip`) ko `q` ke top-`k` heap mein milao (brute force ka ek tukda).
    fn scan_top(
        &self,
        q: &Query,
        skip: u32,
        k: usize,
        (from, to): (u32, u32),
        heap: &mut BinaryHeap<Cand>,
    ) {
        let mut decode = Vec::new();
        for n in from..to {
            if n == skip || self.deleted[n as usize] {
                continue;
            }
            let c = Cand {
                d: self.score_to(q, n, &mut decode),
                n,
            };
            if heap.len() < k {
                heap.push(c);
            } else if heap.peek().is_some_and(|w| c < *w) {
                heap.pop();
                heap.push(c);
            }
        }
    }

    /// Sabse chhota `ef` jiske saath recall@`k` `target` (0..=1) tak pahunche, `samples` sample queries par binary
    /// search se.
    ///
    /// Query = koi stored vector, aur **wahi node graph se gayab** (leave-one-out): na ground truth mein, na jawab mein,
    /// na traversal mein. Sirf jawab se hatana kaafi nahi: us node ki apni neighbour list hi lagbhag jawab hai. (0.80
    /// target par asli recall 0.60 nikalta tha.) Phir bhi andaaza hai: asli queries data se door hon to recall kam hoga.
    ///
    /// Sirf f32 graph par: quantized graph mein exact ground truth ke liye asli vectors hain hi nahi, tab `None`. (DB
    /// aise graph ko storage ke vectors se tune karta hai: `indexer/retune.rs`.)
    pub fn tune_ef(&self, target: f64, k: usize, samples: usize) -> Option<usize> {
        if self.codes.is_some() {
            return None;
        }
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        Some(tune_on(self, target, k, samples, threads))
    }

    // `search` jaisa, par node `skip` ko graph mein maante hi nahi. Top-`k` ids.
    pub(crate) fn search_without(
        &self,
        query: &[f32],
        (skip, end): (u32, u32),
        k: usize,
        ef: usize,
    ) -> Vec<u64> {
        let Some((entry, top)) = self.entry else {
            return Vec::new();
        };
        let graph = Without {
            links: &self.links,
            skip,
        };
        // Entry hi hataya hua ho to uske kisi padosi se shuru (oonchi layer se).
        let (start, top) = if entry == skip {
            let next = (0..=top)
                .rev()
                .find_map(|l| self.links.get(entry, l).first().map(|&n| (n, l)));
            match next {
                Some(found) => found,
                None => return Vec::new(),
            }
        } else {
            (entry, top)
        };
        with_scratch(self.options.visited_pool, |sc| {
            let mut q = Query::default();
            self.prepare_query(query, &mut q);
            let mut st = SearchStats::default();
            let mut cur = Cand {
                d: self.score_to(&q, start, &mut sc.decode),
                n: start,
            };
            for layer in (1..=top).rev() {
                cur = self.greedy(&graph, &q, cur, layer, &mut st, &mut sc.decode);
            }
            let accept = |n: u32| n != skip && n < end && !self.deleted[n as usize];
            let patience = self.options.patience;
            self.search_layer(
                &graph,
                &q,
                &[cur],
                ef.max(k),
                0,
                patience,
                &accept,
                &mut st,
                sc,
            );
            sc.found
                .iter()
                .take(k)
                .map(|c| self.ids[c.n as usize])
                .collect()
        })
    }
}

// `Hnsw::tune_ef` ka kaam. Har `lend` chhota hai (ek chunk ya ek search), taaki beech mein writer lock le sake.
// Tune shuru hone ke baad jude nodes (`>= end`) na truth mein, na jawab mein.
pub(crate) fn tune_on<L: Lend>(
    src: &L,
    target: f64,
    k: usize,
    samples: usize,
    threads: usize,
) -> usize {
    let picked = src.lend(|h| {
        let live: Vec<u32> = (0..h.ids.len() as u32)
            .filter(|&n| !h.deleted[n as usize])
            .collect();
        if live.len() <= k + 1 || k == 0 || samples == 0 {
            return None;
        }
        let step = (live.len() / samples).max(1);
        let queries: Vec<(u32, Vec<f32>)> = live
            .iter()
            .step_by(step)
            .take(samples)
            .map(|&n| {
                let mut buf = Vec::new();
                (n, h.vectors.get(n, &mut buf).to_vec())
            })
            .collect();
        Some((queries, h.ids.len() as u32))
    });
    let Some((queries, end)) = picked else {
        return k.max(1); // itne kam vectors par har beam sab dekh leti hai
    };
    let exact_ids = |skip: u32, v: &[f32]| -> HashSet<u64> {
        let q = &Query {
            v: v.to_vec(),
            ..Query::default()
        };
        let mut heap = BinaryHeap::with_capacity(k + 1);
        for from in (0..end).step_by(TRUTH_CHUNK as usize) {
            let to = end.min(from.saturating_add(TRUTH_CHUNK));
            src.lend(|h| h.scan_top(q, skip, k, (from, to), &mut heap));
        }
        src.lend(|h| heap.iter().map(|c| h.ids[c.n as usize]).collect())
    };
    // Ground truth `threads` cores par (sabse mehnga hissa).
    let per = queries.len().div_ceil(threads.max(1)).max(1);
    let truth: Vec<HashSet<u64>> = std::thread::scope(|s| {
        let parts: Vec<_> = queries
            .chunks(per)
            .map(|part| {
                let exact_ids = &exact_ids;
                s.spawn(move || {
                    part.iter()
                        .map(|(n, q)| exact_ids(*n, q))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|p| p.join().unwrap_or_default())
            .collect()
    });
    let hits = |ef: usize| -> usize {
        queries
            .iter()
            .zip(&truth)
            .map(|((n, q), want)| {
                let got = src.lend(|h| h.search_without(q, (*n, end), k, ef));
                got.iter().filter(|id| want.contains(id)).count()
            })
            .sum()
    };
    let hits = |ef: usize| Ok::<_, std::convert::Infallible>(hits(ef));
    match smallest_ef(k, target * (truth.len() * k) as f64, false, hits) {
        Ok(ef) => ef,
        Err(never) => match never {},
    }
}

/// `from` se upar ka sabse chhota `ef` jispar `hits(ef) >= want`; koi na mile to upari seema (4096).
///
/// `plateau`: `ef` dugna karne par bhi hits na badhein to wahin ruko aur chhota wala lo. Rerank wali search ka recall
/// rerank ki gehraai par atak sakta hai; tab bada `ef` sirf dheema karta hai.
pub(crate) fn smallest_ef<E>(
    from: usize,
    want: f64,
    plateau: bool,
    mut hits: impl FnMut(usize) -> std::result::Result<usize, E>,
) -> std::result::Result<usize, E> {
    // Pehle upar ki seema dhoondo (dugna karte hue), phir beech mein binary search.
    let (mut low, mut high) = (from, from);
    let mut last = None;
    loop {
        let got = hits(high)?;
        if got as f64 >= want {
            break;
        }
        if let Some((ef, before)) = last.filter(|_| plateau) {
            if got <= before {
                return Ok(ef);
            }
        }
        if high >= MAX_EF {
            return Ok(MAX_EF.max(from));
        }
        last = Some((high, got));
        low = high + 1;
        high = (high * 2).min(MAX_EF);
    }
    while low < high {
        let mid = (low + high) / 2;
        if hits(mid)? as f64 >= want {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    Ok(high)
}
