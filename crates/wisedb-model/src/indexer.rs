//! Background ANN indexer (Day 36): commit graph ko **nahi** chhoota, ek alag thread index log se graph banata hai.
//!
//! # Rasta
//! 1. `ModelTxn::commit` vector badlav ko data ke saath **usi atomic batch** mein index log mein likhta hai
//!    (`0xF1 ++ index_id ++ commit_ts ++ pk`). Commit ke baad koi fail hone wala kaam nahi.
//! 2. Indexer thread log ko `indexed_ts` se aage padh kar graph mein lagata hai. Graph ka write lock **har entry** ke
//!    liye alag liya aur chhoda jaata hai, isliye search zyada se zyada ek insert jitna rukti hai.
//! 3. Search graph ke nateejon ke saath `(indexed_ts, read_ts]` wali log entries ko brute force se jodti hai, isliye
//!    indexer peeche ho (ya ruka ho) to bhi committed vector turant dikhta hai.
//!
//! # Persist kya hota hai
//! `indexed_ts` disk par nahi likha jaata: graph sirf memory mein hai, aur restart par storage ke vectors se poora banta
//! hai (tab `indexed_ts` = us build ka snapshot ts). Graph checkpoint aane par ye badlega.
//!
//! # Log ki safai
//! Jo entries `indexed_ts` tak graph mein lag chuki hain unhe indexer [`Indexer::trim_every`] entries ke baad delete karta
//! hai. Purane snapshot wale reader ko MVCC se wo entries phir bhi dikhti hain.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wisedb_txn::TxnManager;

use crate::ann::{rd, wr, AnnIndex, TUNE_K, TUNE_SAMPLES};
use crate::error::{ModelError, Result};
use crate::hnsw::{tune_on, Hnsw, HnswParams, Lend};
use crate::keys::{ann_log_prefix, prefix_end, vector_prefix};
use crate::schema::VectorColDef;
use crate::vector::decode_vector;

// Ek step mein zyada se zyada itni log entries (beech mein doosre index ko bhi mauka mile).
const APPLY_BATCH: usize = 256;
// Ek trim transaction mein zyada se zyada itne delete.
const TRIM_BATCH: usize = 4096;
// Backpressure mein ek commit zyada se zyada itni der rukta hai (commit kabhi atakta nahi).
const MAX_THROTTLE: Duration = Duration::from_millis(200);

/// Default `max_delta`: isse zyada entries graph mein lagni baaki hon to naye vector commits dheere hote hain.
pub const DEFAULT_MAX_DELTA: usize = 1_000;
// Background tune itni der graph padh kar utni hi der sota hai, taaki indexer ko write lock milta rahe.
const TUNE_SLICE: Duration = Duration::from_millis(2);
// Default: itni lag chuki entries ke baad log trim.
const DEFAULT_TRIM_EVERY: usize = 1_024;

/// Indexer ki haalat ki tasveer (monitoring).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnnStats {
    /// Commit ho chuke par graph mein abhi na lage vector badlav (`ann_delta_size`).
    pub delta: usize,
    /// Sabse purana na laga badlav kitni der se intezaar mein hai, millisecond (`indexer_lag_ms`).
    pub lag_ms: u64,
    /// Kisi search ne graph ke read lock ke liye sabse zyada kitna intezaar kiya, microsecond.
    pub max_search_wait_us: u64,
    /// Kitne commits backpressure ki wajah se ruke.
    pub throttled: u64,
}

// Index log ki ek value: vector likha gaya ya hataya gaya.
pub(crate) fn encode_log_value(vector: Option<&[f32]>) -> Vec<u8> {
    match vector {
        Some(v) => {
            let mut out = vec![1u8];
            out.extend_from_slice(&crate::vector::encode_vector(v));
            out
        }
        None => vec![0u8],
    }
}

// Log value ko wapas: `None` = delete.
pub(crate) fn decode_log_value(bytes: &[u8], dim: usize) -> Result<Option<Vec<f32>>> {
    match bytes.split_first() {
        Some((0, [])) => Ok(None),
        Some((1, rest)) => Ok(Some(decode_vector(rest, dim)?)),
        _ => Err(ModelError::Decode("index log value galat".into())),
    }
}

