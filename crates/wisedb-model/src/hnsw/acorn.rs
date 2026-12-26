//! Day 63: filter ke andar hi chalne wali search (ACORN, <https://arxiv.org/abs/2403.04871>).
//!
//! Aam filtered search ([`Hnsw::search`] ka `filter`) har node ka distance nikalti hai, chahe wo filter maane ya na maane:
//! 1% filter par 100 mein se 99 distance bekaar. Yahan sirf **filter maanne wale** nodes ka distance nikalta hai. Jo
//! padosi filter mein fail ho, uske padosi (2-hop) dekhe jaate hain, taaki maanne walon ka chhota graph juda rahe.

use std::cmp::Reverse;

use super::{with_scratch, Cand, Hnsw, SearchStats, PREFETCH_AHEAD};
use crate::error::Result;

// Aam raasta kitna aage tak: ummeed ka itna guna, aur chhote `ef` par kam se kam itne nodes.
const PATIENCE: f64 = 4.0;
const PATIENCE_BASE: u64 = 256;
// Door wale nateejon ka raasta mushkil hota hai: wahi `ef` par recall bahut girti hai (SIFT 300k: 0.70, 4 guna par 0.92).
const FAR_BEAM: usize = 4;

impl Hnsw {
    /// Filter wali search jo apna raasta khud badalti hai. Pehle aam raasta ([`Self::search`]); `share` = kitne hisse
    /// (0..=1) vectors filter maante hain. Filter query se bejod ho to `ef / share` ke aas-paas nodes mein `ef` nateeje mil
    /// jaane chahiye; kaafi aage tak na milein to maanne wale query se door hain, aur aam raasta lagbhag poora graph
    /// ghoomta: tab [`Self::search_acorn`]. `k` nateeje mile hi nahi to bhi wahi. Doosri value: kya raasta badla.
    #[allow(clippy::too_many_arguments)]
    pub fn search_filtered(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        filter: &dyn Fn(u64) -> bool,
        share: f64,
        seeds: &[u64],
        st: &mut SearchStats,
    ) -> Result<(Vec<(u64, f32)>, bool)> {
        let expected = ef.max(k) as f64 / share.clamp(1e-9, 1.0);
        let limit = (expected * PATIENCE) as u64 + PATIENCE_BASE;
        if let Some(hits) = self.search_limited(query, k, ef, Some(filter), limit, st)? {
            // `k` se kam = jahan tak links jaate hain sab dekh liya. Baaki matching kisi alag tukde mein hain: `seeds` se.
            if hits.len() >= k || self.is_grouped() {
                return Ok((hits, false));
            }
        }
        let ef = ef.max(k).saturating_mul(FAR_BEAM);
        let hits = self.search_acorn(query, k, ef, filter, seeds, true, st)?;
        Ok((hits, true))
    }

