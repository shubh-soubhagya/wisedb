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
//! # Persist kya hota hai (Day 61)
//! Graph ki checkpoint file `<data dir>/ann/<index_id>.hnsw`, `last_applied_ts` ke saath (dekho [`upkeep`]). Restart
//! par file load hoti hai aur uske baad ke badlav isi log se lagte hain. File kharab / gayab / purane data ki ho to
//! graph storage ke vectors se poora banta hai.
//!
//! # Log ki safai
//! Graph mein lag chuki entries [`Indexer::trim_every`] ke baad delete hoti hain, par **checkpoint file ke ts se aage
//! ki kabhi nahi** ([`Slot::hold_ts`]): restart ko wahi chahiye. Trim usi transaction mein likh deta hai ki kis ts tak
//! ki entries gayi; file usse purani nikle to load use maanta hi nahi. Purane snapshot wale reader ko MVCC se delete
//! hui entries phir bhi dikhti hain.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wisedb_txn::{Txn, TxnManager};

use crate::ann::{ann_epoch, partition_value, rd, wr, AnnIndex, TUNE_K, TUNE_SAMPLES};
use crate::ann_file;
use crate::catalog::decode_schema;
use crate::datum::Datum;
use crate::engine::Plan;
use crate::error::{ModelError, Result};
use crate::hnsw::{tune_on, Hnsw, HnswParams, Lend};
use crate::ivf::IvfMetrics;
use crate::keys::{
    ann_log_prefix, catalog_prefix, meta_key, prefix_end, row_prefix, vector_prefix,
};
use crate::schema::{Metric, TableSchema, VectorColDef};
use crate::store::decode_row;
use crate::vamana::DiskAnnMetrics;
use crate::vector::decode_vector;

mod install;
mod retune;
mod upkeep;
pub use upkeep::CheckpointHook;

// Ek step mein zyada se zyada itni log entries (beech mein doosre index ko bhi mauka mile).
const APPLY_BATCH: usize = 256;

// Kaam D: itne inserts ka plan (mehnga graph search) alag threads par saath banta hai. Chhote graph par ek-ek karke:
// wahan saath wale aapas mein hi padosi hote.
const PLAN_WIDTH: usize = 8;
const PLAN_MIN_NODES: usize = 1_000;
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
    /// Kitni baar graph disk par likha gaya (checkpoint).
    pub checkpoints: u64,
    /// Kitne graphs checkpoint file se load hue (dobara banane ki jagah).
    pub loads: u64,
    /// Kitni checkpoint files kharab / bemel nikli (tab graph vectors se dobara bana).
    pub rejected_files: u64,
    /// Kitni baar deleted nodes hatane ke liye graph dobara bana (IVF: lists compact / split hui).
    pub cleanups: u64,
    /// Kitni baar quantization codec / IVF centroids dobara (ya pehli baar) train karne ke liye index dobara bana.
    pub retrains: u64,
}

/// Index log mein likha gaya vector, aur (partition column wale index mein) uski partition value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LogVector {
    pub(crate) vector: Vec<f32>,
    pub(crate) part: Vec<u8>, // partition column na ho to khaali
}

// Index log ki ek value: vector likha gaya ya hataya gaya. Partition value sirf partition column wale index mein (kind 2).
pub(crate) fn encode_log_value(vector: Option<&[f32]>, part: Option<&[u8]>) -> Vec<u8> {
    let Some(v) = vector else {
        return vec![0u8];
    };
    let mut out = match part {
        None => vec![1u8],
        Some(p) => {
            let mut out = vec![2u8];
            out.extend_from_slice(&(p.len() as u32).to_le_bytes());
            out.extend_from_slice(p);
            out
        }
    };
    out.extend_from_slice(&crate::vector::encode_vector(v));
    out
}