// Log key (`prefix ++ ts ++ pk`) se (ts, pk).
pub(crate) fn split_log_key(key: &[u8], prefix_len: usize) -> Result<(u64, &[u8])> {
    let bad = || ModelError::Decode("index log key chhoti hai".into());
    let rest = key.get(prefix_len..).ok_or_else(bad)?;
    if rest.len() < 8 {
        return Err(bad());
    }
    let (ts, pk) = rest.split_at(8);
    Ok((u64::from_be_bytes(ts.try_into().map_err(|_| bad())?), pk))
}

// `prefix ++ ts`: log mein is ts se shuru hone wali jagah.
pub(crate) fn log_from(index_id: u32, ts: u64) -> Vec<u8> {
    let mut k = ann_log_prefix(index_id);
    k.extend_from_slice(&ts.to_be_bytes());
    k
}

// Poisoned mutex se na ghabrao: andar ka data har step par consistent rehta hai.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ek vector column ki jagah: graph (ban chuka ho to) aur uska hisaab.
#[derive(Debug)]
pub(crate) struct Slot {
    dim: OnceLock<usize>,
    pub(crate) graph: OnceLock<RwLock<AnnIndex>>,
    // Graph ki RAM ka aakhri andaaza: memory accounting ko graph lock na lena pade (Day 44).
    bytes: AtomicUsize,
    // Build, apply aur trim ek waqt mein ek.
    maint: Mutex<Maint>,
    backlog: Mutex<Backlog>,
    // Aakhri background `ef` tune (tests iska intezaar karte hain).
    tuner: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Debug, Default)]
struct Maint {
    // Apply beech ts par ruka ho to agla step yahin se.
    resume: Option<Vec<u8>>,
    // Isse chhote ts wali entries delete ho chuki.
    trimmed_to: u64,
    // Pichhle trim ke baad kitni entries lagi.
    untrimmed: usize,
}

// Commit ho chuke, graph mein na lage badlav: (commit_ts, ginti, kab).
#[derive(Debug, Default)]
struct Backlog {
    queue: VecDeque<(u64, usize, Instant)>,
    total: usize,
}

impl Slot {
    fn new() -> Self {
        Self {
            dim: OnceLock::new(),
            graph: OnceLock::new(),
            bytes: AtomicUsize::new(0),
            maint: Mutex::new(Maint::default()),
            backlog: Mutex::new(Backlog::default()),
            tuner: Mutex::new(None),
        }
    }

    // `upto` tak ke badlav graph mein lag gaye. Commits ka kram backlog mein thoda aage-peeche ho sakta hai.
    fn drain_backlog(&self, upto: u64) {
        let mut b = lock(&self.backlog);
        let mut left = 0;
        b.queue.retain(|&(ts, n, _)| {
            if ts > upto {
                left += n;
            }
            ts > upto
        });
        b.total = left;
    }
}

// Background tune ko graph read lock par udhaar; `owed` = pichhli neend ke baad kitni der lock pakda.
struct Shared<'a> {
    graph: &'a RwLock<AnnIndex>,
    owed: Mutex<Duration>,
}

impl Lend for Shared<'_> {
    fn lend<R>(&self, f: impl FnOnce(&Hnsw) -> R) -> R {
        let g = rd(self.graph);
        let at = Instant::now();
        let out = f(&g.hnsw);
        drop(g);
        let mut owed = lock(&self.owed);
        *owed += at.elapsed();
        if *owed >= TUNE_SLICE {
            std::thread::sleep(std::mem::take(&mut *owed));
        }
        out
    }
}

// Tune ka waqt ho to alag thread par chalao: bade index par seconds lagte hain, tab tak indexing nahi rukni chahiye.
// Thread sirf `slot` pakadta hai (storage nahi); `ModelDb` band ho jaye to bhi apna kaam khatam karke nikal jaata hai.
fn retune_in_background(slot: &Arc<Slot>) {
    let Some(target) = slot.graph.get().and_then(|g| rd(g).claim_retune()) else {
        return;
    };
    let mine = Arc::clone(slot);
    let spawned = std::thread::Builder::new()
        .name("wisedb-ann-tune".into())
        .spawn(move || {
            let Some(graph) = mine.graph.get() else {
                return;
            };
            let shared = Shared {
                graph,
                owed: Mutex::new(Duration::ZERO),
            };
            let ef = tune_on(&shared, target, TUNE_K, TUNE_SAMPLES, 1);
            rd(graph).set_tuned_ef(ef);
        });
    // Thread na bane to purana `ef` chalta rahe; agle doubling par phir koshish.
    *lock(&slot.tuner) = spawned.ok();
}

