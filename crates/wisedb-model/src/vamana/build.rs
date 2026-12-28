//! Vamana graph banana: nodes ek random kram mein judte hain, har ek ke liye medoid se beam search, phir robust prune.
//!
//! Graph khaali se shuru hota hai (paper random graph se shuru karta hai: pehle chakkar ki search lambi hoti hai). Dusra
//! chakkar har node ko poore graph ke saath dobara jodta hai, isliye pehle jude nodes bhi peeche nahi rehte.
//!
//! Threads: har node ki list ka apna lock, ek waqt mein ek hi lock. Ek thread par graph har baar wahi; zyada par thoda alag.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::VamanaParams;
use crate::hnsw::SearchStats;
use crate::hnsw_store::Aligned;
use crate::ivf::Rng;
use crate::quant::Work;
use crate::simd::{prefetch, Kernels};

// Shuru ke itne nodes ek hi thread: khaali graph mein threads ek doosre ko nahi dekh paate.
const HEAD: usize = 512;
// Build ke dauran list `r` se itni lambi ho sakti hai (guna), taaki har ulte link par prune na chale.
pub(super) const SLACK: f64 = 1.3;
// Aakhri safai mein ek tukde mein itne nodes.
const TIDY: usize = 1_024;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Poisoned bhi theek: list har kadam par valid rehti hai.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Taiyaar graph: node `i` ke `[ginti, padosi ..]`, `r + 1` u32 ke barabar khaane.
#[derive(Debug)]
pub(super) struct Graph {
    r: usize,
    links: Vec<u32>,
    /// Search yahan se shuru (medoid).
    pub(super) entry: u32,
}

impl Graph {
    pub(super) fn len(&self) -> usize {
        self.links.len() / (self.r + 1)
    }

    pub(super) fn get(&self, n: u32) -> &[u32] {
        let row = &self.links[n as usize * (self.r + 1)..][..self.r + 1];
        &row[1..=row[0] as usize]
    }

    // Jagah ho to jodo.
    fn push(&mut self, n: u32, x: u32) -> bool {
        let row = &mut self.links[n as usize * (self.r + 1)..][..self.r + 1];
        let count = row[0] as usize;
        if count == self.r {
            return false;
        }
        row[count + 1] = x;
        row[0] += 1;
        true
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.links.capacity() * 4
    }

    // `from` se jahan-jahan pahunch sakte hain nishaan lagao; kitne naye.
    fn mark(&self, from: u32, seen: &mut [bool]) -> usize {
        let mut todo = vec![from];
        seen[from as usize] = true;
        let mut count = 1;
        while let Some(n) = todo.pop() {
            for &x in self.get(n) {
                if !std::mem::replace(&mut seen[x as usize], true) {
                    count += 1;
                    todo.push(x);
                }
            }
        }
        count
    }

    pub(super) fn reachable(&self) -> usize {
        if self.links.is_empty() {
            return 0;
        }
        self.mark(self.entry, &mut vec![false; self.len()])
    }
}

/// Beam ka ek node.
#[derive(Clone, Copy, Debug)]
struct Cand {
    d: f32,
    n: u32,
    // Iske padosi abhi nahi dekhe.
    open: bool,
}

/// Sabse paas ke `cap` nodes, kram mein.
#[derive(Debug, Default)]
pub(super) struct Beam {
    items: Vec<Cand>,
    cap: usize,
    // Isse pehle sab dekhe ja chuke.
    at: usize,
}

impl Beam {
    pub(super) fn reset(&mut self, cap: usize) {
        self.items.clear();
        self.cap = cap.max(1);
        self.at = 0;
    }

    pub(super) fn add(&mut self, d: f32, n: u32) {
        let before = |c: &Cand| c.d.total_cmp(&d).then(c.n.cmp(&n)).is_lt();
        if self.items.len() == self.cap {
            if self.items.last().is_some_and(before) {
                return; // sabse door wale se bhi door
            }
            self.items.pop();
        }
        let i = self.items.partition_point(before);
        self.items.insert(i, Cand { d, n, open: true });
        self.at = self.at.min(i);
    }

