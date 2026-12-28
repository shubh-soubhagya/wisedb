//! Day 60: parallel (bulk) build. Har node ki neighbour list ka apna lock (hnswlib jaisa).
//!
//! Saare nodes pehle (ek thread par, seeded levels ke saath) jud jaate hain; phir threads unhe graph mein link karte
//! hain. Lock kabhi ek se zyada node ka saath nahi pakda jaata, isliye deadlock nahi. Parallel build ka graph har baar
//! thoda alag ho sakta hai; `threads <= 1` wahi graph banata hai jo ek-ek `insert` se banta (deterministic mode).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{with_scratch, Adjacency, Cand, Hnsw, Query, Scratch, SearchStats};
use crate::error::{ModelError, Result};

// Shuru ke itne nodes ek hi thread jodta hai: khaali graph mein saare threads ek doosre ko na dekh paayein to graph
// tukdon mein bant sakta hai.
const SEQUENTIAL_HEAD: usize = 512;
// Isse chhota group poora ek hi thread jodta hai.
const PARALLEL_GROUP: usize = 10_000;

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
        self.insert_bulk_probed(items, threads, &|_, _, _| {})
    }

    // `insert_bulk`, ek test hook ke saath: `probe(links, idx, layer)` har baar jab koi padosi `idx` ko apni list mein
    // jodta hai, yaani `idx` us layer par doosre threads ko dikhne lagta hai.
    fn insert_bulk_probed(
        &mut self,
        items: Vec<(u64, Vec<f32>)>,
        threads: usize,
        probe: &(impl Fn(&Locked, u32, usize) + Sync),
    ) -> Result<()> {
        for (_, v) in &items {
            self.check_vec(v)?;
        }
        if self.codes.is_some() {
            // Parallel linking f32 vectors par chalti hai; quantized graph mein ek-ek karke.
            for (id, v) in items {
                self.insert(id, v)?;
            }
            return Ok(());
        }
        let first = self.ids.len();
        for (id, v) in items {
            self.push_node(id, &v, 0)?; // har vector jodte hi chhoot jaata hai: do copy saath nahi rehtin
        }
        self.link_probed(first, threads, &AtomicBool::new(false), probe);
        Ok(())
    }

    /// Node jodo par graph mein link **mat** karo (search ko abhi nahi dikhega). Saare jodne ke baad
    /// [`Self::link_from`]. Isse bada load bina saare vectors ki doosri copy rakhe ho jaata hai.
    pub(crate) fn push_unlinked(&mut self, id: u64, vector: &[f32], group: u32) -> Result<()> {
        self.check_vec(vector)?;
        if self.codes.is_some() {
            return Err(ModelError::InvalidSchema(
                "bulk load quantize se pehle hona chahiye".into(),
            ));
        }
        self.push_node(id, vector, group)
    }

    /// Node `first` se aage ke saare nodes ko graph mein jodo. `stop` par beech mein ruk kar `false`: tab ye graph
    /// adhoora hai, phenk do.
    pub(crate) fn link_from(&mut self, first: usize, threads: usize, stop: &AtomicBool) -> bool {
        self.link_probed(first, threads, stop, &|_, _, _| {})
    }

    fn link_probed(
        &mut self,
        first: usize,
        threads: usize,
        stop: &AtomicBool,
        probe: &(impl Fn(&Locked, u32, usize) + Sync),
    ) -> bool {
        let end = self.ids.len();
        if first >= end {
            return true;
        }
        let pooled = self.options.visited_pool;
        if threads <= 1 || end - first < 2 {
            for i in first as u32..end as u32 {
                if stop.load(Ordering::Relaxed) {
                    return false;
                }
                let q = self.stored_query(i);
                let level = self.links.level(i);
                let group = self.group_of(i);
                let plan = with_scratch(pooled, |sc| self.plan_links(i, group, level, &q, sc));
                self.install_links(i, group, level, plan);
            }
            return true;
        }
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
        // Threads ko sirf padhne wala borrow.
        let graph = &*self;
        // Khaali graph (ya group): pehla naya node entry.
        let start = |nodes: &[u32]| {
            let (n, group) = (nodes[0], graph.group_of(nodes[0]));
            Mutex::new(graph.entry_of(group).unwrap_or((n, graph.links.level(n))))
        };
        let connect = |nodes: &[u32], entry: &Mutex<(u32, usize)>, sc: &mut Scratch| {
            for &i in nodes {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                graph.connect_locked(i, &locked, entry, sc, probe);
            }
        };
        let batches = self.batches(first as u32);
        let entries: Vec<Mutex<(u32, usize)>> = batches.iter().map(|b| start(b)).collect();
        // Chhote groups: har ek poora ek hi thread par, threads groups baant lete hain.
        let small = |b: &Vec<u32>| graph.is_grouped() && b.len() < PARALLEL_GROUP;
        let next = AtomicUsize::new(0);
        if batches.iter().any(small) {
            std::thread::scope(|s| {
                for _ in 0..threads {
                    s.spawn(|| {
                        with_scratch(pooled, |sc| loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            match batches.get(i) {
                                Some(b) if small(b) => connect(b, &entries[i], sc),
                                Some(_) => {}
                                None => break,
                            }
                        });
                    });
                }
            });
        }
        // Bade (aur bina groups wala poora graph): ek-ek karke, har ek par saare threads.
        for (nodes, entry) in batches.iter().zip(&entries).filter(|(b, _)| !small(b)) {
            let (head, rest) = nodes.split_at(nodes.len().min(SEQUENTIAL_HEAD));
            with_scratch(pooled, |sc| connect(head, entry, sc));
            let next = AtomicUsize::new(0);
            std::thread::scope(|s| {
                for _ in 0..threads {
                    s.spawn(|| {
                        with_scratch(pooled, |sc| loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            match rest.get(i..=i) {
                                Some(one) if !stop.load(Ordering::Relaxed) => {
                                    connect(one, entry, sc)
                                }
                                _ => break,
                            }
                        });
                    });
                }
            });
        }
        for (nodes, entry) in batches.iter().zip(entries) {
            let group = self.group_of(nodes[0]);
            let entry = entry.into_inner().unwrap_or_else(PoisonError::into_inner);
            self.set_entry(group, entry);
        }
        // Lists ko asli layout mein wapas.
        for (n, lists) in locked.0.into_iter().enumerate() {
            let lists = lists.into_inner().unwrap_or_else(PoisonError::into_inner);
            for (l, list) in lists.iter().enumerate() {
                self.links.set(n as u32, l, list);
            }
        }
        !stop.load(Ordering::Relaxed)
    }

    // Pehle se jude node `idx` ko graph mein link karo (doosre threads saath-saath yahi kar rahe hain).
    //
    // Do hisse: pehle har layer ke neighbours **dhoondo** (koi link nahi, to node kisi ko nahi dikhta), phir **neeche se
    // upar** jodo. Upar se jodne par doosra thread layer 1 par is node tak pahunch kar layer 0 par uski khaali list se
    // shuru karta tha, aur uska node sirf isi ek padosi se jud kar reh jaata.
    fn connect_locked(
        &self,
        idx: u32,
        g: &Locked,
        entry: &Mutex<(u32, usize)>,
        sc: &mut Scratch,
        probe: &impl Fn(&Locked, u32, usize),
    ) {
        let level = self.links.level(idx);
        let guard = lock(entry);
        let (ep, top) = *guard;
        if ep == idx {
            return; // pehla node: baaki isse judenge
        }
        // Naya sabse ooncha node entry badlega: tab tak lock pakde rakho (aisa bahut kam hota hai).
        let hold = (level > top).then_some(guard);
        let q = self.stored_query(idx);
        let mut st = SearchStats::default();
        let mut cur = Cand {
            d: self.score_to(&q, ep, &mut sc.decode),
            n: ep,
        };
        for layer in ((level + 1)..=top).rev() {
            cur = self.greedy(g, &q, cur, layer, &mut st, &mut sc.decode);
        }
        let mut eps = vec![cur];
        let mut plan = Vec::with_capacity(level.min(top) + 1); // (layer, chune hue neighbours)
        for layer in (0..=level.min(top)).rev() {
            let ef = self.params.ef_construction;
            self.search_layer(
                g,
                &q,
                &eps,
                ef,
                layer,
                0,
                &|n| n != idx,
                u64::MAX,
                &mut st,
                sc,
            );
            std::mem::swap(&mut eps, &mut sc.found);
            plan.push((
                layer,
                self.select(&eps, self.params.m, &|a, b| self.score_nodes(a, b)),
            ));
        }
        // Layer 0 pehle. Har layer par pehle apni poori list, phir ulte links.
        for (layer, chosen) in plan.into_iter().rev() {
            // Apni list mein bhi "jodo", badlo nahi: kisi aur thread ne beech mein link daala ho to wo na khoye.
            for c in &chosen {
                self.link_locked(g, idx, c.n, layer);
            }
            for c in &chosen {
                self.link_locked(g, c.n, idx, layer);
                probe(g, idx, layer);
            }
        }
        if let Some(mut h) = hold {
            *h = (idx, level);
        }
    }

    // Stored f32 vector hi query (cosine ho to pehle se normalize). Bulk linking sirf f32 graph par hoti hai.
    fn stored_query(&self, n: u32) -> Query {
        let mut buf = Vec::new();
        Query {
            v: self.vectors.get(n, &mut buf).to_vec(),
            ..Query::default()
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
            *list = self.shrink(from, list, max, &|a, b| self.score_nodes(a, b));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::hnsw::{FlatIndex, HnswParams};
    use crate::schema::Metric;

    const DIM: usize = 8;

    // Cluster ke kram mein points: `clusters` x `per`, har cluster apne center ke paas.
    fn clustered(clusters: u64, per: u64) -> Vec<(u64, Vec<f32>)> {
        let mut seed = 7u64;
        let mut unit = move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        let mut out = Vec::new();
        for c in 0..clusters {
            let center: Vec<f32> = (0..DIM).map(|_| unit() * 4.0).collect();
            for i in 0..per {
                let v = center.iter().map(|x| x + unit()).collect();
                out.push((c * per + i, v));
            }
        }
        out
    }

    fn params() -> HnswParams {
        HnswParams {
            m: 8,
            ef_construction: 64,
            ..HnswParams::default()
        }
    }

    fn index() -> Hnsw {
        Hnsw::new(DIM, Metric::L2, params()).unwrap()
    }

    // Jab koi node layer L par dikhne lage, tab tak uski apni layer 0..=L ki lists bhari honi chahiye.
    #[test]
    fn a_node_becomes_visible_only_after_its_lower_layers() {
        let mut h = index();
        let upper = AtomicUsize::new(0);
        h.insert_bulk_probed(clustered(4, 500), 4, &|g, idx, layer| {
            if layer > 0 {
                upper.fetch_add(1, Ordering::Relaxed);
            }
            let lists = lock(&g.0[idx as usize]);
            for l in 0..=layer {
                assert!(
                    !lists[l].is_empty(),
                    "node {idx} layer {layer} par dikha, layer {l} khaali"
                );
            }
        })
        .unwrap();
        assert!(
            upper.load(Ordering::Relaxed) > 0,
            "upar ki layer juda hi nahi"
        );
    }

    // Layer 0 par entry se na pahunchne wale nodes, aur 2 se kam neighbours wale.
    fn weak_nodes(h: &Hnsw) -> (usize, usize) {
        let (entry, _) = h.entry.unwrap();
        let mut seen = HashSet::from([entry]);
        let mut todo = vec![entry];
        while let Some(n) = todo.pop() {
            for &nb in h.links.get(n, 0) {
                if seen.insert(nb) {
                    todo.push(nb);
                }
            }
        }
        let small = (0..h.ids.len() as u32)
            .filter(|&n| h.links.get(n, 0).len() < 2)
            .count();
        (h.ids.len() - seen.len(), small)
    }

    // Kaam D: indexer ki tarah 8 plan saath, phir ek-ek likhna. Kram mein aaye clusters sabse mushkil haalat.
    #[test]
    fn inserts_planned_together_keep_the_graph_as_good() {
        let items = clustered(20, 200);
        let mut flat = FlatIndex::new(DIM, Metric::L2);
        for (id, v) in &items {
            flat.insert(*id, v.clone()).unwrap();
        }
        let mut one = index();
        let mut many = index();
        for (id, v) in &items {
            one.insert(*id, v.clone()).unwrap();
        }
        let (first, rest) = items.split_at(1_000);
        for (id, v) in first {
            many.insert(*id, v.clone()).unwrap();
        }
        for chunk in rest.chunks(8) {
            let plans: Vec<_> = chunk
                .iter()
                .enumerate()
                .map(|(ahead, (_, v))| many.plan_insert_ahead(v, 0, ahead).unwrap())
                .collect();
            for ((id, _), plan) in chunk.iter().zip(plans) {
                many.finish_insert(*id, plan).unwrap();
            }
        }
        many.check_invariants().unwrap();
        let ((lost1, small1), (lost, small)) = (weak_nodes(&one), weak_nodes(&many));
        assert!(lost <= lost1 + 4, "na pahunchne wale: {lost} vs {lost1}");
        assert!(small <= small1 + 4, "chhoti lists: {small} vs {small1}");
        let recall = |h: &Hnsw| {
            let mut found = 0;
            for (_, q) in items.iter().step_by(20) {
                let want: HashSet<u64> = flat
                    .search(q, 10, None)
                    .unwrap()
                    .iter()
                    .map(|x| x.0)
                    .collect();
                let got = h.search(q, 10, 64, None).unwrap();
                found += got.iter().filter(|x| want.contains(&x.0)).count();
            }
            found as f64 / (items.len() / 20 * 10) as f64
        };
        let (r1, r) = (recall(&one), recall(&many));
        assert!(r >= r1 - 0.01, "recall {r} vs {r1}");
    }

    // Do paas ke points saath plan: beech wale node ki list bhari hai. Doosra likhte waqt pehle wale ka link na mite.
    #[test]
    fn a_planned_insert_does_not_erase_its_peers_link() {
        let params = HnswParams {
            m: 2,
            ..HnswParams::default()
        };
        let mut h = Hnsw::new(2, Metric::L2, params).unwrap();
        // Beech ka node (id 0, andar ka index 0) aur chaaron taraf door ke: uski list (max 4) bhar jaati hai.
        for (id, v) in [
            [0.0, 0.0],
            [10.0, 0.0],
            [-10.0, 0.0],
            [0.0, 10.0],
            [0.0, -10.0],
        ]
        .iter()
        .enumerate()
        {
            h.insert(id as u64, v.to_vec()).unwrap();
        }
        assert_eq!(h.links.get(0, 0).len(), 4);
        let a = h.plan_insert_ahead(&[1.0, 0.0], 0, 0).unwrap();
        let b = h.plan_insert_ahead(&[0.0, 1.0], 0, 1).unwrap();
        h.finish_insert(5, a).unwrap();
        h.finish_insert(6, b).unwrap();
        let links = h.links.get(0, 0);
        assert!(links.contains(&5) && links.contains(&6), "{links:?}");
    }

    // Kram mein aaye clusters, 8 threads: graph ek thread wale jitna hi juda hua aur utna hi sahi.
    #[test]
    fn parallel_build_of_ordered_clusters_is_as_good_as_sequential() {
        let items = clustered(20, 200);
        let mut flat = FlatIndex::new(DIM, Metric::L2);
        for (id, v) in &items {
            flat.insert(*id, v.clone()).unwrap();
        }
        let queries: Vec<Vec<f32>> = items.iter().step_by(20).map(|(_, v)| v.clone()).collect();
        let recall = |h: &Hnsw| {
            let mut found = 0;
            for q in &queries {
                let want: HashSet<u64> = flat
                    .search(q, 10, None)
                    .unwrap()
                    .iter()
                    .map(|x| x.0)
                    .collect();
                let got = h.search(q, 10, 64, None).unwrap();
                found += got.iter().filter(|x| want.contains(&x.0)).count();
            }
            found as f64 / (queries.len() * 10) as f64
        };
        let mut one = index();
        one.insert_bulk(items.clone(), 1).unwrap();
        let mut many = index();
        many.insert_bulk(items, 8).unwrap();
        many.check_invariants().unwrap();
        let ((lost1, small1), (lost, small)) = (weak_nodes(&one), weak_nodes(&many));
        assert!(lost <= lost1 + 4, "na pahunchne wale: {lost} vs {lost1}");
        assert!(small <= small1 + 4, "chhoti lists: {small} vs {small1}");
        let (r1, r) = (recall(&one), recall(&many));
        assert!(
            r >= r1 - 0.005,
            "recall {r} vs {r1}; {}",
            misses(&many, &flat, &queries)
        );
    }

    // Fail hone par: kaun si rows chhooti, unke padosi kitne (andar / bahar), aur kya bada `ef` unhe dhoond leta hai.
    // Bada `ef` bhi na dhoonde to graph mein chhed hai; dhoond le to sirf search ki seema.
    fn misses(h: &Hnsw, flat: &FlatIndex, queries: &[Vec<f32>]) -> String {
        let mut incoming = vec![0usize; h.ids.len()];
        for n in 0..h.ids.len() as u32 {
            for &nb in h.links.get(n, 0) {
                incoming[nb as usize] += 1;
            }
        }
        let ids = |found: Vec<(u64, f32)>| found.iter().map(|x| x.0).collect::<HashSet<u64>>();
        let mut out = String::new();
        for (qi, q) in queries.iter().enumerate() {
            let want = ids(flat.search(q, 10, None).unwrap());
            let got = ids(h.search(q, 10, 64, None).unwrap());
            let wide = ids(h.search(q, 10, 512, None).unwrap());
            for id in want.difference(&got) {
                // `clustered` mein id = node index.
                let n = *id as u32;
                out += &format!(
                    "\n  query {qi}: id {id} (cluster {}) out={} in={} ef512={}",
                    id / 200,
                    h.links.get(n, 0).len(),
                    incoming[n as usize],
                    wide.contains(id)
                );
            }
        }
        out
    }
}