#[derive(Debug, Default)]
struct Signal {
    // Jin indexes par kaam hai (dohraav nahi).
    queue: VecDeque<u32>,
    busy: bool,
    paused: bool,
    stop: bool,
}

/// Graphs ka registry aur unhe banane/taaza rakhne wala kaam. `ModelDb` aur indexer thread dono isse share karte hain.
#[derive(Debug)]
pub(crate) struct Indexer {
    manager: Arc<TxnManager>,
    params: HnswParams,
    indexes: RwLock<HashMap<u32, Arc<Slot>>>, // vector index_id -> slot
    // Trim aur slot hatana ek saath nahi: hataye hue graph ka trim naye graph ki entries na mita de.
    trim_gate: Mutex<()>,
    signal: Mutex<Signal>,
    wake: Condvar,     // indexer thread ke liye
    progress: Condvar, // ruke hue commits / `wait_idle` ke liye
    pub(crate) max_delta: AtomicUsize,
    pub(crate) trim_every: AtomicUsize,
    max_wait_us: AtomicU64,
    throttled: AtomicU64,
}

impl Indexer {
    /// Indexer aur uska thread. Thread na ban paye to bhi search sahi rehti hai (sab kuch delta se aata hai).
    pub(crate) fn start(
        manager: Arc<TxnManager>,
        params: HnswParams,
    ) -> (Arc<Self>, Option<JoinHandle<()>>) {
        let me = Arc::new(Self {
            manager,
            params,
            indexes: RwLock::new(HashMap::new()),
            trim_gate: Mutex::new(()),
            signal: Mutex::new(Signal::default()),
            wake: Condvar::new(),
            progress: Condvar::new(),
            max_delta: AtomicUsize::new(DEFAULT_MAX_DELTA),
            trim_every: AtomicUsize::new(DEFAULT_TRIM_EVERY),
            max_wait_us: AtomicU64::new(0),
            throttled: AtomicU64::new(0),
        });
        let worker = Arc::clone(&me);
        let thread = std::thread::Builder::new()
            .name("wisedb-ann-indexer".into())
            .spawn(move || worker.run())
            .ok();
        (me, thread)
    }

    pub(crate) fn manager(&self) -> &Arc<TxnManager> {
        &self.manager
    }

    fn slot(&self, id: u32) -> Arc<Slot> {
        if let Some(s) = rd(&self.indexes).get(&id) {
            return Arc::clone(s);
        }
        Arc::clone(
            wr(&self.indexes)
                .entry(id)
                .or_insert_with(|| Arc::new(Slot::new())),
        )
    }

    fn registered(&self, id: u32, slot: &Arc<Slot>) -> bool {
        rd(&self.indexes)
            .get(&id)
            .is_some_and(|s| Arc::ptr_eq(s, slot))
    }

    /// Graph wala slot lo; graph na ho to storage ke vectors se banao. Doosre indexes ki search is dauran nahi rukti.
    pub(crate) fn built(&self, vc: &VectorColDef) -> Result<Arc<Slot>> {
        let slot = self.slot(vc.index_id);
        if slot.graph.get().is_some() {
            return Ok(slot);
        }
        {
            let _maint = lock(&slot.maint);
            if slot.graph.get().is_none() {
                let ix = self.build(vc)?;
                // `maint` lock ke andar aur abhi khaali tha: set fail nahi ho sakta.
                let _ = slot.dim.set(usize::from(vc.dim));
                slot.bytes.store(ix.memory_bytes(), Ordering::Relaxed);
                let _ = slot.graph.set(RwLock::new(ix));
            }
        }
        self.enqueue(vc.index_id); // build ke dauran aaye commits
        Ok(slot)
    }