    /// Sabse paas wala node jo abhi nahi dekha.
    pub(super) fn next(&mut self) -> Option<(f32, u32)> {
        while let Some(c) = self.items.get_mut(self.at) {
            self.at += 1;
            if std::mem::take(&mut c.open) {
                return Some((c.d, c.n));
            }
        }
        None
    }

    pub(super) fn nearest(&self, k: usize) -> impl Iterator<Item = u32> + '_ {
        self.items.iter().take(k).map(|c| c.n)
    }
}

/// Ek search ka saamaan, dobara use hone wala.
#[derive(Debug, Default)]
pub(super) struct Scratch {
    // `seen[n] == now` = is search mein dekha.
    seen: Vec<u32>,
    now: u32,
    pub(super) beam: Beam,
    // Jin nodes ke padosi dekhe gaye, unki doori ke saath: prune ke candidates.
    expanded: Vec<(f32, u32)>,
    list: Vec<u32>,
    chosen: Vec<(f32, u32)>,
}

impl Scratch {
    fn begin(&mut self, n: usize, l: usize) {
        if self.seen.len() < n {
            self.seen.resize(n, 0);
        }
        self.now = self.now.wrapping_add(1);
        if self.now == 0 {
            self.seen.fill(0); // u32 ghoom gaya: purane nishaan ab jhoothe
            self.now = 1;
        }
        self.beam.reset(l);
        self.expanded.clear();
    }

    fn first_time(&mut self, n: u32) -> bool {
        std::mem::replace(&mut self.seen[n as usize], self.now) != self.now
    }
}

/// `starts` se `q` ki taraf beam search. `list` = node ke padosi. Nateeja `sc.beam` aur `sc.expanded` mein.
#[allow(clippy::too_many_arguments)]
pub(super) fn walk(
    points: &Aligned,
    kernels: &Kernels,
    q: &[f32],
    starts: &[u32],
    l: usize,
    list: &impl Fn(u32, &mut Vec<u32>),
    sc: &mut Scratch,
    st: &mut SearchStats,
) {
    sc.begin(points.len(), l);
    for &n in starts {
        if sc.first_time(n) {
            st.distance_computations += 1;
            sc.beam.add((kernels.l2sq)(q, points.get(n as usize)), n);
        }
    }
    let mut near = std::mem::take(&mut sc.list);
    while let Some((d, n)) = sc.beam.next() {
        sc.expanded.push((d, n));
        st.nodes_visited += 1;
        near.clear();
        list(n, &mut near);
        near.retain(|&x| sc.first_time(x));
        for &x in &near {
            prefetch(points.get(x as usize).as_ptr().cast());
        }
        st.distance_computations += near.len() as u64;
        for &x in &near {
            sc.beam.add((kernels.l2sq)(q, points.get(x as usize)), x);
        }
    }
    sc.list = near;
}

// `cands` (`p` se doori, node) mein se zyada se zyada `r`: paas wale pehle, aur jis tak kisi chune hue se `alpha` guna paas
// ka raasta ho wo nahi. Nateeja `cands` mein hi, paas wale pehle.
pub(super) fn prune(
    points: &Aligned,
    kernels: &Kernels,
    cands: &mut Vec<(f32, u32)>,
    alpha: f32,
    r: usize,
    chosen: &mut Vec<(f32, u32)>,
) {
    cands.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    cands.dedup_by_key(|c| c.1); // ek node ki doori hamesha wahi, isliye dohraav saath-saath
    chosen.clear();
    for &(d, n) in cands.iter() {
        if chosen.len() == r {
            break;
        }
        let v = points.get(n as usize);
        let covered = |&(_, c): &(f32, u32)| alpha * (kernels.l2sq)(points.get(c as usize), v) <= d;
        if !chosen.iter().any(covered) {
            chosen.push((d, n));
        }
    }
    std::mem::swap(cands, chosen);
}

