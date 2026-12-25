//! Day 60: build ke baad ke kaam — locality ke liye nodes ka naya kram (BFS / RCM), aur recall target se `ef` chunna.

use std::collections::{BinaryHeap, HashSet, VecDeque};

use super::{with_scratch, Adjacency, Cand, Hnsw, SearchStats};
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
        let mut vectors = self.vectors.empty_like(self.dim);
        let mut links = Links::new(self.options.flat_links, self.params.m * 2);
        let mut ids = Vec::with_capacity(n);
        let mut deleted = Vec::with_capacity(n);
        let mut buf = Vec::new();
        for &old in &order {
            vectors.push(self.vectors.get(old, &mut buf));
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
        self.vectors = vectors;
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

    // Sample node `skip` ko chhod kar uske vector `q` ke exact top-`k` live ids (brute force).
    fn exact_ids(&self, q: &[f32], skip: u32, k: usize) -> HashSet<u64> {
        let mut heap: BinaryHeap<Cand> = BinaryHeap::with_capacity(k + 1);
        let mut decode = Vec::new();
        for n in 0..self.ids.len() as u32 {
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
        heap.into_iter().map(|c| self.ids[c.n as usize]).collect()
    }

    /// Sabse chhota `ef` jiske saath recall@`k` `target` (0..=1) tak pahunche, `samples` sample queries par binary
    /// search se.
    ///
    /// Query = koi stored vector, aur **wahi node graph se gayab** (leave-one-out): na ground truth mein, na jawab mein,
    /// na traversal mein. Sirf jawab se hatana kaafi nahi: us node ki apni neighbour list hi lagbhag jawab hai. (0.80
    /// target par asli recall 0.60 nikalta tha.) Phir bhi andaaza hai: asli queries data se door hon to recall kam hoga.
    pub fn tune_ef(&self, target: f64, k: usize, samples: usize) -> usize {
        let live: Vec<u32> = (0..self.ids.len() as u32)
            .filter(|&n| !self.deleted[n as usize])
            .collect();
        if live.len() <= k + 1 || k == 0 || samples == 0 {
            return k.max(1); // itne kam vectors par har beam sab dekh leti hai
        }
        let step = (live.len() / samples).max(1);
        let queries: Vec<(u32, Vec<f32>)> = live
            .iter()
            .step_by(step)
            .take(samples)
            .map(|&n| {
                let mut buf = Vec::new();
                (n, self.vectors.get(n, &mut buf).to_vec())
            })
            .collect();
        // Ground truth saare cores par (sabse mehnga hissa).
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let per = queries.len().div_ceil(threads).max(1);
        let truth: Vec<HashSet<u64>> = std::thread::scope(|s| {
            let parts: Vec<_> = queries
                .chunks(per)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|(n, q)| self.exact_ids(q, *n, k))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            parts
                .into_iter()
                .flat_map(|p| p.join().unwrap_or_default())
                .collect()
        });
        let good_enough = |ef: usize| {
            let found: usize = queries
                .iter()
                .zip(&truth)
                .map(|((n, q), want)| {
                    let got = self.search_without(q, *n, k, ef);
                    got.iter().filter(|id| want.contains(id)).count()
                })
                .sum();
            found as f64 >= target * (truth.len() * k) as f64
        };
        // Pehle upar ki seema dhoondo (dugna karte hue), phir beech mein binary search.
        let (mut low, mut high) = (k, k);
        while !good_enough(high) {
            if high >= MAX_EF {
                return MAX_EF;
            }
            low = high + 1;
            high = (high * 2).min(MAX_EF);
        }
        while low < high {
            let mid = (low + high) / 2;
            if good_enough(mid) {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        high
    }

    // `search` jaisa, par node `skip` ko graph mein maante hi nahi. Top-`k` ids.
    fn search_without(&self, query: &[f32], skip: u32, k: usize, ef: usize) -> Vec<u64> {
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
            let mut q = Vec::new();
            self.prepare(query, &mut q);
            let mut st = SearchStats::default();
            let mut cur = Cand {
                d: self.score_to(&q, start, &mut sc.decode),
                n: start,
            };
            for layer in (1..=top).rev() {
                cur = self.greedy(&graph, &q, cur, layer, &mut st, &mut sc.decode);
            }
            let accept = |n: u32| n != skip && !self.deleted[n as usize];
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