    fn build(&self, vc: &VectorColDef) -> Result<AnnIndex> {
        let snap = self.manager.begin();
        let ts = snap.read_ts().0;
        let prefix = vector_prefix(vc.index_id);
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        // Index ke apne settings (`M`) default se upar.
        let mut params = self.params;
        if let Some(m) = vc.hnsw.and_then(|h| h.m) {
            params.m = m;
            params.ef_construction = params.ef_construction.max(m);
        }
        let mut ix = AnnIndex::new(vc, params)?;
        let mut rows = Vec::new();
        for item in snap.scan(&prefix, &end)? {
            let (key, value) = item?;
            let v = decode_vector(&value, usize::from(vc.dim))?;
            rows.push((key[prefix.len()..].to_vec(), v));
        }
        ix.load(rows, ts)?;
        Ok(ix)
    }

    /// Graph hata do (`enable_ann` ya restore ke baad); agli search naya banayegi.
    pub(crate) fn remove(&self, id: u32) {
        let _gate = lock(&self.trim_gate);
        wr(&self.indexes).remove(&id);
    }

    /// Saare graphs hata do.
    pub(crate) fn clear(&self) {
        let _gate = lock(&self.trim_gate);
        wr(&self.indexes).clear();
    }

    // Is index ka chalta background tune poora hone tak ruko.
    pub(crate) fn join_tuner(&self, id: u32) {
        let slot = rd(&self.indexes).get(&id).cloned();
        if let Some(t) = slot.and_then(|s| lock(&s.tuner).take()) {
            let _ = t.join(); // panic hua ho to `ef` purana hi
        }
    }

    /// Graph bana hua ho to live vectors ki ginti.
    pub(crate) fn len(&self, id: u32) -> Option<usize> {
        let slot = rd(&self.indexes).get(&id).cloned()?;
        slot.graph.get().map(|g| rd(g).len())
    }

    // Saare graphs ke bytes ka jod (drop hue index ka slot map se nikal chuka hota hai).
    pub(crate) fn memory_bytes(&self) -> usize {
        rd(&self.indexes)
            .values()
            .map(|s| s.bytes.load(Ordering::Relaxed))
            .sum()
    }

    pub(crate) fn note_search_wait(&self, waited: Duration) {
        let us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
        self.max_wait_us.fetch_max(us, Ordering::Relaxed);
    }

    fn enqueue(&self, id: u32) {
        let mut s = lock(&self.signal);
        if !s.queue.contains(&id) {
            s.queue.push_back(id);
        }
        drop(s);
        self.wake.notify_one();
    }

    /// Commit ho chuka: hisaab rakho aur indexer ko jagao. Kabhi fail nahi hota.
    pub(crate) fn committed(&self, ts: u64, counts: &BTreeMap<u32, usize>) {
        for (&id, &n) in counts {
            let slot = rd(&self.indexes).get(&id).cloned();
            if let Some(slot) = slot.filter(|s| s.graph.get().is_some()) {
                let mut b = lock(&slot.backlog);
                b.queue.push_back((ts, n, Instant::now()));
                b.total += n;
            }
            self.enqueue(id);
        }
    }