// Average vector ke sabse paas wala: search yahan se shuru ho to har taraf barabar doori.
fn medoid(points: &Aligned, kernels: &Kernels) -> u32 {
    let mut mean = vec![0f64; points.dim()];
    for i in 0..points.len() {
        for (m, &x) in mean.iter_mut().zip(points.get(i)) {
            *m += f64::from(x);
        }
    }
    let n = points.len() as f64;
    let mean: Vec<f32> = mean.into_iter().map(|m| (m / n) as f32).collect();
    let mut best = (f32::INFINITY, 0);
    for i in 0..points.len() {
        let d = (kernels.l2sq)(&mean, points.get(i));
        if d < best.0 {
            best = (d, i as u32);
        }
    }
    best.1
}

struct Builder<'a> {
    points: &'a Aligned,
    kernels: &'static Kernels,
    params: &'a VamanaParams,
    lists: Vec<Mutex<Vec<u32>>>,
    entry: u32,
    // Itni lambi hone par hi ulte link wali list prune hoti hai.
    slack: usize,
}

impl Builder<'_> {
    fn dist(&self, a: u32, b: u32) -> f32 {
        (self.kernels.l2sq)(self.points.get(a as usize), self.points.get(b as usize))
    }

    fn connect(&self, p: u32, alpha: f32, sc: &mut Scratch) {
        let list = |n: u32, out: &mut Vec<u32>| {
            out.extend_from_slice(&lock(&self.lists[n as usize]));
        };
        walk(
            self.points,
            self.kernels,
            self.points.get(p as usize),
            &[self.entry],
            self.params.l,
            &list,
            sc,
            &mut SearchStats::default(),
        );
        let mut cands = std::mem::take(&mut sc.expanded);
        let mut chosen = std::mem::take(&mut sc.chosen);
        cands.retain(|c| c.1 != p);
        let prune = |cands: &mut Vec<(f32, u32)>, chosen: &mut Vec<(f32, u32)>| {
            prune(
                self.points,
                self.kernels,
                cands,
                alpha,
                self.params.r,
                chosen,
            );
        };
        {
            // Lock ke andar: beech mein kisi aur thread ka joda link bhi candidates mein aaye, khoye nahi.
            let mut mine = lock(&self.lists[p as usize]);
            cands.extend(mine.iter().map(|&x| (self.dist(p, x), x)));
            prune(&mut cands, &mut chosen);
            mine.clear();
            mine.extend(cands.iter().map(|c| c.1));
        }
        // Ulte links. `mine` chhoot chuka: do lock ek saath kabhi nahi.
        let mut near = std::mem::take(&mut sc.list);
        near.clear();
        near.extend(cands.iter().map(|c| c.1));
        for &x in &near {
            let mut theirs = lock(&self.lists[x as usize]);
            if theirs.contains(&p) {
                continue;
            }
            theirs.push(p);
            if theirs.len() > self.slack {
                cands.clear();
                cands.extend(theirs.iter().map(|&y| (self.dist(x, y), y)));
                prune(&mut cands, &mut chosen);
                theirs.clear();
                theirs.extend(cands.iter().map(|c| c.1));
            }
        }
        sc.list = near;
        sc.expanded = cands;
        sc.chosen = chosen;
    }

    // `order` ke saare nodes ek baar. `false` = roka gaya.
    fn pass(&self, order: &[u32], alpha: f32, head: usize, work: &Work<'_>) -> bool {
        let (head, rest) = order.split_at(head.min(order.len()));
        let mut sc = Scratch::default();
        for &p in head {
            if work.stopped() {
                return false;
            }
            self.connect(p, alpha, &mut sc);
        }
        let next = AtomicUsize::new(0);
        let run = |mut sc: Scratch| {
            while let Some(&p) = rest.get(next.fetch_add(1, Ordering::Relaxed)) {
                if work.stopped() {
                    break;
                }
                self.connect(p, alpha, &mut sc);
            }
        };
        std::thread::scope(|s| {
            for _ in 1..work.threads {
                s.spawn(|| run(Scratch::default()));
            }
            run(sc);
        });
        !work.stopped()
    }
}