    /// Filter maanne wale `k` sabse nazdeek vectors, [`Self::search`] jaise format mein. `filter` ko ek node ke liye kai
    /// baar poocha ja sakta hai: sasta hona chahiye.
    ///
    /// `seeds`: filter maanne wale kuch ids. Query ke aas-paas koi maanne wala na ho to raasta wahin khatam ho jaata; tab
    /// search in se dobara shuru hoti hai. `two_hop = false`: fail hue padosi ke padosi nahi dekhte (ACORN-gamma, jahan
    /// graph hi zyada links ke saath bana ho).
    ///
    /// `k` se kam nateeje aa sakte hain, chahe maanne wale zyada hon.
    #[allow(clippy::too_many_arguments)]
    pub fn search_acorn(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        filter: &dyn Fn(u64) -> bool,
        seeds: &[u64],
        two_hop: bool,
        st: &mut SearchStats,
    ) -> Result<Vec<(u64, f32)>> {
        self.check_vec(query)?;
        let Some((entry, top)) = self.entry else {
            return Ok(Vec::new());
        };
        if k == 0 || self.live == 0 {
            return Ok(Vec::new());
        }
        let ef = ef.max(k);
        let accept = |n: u32| !self.deleted[n as usize] && filter(self.ids[n as usize]);
        // Ek node se itne se zyada naye padosi nahi: warna 2-hop par sau-sau distance ek saath.
        let most = self.max_links(0);
        let pooled = self.options.visited_pool;
        Ok(with_scratch(pooled, |sc| {
            let mut q = std::mem::take(&mut sc.query);
            self.prepare_query(query, &mut q);
            let mut cur = Cand {
                d: self.score_to(&q, entry, &mut sc.decode),
                n: entry,
            };
            st.distance_computations += 1;
            // Upar ki layers bina filter: bas query ke ilaake tak pahunchna hai.
            for layer in (1..=top).rev() {
                cur = self.greedy(&self.links, &q, cur, layer, st, &mut sc.decode);
            }
            sc.begin(self.ids.len(), pooled);
            let mut cands = std::mem::take(&mut sc.cands);
            let mut heap = std::mem::take(&mut sc.heap);
            let mut todo = std::mem::take(&mut sc.todo);
            let mut decode = std::mem::take(&mut sc.decode);
            let mut failed: Vec<u32> = Vec::new();
            cands.clear();
            heap.clear();
            sc.seen(cur.n, pooled);
            cands.push(Reverse(cur)); // shuruaat filter na maane tab bhi: iske padosi maan sakte hain
            if accept(cur.n) {
                heap.push(cur);
            }
            let mut seeds = seeds.iter().filter_map(|id| self.by_id.get(id).copied());
            loop {
                todo.clear();
                match cands.pop() {
                    Some(Reverse(c)) => {
                        if heap.len() >= ef && heap.peek().is_some_and(|worst| c > *worst) {
                            break;
                        }
                        failed.clear();
                        for &nb in self.links.get(c.n, 0) {
                            if sc.seen(nb, pooled) {
                                continue;
                            }
                            if accept(nb) {
                                todo.push(nb);
                            } else {
                                failed.push(nb);
                            }
                        }
                        if two_hop {
                            'full: for &f in &failed {
                                for &nb in self.links.get(f, 0) {
                                    if todo.len() >= most {
                                        break 'full;
                                    }
                                    // Fail hone wala "dekha hua" nahi likhte: wo kisi aur ka padosi ho to uske
                                    // zariye bhi raasta khulna chahiye.
                                    if accept(nb) && !sc.seen(nb, pooled) {
                                        todo.push(nb);
                                    }
                                }
                            }
                        }
                    }
                    // Raasta khatam par nateeje kam: agle seed se.
                    None if heap.len() < ef => match seeds.next() {
                        Some(n) if accept(n) && !sc.seen(n, pooled) => todo.push(n),
                        Some(_) => continue,
                        None => break,
                    },
                    None => break,
                }
                for &nb in todo.iter().take(PREFETCH_AHEAD) {
                    self.prefetch_node(nb);
                }
                for (i, &nb) in todo.iter().enumerate() {
                    if let Some(&ahead) = todo.get(i + PREFETCH_AHEAD) {
                        self.prefetch_node(ahead);
                    }
                    st.nodes_visited += 1;
                    st.distance_computations += 1;
                    let cand = Cand {
                        d: self.score_to(&q, nb, &mut decode),
                        n: nb,
                    };
                    if heap.len() < ef || heap.peek().is_some_and(|worst| cand < *worst) {
                        st.heap_ops += 2;
                        cands.push(Reverse(cand));
                        heap.push(cand);
                        if heap.len() > ef {
                            heap.pop();
                        }
                    }
                }
            }
            sc.found.clear();
            sc.found.extend(heap.drain());
            sc.found.sort_unstable();
            sc.cands = cands;
            sc.heap = heap;
            sc.todo = todo;
            sc.decode = decode;
            self.take_found(sc, q, k)
        }))
    }
}
