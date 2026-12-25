//! Day 60: parallel (bulk) build. Har node ki neighbour list ka apna lock (hnswlib jaisa).
//!
//! Saare nodes pehle (ek thread par, seeded levels ke saath) jud jaate hain; phir threads unhe graph mein link karte
//! hain. Lock kabhi ek se zyada node ka saath nahi pakda jaata, isliye deadlock nahi. Parallel build ka graph har baar
//! thoda alag ho sakta hai; `threads <= 1` wahi graph banata hai jo ek-ek `insert` se banta (deterministic mode).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{with_scratch, Adjacency, Cand, Hnsw, Scratch, SearchStats};
use crate::error::Result;

// Shuru ke itne nodes ek hi thread jodta hai: khaali graph mein saare threads ek doosre ko na dekh paayein to graph
// tukdon mein bant sakta hai.
const SEQUENTIAL_HEAD: usize = 512;

// Poisoned lock se na ghabrao: list har step par valid rehti hai.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// Build ke dauran links: node -> [layer -> neighbours], har node ka apna lock.
struct Locked(Vec<Mutex<Vec<Vec<u32>>>>);

impl Adjacency for Locked {
    fn each<R>(&self, n: u32, layer: usize, f: impl FnOnce(&[u32]) -> R) -> R {
        f(&lock(&self.0[n as usize])[layer])
    }
}

impl Hnsw {
    /// Kai vectors ek saath jodo, `threads` threads par. Koi vector galat ho to kuch nahi judta.
    pub fn insert_bulk(&mut self, items: Vec<(u64, Vec<f32>)>, threads: usize) -> Result<()> {
        for (_, v) in &items {
            self.check_vec(v)?;
        }
        if threads <= 1 || items.len() < 2 {
            for (id, v) in items {
                self.insert(id, v)?;
            }
            return Ok(());
        }
        let first = self.ids.len();
        for (id, v) in items {
            self.push_node(id, v)?;
        }
        let end = self.ids.len();
        let locked = Locked(
            (0..end as u32)
                .map(|n| {
                    let lists = (0..=self.links.level(n))
                        .map(|l| self.links.get(n, l).to_vec())
                        .collect();
                    Mutex::new(lists)
                })
                .collect(),
        );
        // Khaali graph: pehla naya node entry.
        let start = self
            .entry
            .unwrap_or((first as u32, self.links.level(first as u32)));
        let entry = Mutex::new(start);
        let head = end.min(first + SEQUENTIAL_HEAD);
        let pooled = self.options.visited_pool;
        let graph = &*self; // threads ko sirf padhne wala borrow
        with_scratch(pooled, |sc| {
            for i in first..head {
                graph.connect_locked(i as u32, &locked, &entry, sc);
            }
        });
        let next = AtomicUsize::new(head);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    with_scratch(pooled, |sc| loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= end {
                            break;
                        }
                        graph.connect_locked(i as u32, &locked, &entry, sc);
                    });
                });
            }
        });
        self.entry = Some(entry.into_inner().unwrap_or_else(PoisonError::into_inner));
        // Lists ko asli layout mein wapas.
        for (n, lists) in locked.0.into_iter().enumerate() {
            let lists = lists.into_inner().unwrap_or_else(PoisonError::into_inner);
            for (l, list) in lists.iter().enumerate() {
                self.links.set(n as u32, l, list);
            }
        }
        Ok(())
    }

    // Pehle se jude node `idx` ko graph mein link karo (doosre threads saath-saath yahi kar rahe hain).
    fn connect_locked(&self, idx: u32, g: &Locked, entry: &Mutex<(u32, usize)>, sc: &mut Scratch) {
        let level = self.links.level(idx);
        let guard = lock(entry);
        let (ep, top) = *guard;
        if ep == idx {
            return; // pehla node: baaki isse judenge
        }
        // Naya sabse ooncha node entry badlega: tab tak lock pakde rakho (aisa bahut kam hota hai).
        let hold = (level > top).then_some(guard);
        // Stored vector hi query hai (cosine ho to pehle se normalize).
        let mut buf = Vec::new();
        let q = self.vectors.get(idx, &mut buf).to_vec();
        let mut st = SearchStats::default();
        let mut cur = Cand {
            d: self.score_to(&q, ep, &mut sc.decode),
            n: ep,
        };
        for layer in ((level + 1)..=top).rev() {
            cur = self.greedy(g, &q, cur, layer, &mut st, &mut sc.decode);
        }
        let mut eps = vec![cur];
        for layer in (0..=level.min(top)).rev() {
            let ef = self.params.ef_construction;
            self.search_layer(g, &q, &eps, ef, layer, 0, &|n| n != idx, &mut st, sc);
            std::mem::swap(&mut eps, &mut sc.found);
            for c in self.select(&eps, self.params.m) {
                // Apni list mein bhi "jodo", badlo nahi: kisi aur thread ne beech mein link daala ho to wo na khoye.
                self.link_locked(g, idx, c.n, layer);
                self.link_locked(g, c.n, idx, layer);
            }
        }
        if let Some(mut h) = hold {
            *h = (idx, level);
        }
    }

    fn link_locked(&self, g: &Locked, from: u32, to: u32, layer: usize) {
        let mut lists = lock(&g.0[from as usize]);
        let list = &mut lists[layer];
        if list.contains(&to) {
            return;
        }
        list.push(to);
        let max = self.max_links(layer);
        if list.len() > max {
            *list = self.shrink(from, list, max);
        }
    }
}