/// `points` ka graph. `None` = `work.stop` se roka gaya. `points` khaali na ho.
pub(super) fn build(
    points: &Aligned,
    params: &VamanaParams,
    kernels: &'static Kernels,
    work: &Work<'_>,
) -> Option<Graph> {
    let n = points.len();
    if n == 0 {
        return Some(Graph {
            r: params.r,
            links: Vec::new(),
            entry: 0,
        });
    }
    let slack = (params.r as f64 * SLACK) as usize;
    let b = Builder {
        points,
        kernels,
        params,
        lists: (0..n).map(|_| Mutex::new(Vec::new())).collect(),
        entry: medoid(points, kernels),
        slack,
    };
    // Random kram (Fisher-Yates): data aksar guchhon ke kram mein aata hai.
    let mut order: Vec<u32> = (0..n as u32).collect();
    let mut rng = Rng(params.seed);
    for i in (1..n).rev() {
        order.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    if params.two_pass && !b.pass(&order, 1.0, HEAD, work) {
        return None;
    }
    let head = if params.two_pass { 0 } else { HEAD };
    if !b.pass(&order, params.alpha, head, work) {
        return None;
    }
    // Slack mein lambi reh gayi lists `r` tak, aur sab lists paas wale pehle.
    let done = work.each(b.lists.chunks(TIDY).enumerate(), |(c, lists)| {
        let (mut cands, mut chosen) = (Vec::new(), Vec::new());
        for (i, list) in lists.iter().enumerate() {
            let p = (c * TIDY + i) as u32;
            let mut list = lock(list);
            cands.clear();
            cands.extend(list.iter().map(|&x| (b.dist(p, x), x)));
            if cands.len() > params.r {
                prune(
                    points,
                    kernels,
                    &mut cands,
                    params.alpha,
                    params.r,
                    &mut chosen,
                );
            } else {
                cands.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            }
            list.clear();
            list.extend(cands.iter().map(|c| c.1));
        }
    });
    if !done {
        return None;
    }
    let mut graph = Graph {
        r: params.r,
        links: vec![0; n * (params.r + 1)],
        entry: b.entry,
    };
    for (row, list) in graph.links.chunks_mut(params.r + 1).zip(b.lists) {
        let list = list.into_inner().unwrap_or_else(PoisonError::into_inner);
        row[0] = list.len() as u32;
        row[1..=list.len()].copy_from_slice(&list);
    }
    attach_lost(&mut graph, points, params, kernels);
    Some(graph)
}

// Prune ulte links kaat deta hai, isliye kuch nodes tak entry se raasta nahi bachta. Har aise node ko uske paas wale (pahunch
// mein) node se jodo jiske paas jagah ho.
fn attach_lost(graph: &mut Graph, points: &Aligned, params: &VamanaParams, kernels: &Kernels) {
    let mut seen = vec![false; graph.len()];
    let mut left = graph.len() - graph.mark(graph.entry, &mut seen);
    let mut sc = Scratch::default();
    for u in 0..graph.len() as u32 {
        if left == 0 {
            return;
        }
        if seen[u as usize] {
            continue;
        }
        let list = |n: u32, out: &mut Vec<u32>| out.extend_from_slice(graph.get(n));
        walk(
            points,
            kernels,
            points.get(u as usize),
            &[graph.entry],
            params.l,
            &list,
            &mut sc,
            &mut SearchStats::default(),
        );
        sc.expanded.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        // Sabki list bhari ho (bahut chhota `r`) to rehne do: aisa node bas search mein nahi milega, jawab galat nahi hota.
        if sc.expanded.iter().any(|&(_, v)| graph.push(v, u)) {
            left -= graph.mark(u, &mut seen);
        }
    }
}