// Log value ko wapas: `None` = delete.
pub(crate) fn decode_log_value(bytes: &[u8], dim: usize) -> Result<Option<LogVector>> {
    let bad = || ModelError::Decode("index log value galat".into());
    let (part, vector) = match bytes.split_first() {
        Some((0, [])) => return Ok(None),
        Some((1, rest)) => (&[][..], rest),
        Some((2, rest)) => {
            let (len, rest) = rest.split_first_chunk::<4>().ok_or_else(bad)?;
            rest.split_at_checked(u32::from_le_bytes(*len) as usize)
                .ok_or_else(bad)?
        }
        _ => return Err(bad()),
    };
    Ok(Some(LogVector {
        vector: decode_vector(vector, dim)?,
        part: part.to_vec(),
    }))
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
    vc: OnceLock<VectorColDef>,
    pub(crate) graph: OnceLock<RwLock<AnnIndex>>,
    // Graph ki RAM ka aakhri andaaza: memory accounting ko graph lock na lena pade (Day 44).
    bytes: AtomicUsize,
    // Build, apply aur trim ek waqt mein ek.
    maint: Mutex<Maint>,
    backlog: Mutex<Backlog>,
    // Aakhri background `ef` tune (tests iska intezaar karte hain).
    tuner: Mutex<Option<JoinHandle<()>>>,
    // Chalte tunes ki ginti: tab tak graph badla nahi ja sakta (tune ke node numbers purane graph ke hain).
    tuning: AtomicUsize,
    // Disk wali checkpoint file (ya jo abhi likhi ja rahi hai) ka ts; `u64::MAX` = file nahi.
    file_ts: AtomicU64,
    // Cleanup wala naya graph is ts ke baad ka log padhega; `u64::MAX` = cleanup nahi chal raha.
    clean_ts: AtomicU64,
    // Pichhle checkpoint ke baad ke badlav.
    dirty: AtomicUsize,
    // Graph abhi load nahi hua: file ke baad log mein itne naye badlav jud chuke.
    waiting: AtomicUsize,
    // Checkpoint aur cleanup ek waqt mein ek. `maint` se PEHLE lo.
    upkeep: Mutex<upkeep::Upkeep>,
}

#[derive(Debug, Default)]
struct Maint {
    // Apply beech ts par ruka ho to agla step yahin se.
    resume: Option<Vec<u8>>,
    // Isse chhote ts wali entries delete ho chuki (is ts ki kuch bachi ho sakti hain).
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
            vc: OnceLock::new(),
            graph: OnceLock::new(),
            bytes: AtomicUsize::new(0),
            maint: Mutex::new(Maint::default()),
            backlog: Mutex::new(Backlog::default()),
            tuner: Mutex::new(None),
            tuning: AtomicUsize::new(0),
            file_ts: AtomicU64::new(u64::MAX),
            clean_ts: AtomicU64::new(u64::MAX),
            dirty: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
            upkeep: Mutex::new(upkeep::Upkeep::default()),
        }
    }

    // Is ts ke **baad** ki log entries trim nahi ho sakti: checkpoint file ya chalta cleanup unhe padhega.
    fn hold_ts(&self) -> u64 {
        self.file_ts
            .load(Ordering::Acquire)
            .min(self.clean_ts.load(Ordering::Acquire))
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
    none: Hnsw, // khaali; sirf IVF / disk index par, jinka tune yahan aata hi nahi
    owed: Mutex<Duration>,
}

impl Lend for Shared<'_> {
    fn lend<R>(&self, f: impl FnOnce(&Hnsw) -> R) -> R {
        let g = rd(self.graph);
        let at = Instant::now();
        let out = f(g.engine.hnsw().unwrap_or(&self.none));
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
// Quantized graph aur IVF ka tune yahan nahi: wo `retune.rs` mein, upkeep thread par.
fn retune_in_background(slot: &Arc<Slot>) {
    let Some(graph) = slot.graph.get() else {
        return;
    };
    if rd(graph).engine.tunes_in_upkeep() {
        return;
    }
    let Ok(none) = Hnsw::new(1, Metric::L2, HnswParams::default()) else {
        return;
    };
    let Some(target) = rd(graph).claim_retune() else {
        return;
    };
    let mine = Arc::clone(slot);
    slot.tuning.fetch_add(1, Ordering::AcqRel);
    let spawned = std::thread::Builder::new()
        .name("wisedb-ann-tune".into())
        .spawn(move || {
            // Kaise bhi nikle (panic samet) ginti utar jaaye.
            struct Done<'a>(&'a AtomicUsize);
            impl Drop for Done<'_> {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _done = Done(&mine.tuning);
            let Some(graph) = mine.graph.get() else {
                return;
            };
            let shared = Shared {
                graph,
                none,
                owed: Mutex::new(Duration::ZERO),
            };
            let ef = tune_on(&shared, target, TUNE_K, TUNE_SAMPLES, 1);
            rd(graph).set_tuned_ef(ef);
        });
    // Thread na bane to purana `ef` chalta rahe; agle doubling par phir koshish.
    if spawned.is_err() {
        slot.tuning.fetch_sub(1, Ordering::AcqRel);
    }
    *lock(&slot.tuner) = spawned.ok();
}