    /// Backpressure: jin indexes mein ye commit likhne wala hai unka backlog `max_delta` se upar ho to thoda ruko.
    pub(crate) fn throttle(&self, counts: &BTreeMap<u32, usize>) {
        let max = self.max_delta.load(Ordering::Relaxed);
        let over = || {
            counts.keys().any(|id| {
                rd(&self.indexes)
                    .get(id)
                    .is_some_and(|s| lock(&s.backlog).total > max)
            })
        };
        if !over() {
            return;
        }
        self.throttled.fetch_add(1, Ordering::Relaxed);
        let deadline = Instant::now() + MAX_THROTTLE;
        let mut s = lock(&self.signal);
        // Ruka hua ya band indexer kabhi aage nahi badhega: tab intezaar bekaar.
        while !s.paused && !s.stop && over() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            s = self
                .progress
                .wait_timeout(s, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    pub(crate) fn stats(&self) -> AnnStats {
        let mut out = AnnStats {
            max_search_wait_us: self.max_wait_us.load(Ordering::Relaxed),
            throttled: self.throttled.load(Ordering::Relaxed),
            ..AnnStats::default()
        };
        let now = Instant::now();
        for slot in rd(&self.indexes).values() {
            let b = lock(&slot.backlog);
            out.delta += b.total;
            if let Some(&(_, _, at)) = b.queue.front() {
                let ms = u64::try_from(now.duration_since(at).as_millis()).unwrap_or(u64::MAX);
                out.lag_ms = out.lag_ms.max(ms);
            }
        }
        out
    }

    /// Indexer ko roko / chalao. Rokne par chalta hua step poora hone ke baad hi lautta hai.
    pub(crate) fn set_paused(&self, paused: bool) {
        let mut s = lock(&self.signal);
        s.paused = paused;
        self.wake.notify_all();
        self.progress.notify_all();
        while paused && s.busy {
            s = self
                .progress
                .wait(s)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Jab tak queue ka saara kaam na ho jaye (ya indexer ruka/band ho) tab tak ruko.
    pub(crate) fn wait_idle(&self) {
        let mut s = lock(&self.signal);
        while !s.paused && !s.stop && (s.busy || !s.queue.is_empty()) {
            s = self
                .progress
                .wait(s)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn shutdown(&self) {
        lock(&self.signal).stop = true;
        self.wake.notify_all();
        self.progress.notify_all();
    }

    // Thread ka loop.
    fn run(&self) {
        loop {
            let id = {
                let mut s = lock(&self.signal);
                loop {
                    if s.stop {
                        return;
                    }
                    if !s.paused {
                        if let Some(id) = s.queue.pop_front() {
                            s.busy = true;
                            break id;
                        }
                    }
                    s = self.wake.wait(s).unwrap_or_else(PoisonError::into_inner);
                }
            };
            // Error par dobara queue nahi: agla commit phir jagayega, aur search delta se sahi rehti hai.
            let more = self.step(id).unwrap_or(false);
            let mut s = lock(&self.signal);
            s.busy = false;
            if more && !s.queue.contains(&id) {
                s.queue.push_back(id);
            }
            drop(s);
            self.progress.notify_all();
        }
    }

    // Ek index par ek batch. `true` = aur kaam baaki.
    fn step(&self, id: u32) -> Result<bool> {
        let slot = self.slot(id);
        let mut maint = lock(&slot.maint);
        let trim_every = self.trim_every.load(Ordering::Relaxed).max(1);
        let (Some(graph), Some(&dim)) = (slot.graph.get(), slot.dim.get()) else {
            // Graph nahi: log ka koi kaam nahi (graph jab banega, storage ke vectors se banega).
            let upto = self.manager.last_committed().0;
            self.trim(id, &slot, &mut maint, upto + 1, trim_every)?;
            return Ok(false);
        };
        let from = rd(graph).indexed_ts;
        let prefix = ann_log_prefix(id);
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        let txn = self.manager.begin();
        let upto = txn.read_ts().0;
        let start = maint
            .resume
            .clone()
            .unwrap_or_else(|| log_from(id, from + 1));
        let mut batch = Vec::new();
        for item in txn.scan(&start, &end)?.take(APPLY_BATCH) {
            batch.push(item?);
        }
        drop(txn);
        for (key, value) in &batch {
            let (ts, pk) = split_log_key(key, prefix.len())?;
            let vector = decode_log_value(value, dim)?;
            // Har entry ka apna lock: beech mein searches chal sakti hain.
            wr(graph).apply(pk, vector.as_deref(), ts)?;
        }
        let more = batch.len() == APPLY_BATCH;
        let indexed = match batch.last() {
            // Aakhri ts ki kuch entries bachi ho sakti hain: usse pehle tak hi "poora laga" maano.
            Some((key, _)) if more => {
                let (ts, _) = split_log_key(key, prefix.len())?;
                let mut next = key.to_vec();
                next.push(0);
                maint.resume = Some(next);
                ts.saturating_sub(1)
            }
            _ => {
                maint.resume = None;
                upto
            }
        };
        {
            let mut g = wr(graph);
            g.indexed_ts = g.indexed_ts.max(indexed);
            // Is batch ke naye nodes memory ginti mein.
            slot.bytes.store(g.memory_bytes(), Ordering::Relaxed);
        }
        slot.drain_backlog(indexed);
        // Data do guna ho gaya ho to `ef` dobara, alag thread par.
        retune_in_background(&slot);
        maint.untrimmed += batch.len();
        if maint.untrimmed >= trim_every && self.trim(id, &slot, &mut maint, indexed + 1, 1)? {
            maint.untrimmed = 0;
        }
        Ok(more)
    }

    // `below` se chhote ts wali entries delete (kam se kam `min` hon tab). `true` = kuch delete hua.
    fn trim(
        &self,
        id: u32,
        slot: &Arc<Slot>,
        maint: &mut Maint,
        below: u64,
        min: usize,
    ) -> Result<bool> {
        let _gate = lock(&self.trim_gate);
        if !self.registered(id, slot) || below <= maint.trimmed_to {
            return Ok(false);
        }
        let prefix_len = ann_log_prefix(id).len();
        let mut txn = self.manager.begin();
        let mut keys = Vec::new();
        for item in txn
            .scan(&log_from(id, maint.trimmed_to), &log_from(id, below))?
            .take(TRIM_BATCH)
        {
            keys.push(item?.0);
        }
        if keys.len() < min {
            return Ok(false);
        }
        for k in &keys {
            txn.delete(k)?;
        }
        txn.commit()?;
        if let Some(last) = keys.last() {
            // Isi ts ki aur entries bachi ho sakti hain, isliye `+1` nahi.
            maint.trimmed_to = split_log_key(last, prefix_len)?.0;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{HnswSettings, Metric};

    // Kitni baar graph udhaar liya gaya.
    struct Counting<'a>(&'a Hnsw, AtomicUsize);

    impl Lend for Counting<'_> {
        fn lend<R>(&self, f: impl FnOnce(&Hnsw) -> R) -> R {
            self.1.fetch_add(1, Ordering::Relaxed);
            f(self.0)
        }
    }

    fn graph(rows: u32) -> AnnIndex {
        let col = VectorColDef {
            col: 0,
            dim: 2,
            metric: Metric::L2,
            index_id: 1,
            hnsw: Some(HnswSettings {
                m: None,
                ef: None,
                recall: Some(90),
            }),
        };
        let mut ix = AnnIndex::new(&col, HnswParams::default()).unwrap();
        for i in 0..rows {
            let v = [(i * 7919 % 10_007) as f32, (i * 104_729 % 10_009) as f32];
            ix.apply(&i.to_be_bytes(), Some(&v), 1).unwrap();
        }
        ix
    }

    // Tune poora ek hi udhaar mein nahi: beech-beech mein writer lock le sake. Jawab seedhe tune jaisa.
    #[test]
    fn tune_borrows_the_graph_in_small_pieces() {
        let ix = graph(5_000);
        let counting = Counting(&ix.hnsw, AtomicUsize::new(0));
        let ef = tune_on(&counting, 0.9, TUNE_K, TUNE_SAMPLES, 1);
        assert_eq!(ef, ix.hnsw.tune_ef(0.9, TUNE_K, TUNE_SAMPLES));
        // Har sample: ground truth ke 3 chunk + ids + kam se kam ek search.
        assert!(counting.1.load(Ordering::Relaxed) >= 5 * TUNE_SAMPLES);
    }

    // Retune indexer se alag thread par chalta hai aur ek hi baar shuru hota hai.
    #[test]
    fn retune_runs_on_its_own_thread() {
        let slot = Arc::new(Slot::new());
        slot.graph.set(RwLock::new(graph(3_000))).unwrap();
        retune_in_background(&slot);
        let thread = lock(&slot.tuner).take().expect("tune thread");
        assert_ne!(thread.thread().id(), std::thread::current().id());
        thread.join().unwrap();
        let ix = rd(slot.graph.get().unwrap());
        assert!(ix.tuned_ef().is_some());
        drop(ix);
        retune_in_background(&slot); // data do guna nahi hua
        assert!(lock(&slot.tuner).is_none());
    }
}