#[derive(Debug, Default)]
struct Signal {
    // Jin indexes par kaam hai (dohraav nahi).
    queue: VecDeque<u32>,
    busy: bool,
    paused: bool,
    stop: bool,
    // Checkpoint ya cleanup ka waqt ho sakta hai.
    upkeep: bool,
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
    wake: Condvar,        // indexer thread ke liye
    progress: Condvar,    // ruke hue commits / `wait_idle` ke liye
    tend: Condvar,        // dekhbhaal (checkpoint, cleanup) wale thread ke liye
    stopping: AtomicBool, // band ho rahe hain: lamba checkpoint / cleanup beech mein chhod do
    dir: PathBuf,         // checkpoint files ka folder
    policy: upkeep::Policy,
    pub(crate) max_delta: AtomicUsize,
    pub(crate) trim_every: AtomicUsize,
    /// Tedhi IVF lists ko retrain ki jagah split karo.
    pub(crate) local_split: AtomicBool,
    max_wait_us: AtomicU64,
    throttled: AtomicU64,
}

impl Indexer {
    /// Indexer aur uske threads (indexing, aur checkpoint/cleanup). Indexing thread na ban paye to bhi search sahi rehti hai (sab kuch delta se aata hai).
    pub(crate) fn start(
        manager: Arc<TxnManager>,
        params: HnswParams,
    ) -> (Arc<Self>, Vec<JoinHandle<()>>) {
        let dir = ann_file::dir_of(manager.engine().inner().dir());
        let me = Arc::new(Self {
            manager,
            params,
            indexes: RwLock::new(HashMap::new()),
            trim_gate: Mutex::new(()),
            signal: Mutex::new(Signal::default()),
            wake: Condvar::new(),
            progress: Condvar::new(),
            tend: Condvar::new(),
            stopping: AtomicBool::new(false),
            dir,
            policy: upkeep::Policy::default(),
            max_delta: AtomicUsize::new(DEFAULT_MAX_DELTA),
            trim_every: AtomicUsize::new(DEFAULT_TRIM_EVERY),
            local_split: AtomicBool::new(false),
            max_wait_us: AtomicU64::new(0),
            throttled: AtomicU64::new(0),
        });
        // Threads se pehle: indexer ko pata ho ki kis file ke liye log bacha kar rakhna hai.
        me.adopt_files();
        let (worker, tender) = (Arc::clone(&me), Arc::clone(&me));
        let threads = [
            std::thread::Builder::new()
                .name("wisedb-ann-indexer".into())
                .spawn(move || worker.run()),
            std::thread::Builder::new()
                .name("wisedb-ann-upkeep".into())
                .spawn(move || tender.run_upkeep()),
        ];
        (me, threads.into_iter().flatten().collect())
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

    /// Graph wala slot lo; graph na ho to checkpoint file se load karo, wo na ho to storage ke vectors se banao. Doosre
    /// indexes ki search is dauran nahi rukti.
    pub(crate) fn built(&self, vc: &VectorColDef) -> Result<Arc<Slot>> {
        let slot = self.slot(vc.index_id);
        if slot.graph.get().is_some() {
            return Ok(slot);
        }
        {
            let _maint = lock(&slot.maint);
            if slot.graph.get().is_none() {
                let ix = match self.load_file(vc)? {
                    Some(ix) => {
                        // File ke baad ke badlav indexer log se lagayega; tab tak search unhe delta se padhti hai.
                        slot.file_ts.store(ix.indexed_ts, Ordering::Release);
                        RwLock::new(ix)
                    }
                    None => {
                        // Koi file ab kaam ki nahi: uske liye log bachane ki zaroorat nahi.
                        slot.file_ts.store(u64::MAX, Ordering::Release);
                        let ix = self.build(vc, 0, all_cores(), &AtomicBool::new(false))?;
                        ix.retune_if_needed(all_cores(), &AtomicBool::new(false));
                        slot.dirty.store(ix.len(), Ordering::Relaxed);
                        let ix = RwLock::new(ix);
                        self.retune_from_storage(&ix, vc, false)?;
                        ix
                    }
                };
                // `maint` lock ke andar aur abhi khaali tha: set fail nahi ho sakta.
                let _ = slot.vc.set(*vc);
                slot.waiting.store(0, Ordering::Relaxed);
                slot.bytes.store(rd(&ix).memory_bytes(), Ordering::Relaxed);
                let _ = slot.graph.set(ix);
            }
        }
        self.enqueue(vc.index_id); // build ke dauran (ya file ke baad) aaye commits
        Ok(slot)
    }

    // Is column ke graph ke parameters: index ke apne settings (`M`) default se upar.
    fn params_for(&self, vc: &VectorColDef) -> HnswParams {
        let mut params = self.params;
        if let Some(m) = vc.hnsw.and_then(|h| h.m) {
            params.m = m;
            params.ef_construction = params.ef_construction.max(m);
        }
        params
    }

    // Storage ke abhi ke snapshot se poora graph. `expect` = lagbhag kitne vectors (pata na ho to 0). `stop` par `Err`
    // (sirf band hote waqt).
    fn build(
        &self,
        vc: &VectorColDef,
        expect: usize,
        threads: usize,
        stop: &AtomicBool,
    ) -> Result<AnnIndex> {
        let mut ix = AnnIndex::new(vc, self.params_for(vc))?;
        ix.engine.set_home(&self.dir, vc.index_id);
        ix.engine.reserve(expect);
        let snap = self.manager.begin();
        let ts = snap.read_ts().0;
        ix.epoch = ann_epoch(&snap)?;
        // Partition value vector ke saath nahi, row mein hai (row mein vector bhi hota hai): tab rows ka scan.
        let rows = match vc.partition() {
            Some(col) => Some((col, table_of(&snap, vc.index_id)?)),
            None => None,
        };
        let prefix = match &rows {
            Some((_, table)) => row_prefix(table.id),
            None => vector_prefix(vc.index_id),
        };
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        for item in snap.scan(&prefix, &end)? {
            if stop.load(Ordering::Relaxed) {
                return Err(stopped());
            }
            let (key, value) = item?;
            let pk = key[prefix.len()..].to_vec();
            // Seedha graph ke buffer mein: saare vectors ki alag list nahi banti.
            if let Some((col, table)) = &rows {
                let row = decode_row(&value, table.columns.len())?;
                if let (Some(Datum::Vector(v)), Some(part)) = (row.get(vc.col), row.get(*col)) {
                    ix.add(pk, v, &partition_value(part), ts)?;
                }
            } else {
                let v = decode_vector(&value, usize::from(vc.dim))?;
                ix.add(pk, &v, &[], ts)?;
            }
        }
        drop(snap); // graph jodne mein minutes lag sakte hain: tab tak MVCC GC na roko
        if ix.link(ts, threads, stop)? {
            Ok(ix)
        } else {
            Err(stopped())
        }
    }

    /// Graph aur uski file hata do (table hati, settings badli); agli search naya banayegi.
    pub(crate) fn remove(&self, id: u32) {
        // Gate ke andar: chalta checkpoint isi gate mein rename karta hai, to hatayi hui file wapas nahi aati.
        let _gate = lock(&self.trim_gate);
        wr(&self.indexes).remove(&id);
        self.delete_file(id);
    }

    /// Saare graphs aur unki files hata do.
    pub(crate) fn clear(&self) {
        let _gate = lock(&self.trim_gate);
        wr(&self.indexes).clear();
        for (id, _) in self.files() {
            self.delete_file(id);
        }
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

    /// Bane hue IVF index ke drift ke naap.
    pub(crate) fn ivf_metrics(&self, id: u32) -> Option<IvfMetrics> {
        let slot = rd(&self.indexes).get(&id).cloned()?;
        let g = rd(slot.graph.get()?);
        g.engine.ivf().map(|i| i.metrics())
    }

    /// Bane hue DiskANN index ki ginti.
    pub(crate) fn disk_ann_metrics(&self, id: u32) -> Option<DiskAnnMetrics> {
        let slot = rd(&self.indexes).get(&id).cloned()?;
        let g = rd(slot.graph.get()?);
        g.engine.disk().map(|d| d.metrics())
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
            if let Some(slot) = slot {
                if slot.graph.get().is_some() {
                    let mut b = lock(&slot.backlog);
                    b.queue.push_back((ts, n, Instant::now()));
                    b.total += n;
                } else {
                    slot.waiting.fetch_add(n, Ordering::Relaxed);
                }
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
            checkpoints: self.policy.checkpoints.load(Ordering::Relaxed),
            loads: self.policy.loads.load(Ordering::Relaxed),
            rejected_files: self.policy.rejected.load(Ordering::Relaxed),
            cleanups: self.policy.cleanups.load(Ordering::Relaxed),
            retrains: self.policy.retrains.load(Ordering::Relaxed),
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
        self.stopping.store(true, Ordering::Relaxed);
        lock(&self.signal).stop = true;
        self.tend.notify_all();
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
        let (Some(graph), Some(vc)) = (slot.graph.get(), slot.vc.get()) else {
            // Graph nahi: log ka koi kaam nahi (graph jab banega, storage ke vectors se banega), siwaay uske jo
            // checkpoint file ke baad ka hai.
            self.give_up_stale_file(id, &slot);
            let upto = self.manager.last_committed().0.min(slot.hold_ts());
            self.trim(id, &slot, &mut maint, upto.saturating_add(1), trim_every)?;
            return Ok(false);
        };
        let batch = self.apply_batch(graph, id, usize::from(vc.dim), &mut maint.resume)?;
        slot.bytes
            .store(rd(graph).memory_bytes(), Ordering::Relaxed); // naye nodes memory ginti mein
        slot.drain_backlog(batch.indexed);
        // Data do guna ho gaya ho to `ef` dobara, alag thread par.
        retune_in_background(&slot);
        slot.dirty.fetch_add(batch.count, Ordering::Relaxed);
        maint.untrimmed += batch.count;
        let below = batch.indexed.min(slot.hold_ts()).saturating_add(1);
        if maint.untrimmed >= trim_every && self.trim(id, &slot, &mut maint, below, 1)? {
            maint.untrimmed = 0;
        }
        drop(maint);
        self.poke_upkeep(&slot);
        Ok(batch.more)
    }

    // Log ki agli `APPLY_BATCH` entries `graph` mein lagao aur uska `indexed_ts` aage badhao. Is graph par likhne wala
    // ek hi hona chahiye (`maint` lock, ya graph abhi kisi ko dikha hi nahi).
    fn apply_batch(
        &self,
        graph: &RwLock<AnnIndex>,
        id: u32,
        dim: usize,
        resume: &mut Option<Vec<u8>>,
    ) -> Result<Applied> {
        let from = rd(graph).indexed_ts;
        let prefix = ann_log_prefix(id);
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        let txn = self.manager.begin();
        let upto = txn.read_ts().0;
        let start = resume.clone().unwrap_or_else(|| log_from(id, from + 1));
        let mut batch = Vec::new();
        for item in txn.scan(&start, &end)?.take(APPLY_BATCH) {
            batch.push(item?);
        }
        drop(txn);
        let width = all_cores().min(PLAN_WIDTH);
        let mut rest = &batch[..];
        while !rest.is_empty() {
            let big = rd(graph).engine.nodes() >= PLAN_MIN_NODES;
            let (chunk, later) = rest.split_at(if big { width.min(rest.len()) } else { 1 });
            rest = later;
            let mut changes = Vec::with_capacity(chunk.len());
            for (key, value) in chunk {
                let (ts, pk) = split_log_key(key, prefix.len())?;
                changes.push((ts, pk, decode_log_value(value, dim)?));
            }
            // Mehnga hissa read lock mein (searches saath chalti hain), write lock sirf links likhne tak.
            let plans = plan_all(&rd(graph), &changes)?;
            for ((ts, pk, change), plan) in changes.iter().zip(plans) {
                wr(graph).finish(pk, change.as_ref(), plan, *ts)?;
            }
        }
        let more = batch.len() == APPLY_BATCH;
        let indexed = match batch.last() {
            // Aakhri ts ki kuch entries bachi ho sakti hain: usse pehle tak hi "poora laga" maano.
            Some((key, _)) if more => {
                let (ts, _) = split_log_key(key, prefix.len())?;
                let mut next = key.to_vec();
                next.push(0);
                *resume = Some(next);
                ts.saturating_sub(1)
            }
            _ => {
                *resume = None;
                upto
            }
        };
        let mut g = wr(graph);
        g.indexed_ts = g.indexed_ts.max(indexed);
        Ok(Applied {
            count: batch.len(),
            more,
            indexed,
        })
    }

    // `below` se chhote ts wali entries delete (kam se kam `min` hon tab), ek baar mein `TRIM_BATCH` tak. `true` = kuch
    // delete hua.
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
        let Some(last) = keys.last() else {
            maint.trimmed_to = below; // yahan tak kuch bacha hi nahi: agli baar dobara scan mat karo
            return Ok(false);
        };
        if keys.len() < min {
            return Ok(false);
        }
        let last = split_log_key(last, prefix_len)?.0;
        for k in &keys {
            txn.delete(k)?;
        }
        // Usi commit mein likho ki `last` tak ka log gaya: isse purani checkpoint file phir kabhi maanya nahi.
        txn.put(&trim_mark_key(id), &last.to_be_bytes())?;
        txn.commit()?;
        // Batch bhari thi to `last` ts ki aur entries bachi ho sakti hain, isliye tab `+1` nahi.
        maint.trimmed_to = if keys.len() == TRIM_BATCH {
            last
        } else {
            below
        };
        Ok(true)
    }
}

// `apply_batch` ka nateeja.
struct Applied {
    count: usize,
    more: bool,
    // Is ts tak sab lag gaya.
    indexed: u64,
}

// Wo table jiska vector index `id` hai.
fn table_of(txn: &Txn, id: u32) -> Result<TableSchema> {
    let prefix = catalog_prefix();
    let end = prefix_end(&prefix).unwrap_or_default();
    for item in txn.scan(&prefix, &end)? {
        let schema = decode_schema(&item?.1)?;
        if schema.vector_cols.iter().any(|v| v.index_id == id) {
            return Ok(schema);
        }
    }
    Err(ModelError::NotFound(format!("vector index {id} ki table")))
}

// Har change ka plan, ek se zyada hon to har ek apne thread par. Kram wahi rehta hai.
fn plan_all(
    graph: &AnnIndex,
    changes: &[(u64, &[u8], Option<LogVector>)],
) -> Result<Vec<Option<Plan>>> {
    let mut ahead = 0;
    let jobs: Vec<_> = changes
        .iter()
        .map(|(ts, pk, change)| {
            let at = ahead;
            ahead += usize::from(change.is_some());
            move || graph.plan_ahead(pk, change.as_ref(), *ts, at)
        })
        .collect();
    if jobs.len() == 1 {
        return jobs.into_iter().map(|job| job()).collect();
    }
    std::thread::scope(|scope| {
        let running: Vec<_> = jobs.into_iter().map(|job| scope.spawn(job)).collect();
        running
            .into_iter()
            .map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    })
}

fn all_cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

// Band hote waqt beech mein chhoda gaya kaam.
fn stopped() -> ModelError {
    ann_file::bad("database band ho raha hai").into()
}

// Meta key: is index ke log ki kis ts tak ki entries delete ho chuki.
fn trim_mark_key(id: u32) -> Vec<u8> {
    let mut name = b"ann_trim/".to_vec();
    name.extend_from_slice(&id.to_be_bytes());
    meta_key(&name)
}

// Trim ka nishaan (kabhi trim nahi hua to 0).
pub(crate) fn trim_mark(txn: &Txn, id: u32) -> Result<u64> {
    match txn.get(&trim_mark_key(id))? {
        None => Ok(0),
        Some(b) => {
            let raw = b[..]
                .try_into()
                .map_err(|_| ModelError::Decode("trim mark 8 bytes ka nahi".into()))?;
            Ok(u64::from_be_bytes(raw))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::HnswSettings;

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
                ..HnswSettings::default()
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
        let counting = Counting(ix.engine.hnsw().unwrap(), AtomicUsize::new(0));
        let ef = tune_on(&counting, 0.9, TUNE_K, TUNE_SAMPLES, 1);
        assert_eq!(
            Some(ef),
            ix.engine.hnsw().unwrap().tune_ef(0.9, TUNE_K, TUNE_SAMPLES)
        );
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
