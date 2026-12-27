//! HNSW ko storage aur transactions se jodna: `ModelDb` (shared) aur `ModelTxn` (ek transaction).
//!
//! **Source of truth = storage.** Vectors storage (`06 index_id enc(pk)` keys) mein hain; HNSW graph sirf ek memory
//! mein rakha cache hai jo kabhi bhi vectors se dobara ban sakta hai (crash/restart par yahi hota hai).
//!
//! Graph kab badalta hai? `ModelTxn` apne vector changes `pending` mein jama karta hai; commit unhe data ke saath **usi
//! atomic batch** mein index log mein likhta hai (rollback par kuch nahi). Graph ko background indexer log se banata hai
//! (dekho `indexer.rs`); commit graph ko chhoota hi nahi. Har pk par "aakhri lagaya hua commit_ts" yaad rehta hai:
//! purana op naye ko nahi kuchal sakta.
//!
//! Search ek **snapshot par sahi** rehta hai: graph aur abhi-tak-na-lagi log entries se candidates aate hain, phir har candidate ka vector transaction ke
//! snapshot se dobara padha jaata hai (apni likhi hui samet) aur distance wahin se nikalta hai. Isse:
//! - snapshot ke baad insert hue vectors nahi dikhte, apni uncommitted inserts dikhti hain;
//! - badla hua vector ho to sahi (snapshot wala) distance milta hai.
//!
//! Seema (jaan-boojhkar): snapshot ke **baad delete/update** hui row graph se nikal chuki ho to is purane snapshot ko
//! wo nahi milegi (recall thoda kam; exact `vector_search` hamesha poora hai).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;
use std::sync::atomic::Ordering;
use wisedb_storage::Ts;
use wisedb_txn::{CommitHandle, Txn, TxnManager};

use crate::ann_search::IvfQuery;
use crate::catalog::{decode_schema, Catalog};
use crate::datum::Datum;
use crate::encoding::{decode_key, encode_datum, encode_key};
use crate::engine::{Engine, Plan};
use crate::error::{ModelError, Result};
use crate::family::TableFamilySpec;
use crate::hnsw::{Hnsw, HnswParams};
use crate::indexer::{
    decode_log_value, encode_log_value, log_from, split_log_key, AnnStats, Indexer, LogVector, Slot,
};
use crate::inverted::Probe;
use crate::ivf::{tune_on, Ivf, IvfMetrics};
use crate::json_path::JsonPath;
use crate::keys::stats_key;
use crate::keys::{
    ann_log_prefix, catalog_prefix, compaction_prefix, kind, kv_key, meta_key, prefix_end,
    vector_prefix, DATA_END,
};
use crate::merge::{MergeKind, RowMerge};
use crate::quant::{Codec, Work};
use crate::range::KeyRange;
use crate::schema::{
    ConflictMode, DataModel, HnswSettings, Quantization, TableSchema, VectorColDef,
};
use crate::stats::CatalogCache;
use crate::store::{Keyed, ModelStore, VectorHit, WideRow};
use crate::vector::{decode_vector, distance};
use crate::Durability;
use wisedb_storage::CompactionStrategy;

// Lock poisoning se na ghabrao: andar ka data har step par consistent chhoda jaata hai.
pub(crate) fn rd<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}
pub(crate) fn wr<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

// Ek pk ka haal graph mein: kaunsa node (None = deleted) aur kis commit_ts se.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub(crate) node: Option<u64>,
    pub(crate) ts: u64,
}

/// Ek vector column ka index (HNSW graph ya IVF lists) + pk <-> node id ka naksha.
#[derive(Debug)]
pub struct AnnIndex {
    pub(crate) engine: Engine,
    pub(crate) pks: HashMap<Vec<u8>, Entry>, // encoded pk -> haal
    pub(crate) rev: HashMap<u64, Vec<u8>>,   // node id -> encoded pk
    pub(crate) next_node: u64,
    /// Partition column wala index: value ([`partition_value`]) -> graph ka group. Khaali ho chuka group bhi rehta hai.
    pub(crate) parts: HashMap<Vec<u8>, u32>,
    /// Poore data ka "janam number" (restore par badalta hai): checkpoint file kisi purane data ki to nahi?
    pub(crate) epoch: u64,
    /// Is ts tak ke saare commits graph mein hain; isse aage wale search index log se uthati hai.
    pub(crate) indexed_ts: u64,
    /// Graph ke aakhri asli badlav ka ts. Isse purane snapshot ko dikhne wali rows graph se hat chuki ho sakti hain.
    /// (`indexed_ts` bina kisi vector ke badle bhi badhta hai, aur batch ke beech mein peeche rehta hai.)
    pub(crate) changed_ts: u64,
    /// Aakhri badlav `(ts, pk)`, sirf IVF mein (dekho [`Self::changed_after`]); `recent_from` tak ke bhoole ja chuke.
    pub(crate) recent: VecDeque<(u64, Vec<u8>)>,
    pub(crate) recent_from: u64,
    target: Option<f64>, // recall target (0..=1); `None` = auto-tune band
    /// Schema mein maangi gayi quantization (graph mein sach mein hai ya nahi: `engine.is_quantized()`).
    pub(crate) quantization: Quantization,
    pub(crate) tuned_ef: AtomicUsize, // chuna hua `ef` / `nprobe` (0 = abhi nahi). Atomic: tune read lock mein chalta hai.
    pub(crate) tuned_rows: AtomicUsize, // tune ke waqt kitne live vectors the
}

// Auto-tune: recall@10 par, itni sample queries se.
pub(crate) const TUNE_K: usize = 10;
pub(crate) const TUNE_SAMPLES: usize = 200;
// Itne se bade bulk build par saare cores; chhote par ek thread (graph har baar same).
const PARALLEL_FROM: usize = 10_000;
// Itne vectors se kam par codec train nahi hota: graph f32 par hi rehta hai (memory waise bhi thodi).
const QUANTIZE_FROM: usize = 1_000;

impl AnnIndex {
    pub(crate) fn new(vc: &VectorColDef, params: HnswParams) -> Result<Self> {
        Ok(Self {
            engine: Engine::new(vc, params)?,
            parts: HashMap::new(),
            pks: HashMap::new(),
            rev: HashMap::new(),
            next_node: 0,
            epoch: 0,
            indexed_ts: 0,
            changed_ts: 0,
            recent: VecDeque::new(),
            recent_from: 0,
            target: vc.hnsw.and_then(|h| h.recall).map(|p| f64::from(p) / 100.0),
            quantization: vc.hnsw.map_or(Quantization::None, |h| h.quantization),
            tuned_ef: AtomicUsize::new(0),
            tuned_rows: AtomicUsize::new(0),
        })
    }

    /// Bulk load ka pehla hissa: ek vector jodo, graph mein link abhi nahi ([`Self::link`] baad mein). Vector seedha
    /// graph ke buffer mein jaata hai, isliye load ke dauran vectors ki doosri copy RAM mein nahi rehti.
    /// `part` = partition value (partition column na ho to khaali).
    pub(crate) fn add(&mut self, pk: Vec<u8>, vector: &[f32], part: &[u8], ts: u64) -> Result<()> {
        let node = self.next_node;
        let group = self.group_for(part);
        self.engine.push_unlinked(node, vector, group)?;
        self.keep_group(part, group);
        self.next_node += 1;
        self.rev.insert(node, pk.clone());
        self.pks.insert(
            pk,
            Entry {
                node: Some(node),
                ts,
            },
        );
        Ok(())
    }

    /// Bulk load ka doosra hissa: jode hue saare vectors ka graph banao (bade sets par `threads` threads). `ts` = load ka
    /// snapshot. `stop` par `false`: tab ye index adhoora hai, phenk do.
    ///
    /// Quantization maangi ho to links poore f32 par bante hain, phir vectors codes mein badal jaate hain.
    pub(crate) fn link(&mut self, ts: u64, threads: usize, stop: &AtomicBool) -> Result<bool> {
        let linkers = if self.engine.len() >= PARALLEL_FROM {
            threads
        } else {
            1
        };
        self.indexed_ts = ts;
        self.changed_ts = ts;
        self.recent_from = ts;
        if !self.engine.link(linkers, stop) {
            return Ok(false);
        }
        let codec = Codec::new(self.quantization, self.engine.dim());
        match (&mut self.engine, codec) {
            (Engine::Hnsw(h), Some(codec)) if h.len() >= QUANTIZE_FROM => {
                h.quantize_with(codec, &Work { threads, stop })
            }
            _ => Ok(true),
        }
    }

    /// Codec (ya IVF ke centroids) train karne ke liye index storage se dobara banna chahiye: ya ab tak train hua hi
    /// nahi aur vectors kaafi ho gaye, ya naya data purane se bahut alag hai.
    pub(crate) fn needs_retrain(&self) -> bool {
        match &self.engine {
            Engine::Ivf(i) => i.needs_retrain(),
            Engine::Hnsw(h) if h.is_quantized() => h.needs_retrain(),
            Engine::Hnsw(h) => !self.quantization.is_none() && h.len() >= QUANTIZE_FROM,
        }
    }

    /// `k` nateejon ke liye `ef` wali beam se kitne candidates maange jaayein (baad mein asli vectors se rerank).
    pub(crate) fn candidates(&self, k: usize, ef: usize) -> usize {
        if self.engine.is_quantized() {
            self.quantization.candidates(k, ef)
        } else {
            k
        }
    }

    #[cfg(test)]
    fn load(&mut self, rows: Vec<(Vec<u8>, Vec<f32>)>, ts: u64) -> Result<()> {
        for (pk, v) in rows {
            self.add(pk, &v, &[], ts)?;
        }
        assert!(self.link(ts, 4, &AtomicBool::new(false))?);
        self.retune_if_needed(4, &AtomicBool::new(false));
        Ok(())
    }

    // Tune ka waqt aa gaya (target hai, aur data pichhli tuning se do guna ya tune hua hi nahi) to target lautao aur
    // abhi ki ginti darj kar lo, taaki wahi tune dobara shuru na ho.
    pub(crate) fn claim_retune(&self) -> Option<f64> {
        let target = self.target.filter(|_| self.retune_due())?;
        self.tuned_rows.store(self.engine.len(), Ordering::Relaxed);
        Some(target)
    }

    /// Tune ka waqt aa gaya?
    pub(crate) fn retune_due(&self) -> bool {
        let rows = self.engine.len();
        let last = self.tuned_rows.load(Ordering::Relaxed);
        self.target.is_some() && rows > 0 && (last == 0 || rows >= last.saturating_mul(2))
    }

    pub(crate) fn set_tuned_ef(&self, ef: usize) {
        self.tuned_ef.store(ef, Ordering::Relaxed);
    }

    // Isi thread par tune (index abhi kisi ko dikha hi nahi). Baad ke tune indexer background mein karta hai, aur
    // quantized graph ka tune storage ke vectors se (`indexer/retune.rs`). `threads`, `stop` sirf IVF ke liye.
    pub(crate) fn retune_if_needed(&self, threads: usize, stop: &AtomicBool) {
        if self.engine.is_quantized() {
            return;
        }
        if let Some(target) = self.claim_retune() {
            let tuned = match &self.engine {
                Engine::Hnsw(h) => h.tune_ef(target, TUNE_K, TUNE_SAMPLES),
                Engine::Ivf(i) => {
                    let lend = |f: &mut dyn FnMut(&Ivf)| f(i);
                    tune_on(&lend, target, TUNE_K, TUNE_SAMPLES, &Work { threads, stop })
                }
            };
            if let Some(ef) = tuned {
                self.set_tuned_ef(ef);
            }
        }
    }

    /// Auto-tune se chuna `ef` / `nprobe` (target na ho ya khaali index ho to `None`).
    pub fn tuned_ef(&self) -> Option<usize> {
        Some(self.tuned_ef.load(Ordering::Relaxed)).filter(|&ef| ef > 0)
    }

    /// Graph; ye IVF index ho to `Err`.
    pub(crate) fn hnsw(&self) -> Result<&Hnsw> {
        let wrong = || ModelError::NotFound("HNSW graph (ye index IVF hai)".into());
        self.engine.hnsw().ok_or_else(wrong)
    }

    /// IVF index; ye graph ho to `Err`.
    pub(crate) fn ivf(&self) -> Result<&Ivf> {
        let wrong = || ModelError::NotFound("IVF index (ye index HNSW hai)".into());
        self.engine.ivf().ok_or_else(wrong)
    }

    // Is partition value ka group; nayi value ho to agla khaali number (`keep_group` tak darj nahi).
    fn group_for(&self, part: &[u8]) -> u32 {
        let next = self.parts.len() as u32; // groups nodes se zyada nahi, aur nodes u32 mein hain
        self.parts.get(part).copied().unwrap_or(next)
    }

    fn keep_group(&mut self, part: &[u8], group: u32) {
        if self.engine.is_grouped() && !self.parts.contains_key(part) {
            self.parts.insert(part.to_vec(), group);
        }
    }

    /// `pk` ko `ts` par badalne ka mehnga hissa (graph search), index badle bina: read lock kaafi hai. `None` = delete.
    pub(crate) fn plan(
        &self,
        pk: &[u8],
        change: Option<&LogVector>,
        ts: u64,
    ) -> Result<Option<Plan>> {
        match change {
            Some(c) if !self.is_stale(pk, ts) => {
                let group = self.group_for(&c.part);
                Ok(Some(self.engine.plan_insert(&c.vector, group)?))
            }
            _ => Ok(None),
        }
    }

    // Is pk par itna hi naya (ya aur naya) op pehle se lag chuka?
    fn is_stale(&self, pk: &[u8], ts: u64) -> bool {
        self.pks.get(pk).is_some_and(|e| e.ts >= ts)
    }

    /// [`Self::plan`] ko index mein likho: `None` = pk delete. Purane ts ka op ignore. `change` = wahi jo plan ko diya.
    pub(crate) fn finish(
        &mut self,
        pk: &[u8],
        change: Option<&LogVector>,
        plan: Option<Plan>,
        ts: u64,
    ) -> Result<()> {
        if self.is_stale(pk, ts) {
            return Ok(());
        }
        self.changed_ts = self.changed_ts.max(ts);
        if let Some(Entry {
            node: Some(old), ..
        }) = self.pks.get(pk)
        {
            self.engine.delete(*old);
            self.rev.remove(old);
        }
        let node = match plan {
            Some(plan) => {
                // Har baar naya node id: purane ko soft-delete ho chuka, graph mein raaste ke liye rehta hai.
                let node = self.next_node;
                self.next_node += 1;
                let group = match &plan {
                    Plan::Hnsw(p) => p.group(),
                    Plan::Ivf(_) => 0,
                };
                self.engine.finish_insert(node, plan)?;
                if let Some(c) = change {
                    self.keep_group(&c.part, group);
                }
                self.rev.insert(node, pk.to_vec());
                Some(node)
            }
            None => None,
        };
        self.pks.insert(pk.to_vec(), Entry { node, ts });
        self.note_change(pk, ts);
        Ok(())
    }

    // `plan` + `finish` ek saath.
    #[cfg(test)]
    pub(crate) fn apply(&mut self, pk: &[u8], vector: Option<&[f32]>, ts: u64) -> Result<()> {
        let change = vector.map(|v| LogVector {
            vector: v.to_vec(),
            part: Vec::new(),
        });
        let plan = self.plan(pk, change.as_ref(), ts)?;
        self.finish(pk, change.as_ref(), plan, ts)
    }

    /// Graph aur pk <-> node naksho ki RAM ka andaaza.
    pub fn memory_bytes(&self) -> usize {
        // Har pk do naksho (`pks`, `rev`) mein: ~2 x (key + 48 bytes entry overhead). pk ki lambai ka andaaza 16.
        self.engine.memory_bytes() + (self.pks.len() + self.rev.len()) * 64
    }

    /// Live vectors ki ginti.
    pub fn len(&self) -> usize {
        self.engine.len()
    }

    /// Koi live vector nahi?
    pub fn is_empty(&self) -> bool {
        self.engine.len() == 0
    }
}

// Transaction ka ek vector badlav: commit par index log mein jaata hai.
#[derive(Clone, Debug)]
pub(crate) struct PendingOp {
    pub(crate) index_id: u32,
    pub(crate) pk: Vec<u8>,
    pub(crate) vector: Option<Vec<f32>>,
    // Partition column wale index mein us row ki value.
    pub(crate) part: Option<Vec<u8>>,
}

/// Shared database handle: transactions ka manager + ANN graphs aur unka background indexer.
#[derive(Debug)]
pub struct ModelDb {
    indexer: Arc<Indexer>,
    // Indexer aur uski dekhbhaal (checkpoint, cleanup) ke threads.
    threads: Vec<JoinHandle<()>>,
    // Day 56: schema / stats cache aur auto-analyze.
    pub(crate) catalog: CatalogCache,
}

impl Drop for ModelDb {
    // Threads ko rok kar unka intezaar: iske baad storage band/dobara khola ja sakta hai.
    fn drop(&mut self) {
        self.indexer.shutdown();
        for t in self.threads.drain(..) {
            // Thread panic hua ho to bhi drop aage badhe.
            let _ = t.join();
        }
    }
}

impl ModelDb {
    /// Default HNSW params ke saath.
    pub fn new(manager: Arc<TxnManager>) -> Arc<Self> {
        Self::with_params(manager, HnswParams::default())
    }

    /// Apne HNSW params ke saath.
    pub fn with_params(manager: Arc<TxnManager>, params: HnswParams) -> Arc<Self> {
        // Day 41: storage ko row merge karna sikhao, aur conflicts ko table id se group karo.
        manager.engine().set_merge_operator(Arc::new(RowMerge));
        manager.set_conflict_grouper(table_of_key);
        let (indexer, threads) = Indexer::start(manager, params);
        Arc::new(Self {
            indexer,
            threads,
            catalog: CatalogCache::default(),
        })
    }

    /// Neeche ka transaction manager.
    pub fn manager(&self) -> &Arc<TxnManager> {
        self.indexer.manager()
    }

    /// Naya transaction.
    pub fn begin(self: &Arc<Self>) -> ModelTxn {
        ModelTxn {
            db: Arc::clone(self),
            txn: self.manager().begin(),
            pending: Vec::new(),
            reset: Vec::new(),
        }
    }

    /// `begin`, par TTL ka "abhi" `now` (unix seconds): Raft apply leader ka waqt deta hai.
    pub fn begin_at_time(self: &Arc<Self>, now: u64) -> ModelTxn {
        ModelTxn {
            db: Arc::clone(self),
            txn: self.manager().begin_at_time(now),
            pending: Vec::new(),
            reset: Vec::new(),
        }
    }

    /// Pipeline ka transaction: `after` ts tak ke (abhi fsync na hue) commits bhi dikhte hain. Niyam: `TxnManager::begin_after`.
    pub fn begin_after(self: &Arc<Self>, after: Ts) -> ModelTxn {
        ModelTxn {
            db: Arc::clone(self),
            txn: self.manager().begin_after(after),
            pending: Vec::new(),
            reset: Vec::new(),
        }
    }

    /// Conflict ki tasveer: pehle har table ka kul (key = `None`), phir sabse garam rows. Naam catalog se.
    pub fn conflict_report(self: &Arc<Self>) -> Result<Vec<ConflictRow>> {
        let stats = self.manager().conflict_stats();
        let mut txn = self.begin();
        txn.txn.set_read_tracking(false);
        // Table id -> naam (catalog scan).
        let mut names = std::collections::HashMap::new();
        let prefix = catalog_prefix();
        let end = prefix_end(&prefix).unwrap_or_default();
        for item in txn.txn.scan(&prefix, &end)? {
            let schema = decode_schema(&item?.1)?;
            names.insert(schema.id, schema.name);
        }
        let name = |id: Option<u32>| {
            id.and_then(|id| names.get(&id).cloned())
                .unwrap_or_else(|| "(other)".to_string())
        };
        let mut rows: Vec<ConflictRow> = stats
            .by_group
            .iter()
            .map(|&(group, conflicts)| ConflictRow {
                table: name(group),
                key: None,
                conflicts,
            })
            .collect();
        for (key, conflicts) in &stats.hot_keys {
            rows.push(ConflictRow {
                table: name(table_of_key(key)),
                key: Some(describe_key(key)),
                conflicts: *conflicts,
            });
        }
        Ok(rows)
    }

    /// Saare bane hue ANN graphs ki RAM ka andaaza (graph lock nahi leta: indexer har batch ke baad number likhta hai).
    pub fn ann_memory_bytes(&self) -> usize {
        self.indexer.memory_bytes()
    }

    /// IVF index ke drift ke naap. `None` = index abhi bana nahi, ya HNSW hai.
    pub fn ivf_metrics(&self, vector_index_id: u32) -> Option<IvfMetrics> {
        self.indexer.ivf_metrics(vector_index_id)
    }

    /// IVF index mein sirf lists tedhi hui hon (ek list bahut badi) to poore retrain ki jagah badi list ko do mein
    /// baanto. Sasta, par baaki centroids purane rehte hain. Shuru mein band.
    pub fn set_ann_local_split(&self, on: bool) {
        self.indexer.local_split.store(on, Ordering::Relaxed);
    }

    /// Indexer ki haalat: kitne badlav graph mein lagne baaki, kitni der se, waghera.
    pub fn ann_stats(&self) -> AnnStats {
        self.indexer.stats()
    }

    /// Kisi index ke itne se zyada badlav graph mein lagne baaki hon to naye vector commits dheere hote hain.
    pub fn set_ann_max_delta(&self, max: usize) {
        self.indexer.max_delta.store(max, Ordering::Relaxed);
    }

    /// Graph checkpoint kab likha jaaye: `every` badlavon ke baad, ya koi badlav ho to `interval` ke baad.
    /// Bade graph par dono apne aap lambe hote hain (graph ka 10%; pichhle checkpoint ke waqt ka 20 guna), taaki disk
    /// checkpoints mein hi na lagi rahe.
    pub fn set_ann_checkpoint(&self, every: usize, interval: Duration) {
        self.indexer.set_checkpoint(every, interval);
    }

    /// Is index ka graph abhi disk par likho. `false` = likhne ko kuch nahi (graph bana hi nahi, ya khaali).
    pub fn checkpoint_ann(&self, vector_index_id: u32) -> Result<bool> {
        self.indexer.checkpoint(vector_index_id)
    }

    /// Is index ke deleted nodes 20% se zyada hon (ya quantization codec dobara train karna ho) to graph dobara bana
    /// kar badlo. `false` = zaroorat nahi thi.
    pub fn clean_ann(&self, vector_index_id: u32) -> Result<bool> {
        self.indexer.clean(vector_index_id)
    }

    /// **Sirf tests:** checkpoint ke in kadmon par hook chalta hai (`"graph"` = badalne wala hissa likha, `"written"` =
    /// tmp file poori, rename baaki) aur cleanup ke `"rebuilt"` (naya graph bana, barabari aur swap baaki). `Err` = wahin crash jaisa: tmp file padi rehti hai. Stable API nahi.
    #[doc(hidden)]
    pub fn set_ann_checkpoint_hook(&self, hook: Option<crate::indexer::CheckpointHook>) {
        self.indexer.set_hook(hook);
    }

    /// **Sirf tests:** is index ka background `ef` tune chal raha ho to uska intezaar. Stable API nahi.
    #[doc(hidden)]
    pub fn wait_ann_tuned(&self, vector_index_id: u32) {
        self.indexer.join_tuner(vector_index_id);
    }

    /// **Sirf tests:** indexer thread roko / chalao. Stable API nahi.
    #[doc(hidden)]
    pub fn pause_ann_indexer(&self, paused: bool) {
        self.indexer.set_paused(paused);
    }

    /// Indexer ka saara baaki kaam hone tak ruko (benchmark/tests). Ruke hue indexer par turant lautta hai.
    pub fn wait_ann_indexed(&self) {
        self.indexer.wait_idle();
    }

    /// **Sirf tests:** itni entries lagne ke baad index log trim ho. Stable API nahi.
    #[doc(hidden)]
    pub fn set_ann_trim_every(&self, n: usize) {
        self.indexer.trim_every.store(n, Ordering::Relaxed);
    }

    // Graph wala slot (na ho to banao).
    pub(crate) fn index(&self, vc: &VectorColDef) -> Result<Arc<Slot>> {
        self.indexer.built(vc)
    }

    // Graph ke read lock ka intezaar naap kar `f` chalao.
    pub(crate) fn with_graph<T>(
        &self,
        slot: &Slot,
        f: impl FnOnce(&AnnIndex) -> Result<T>,
    ) -> Result<T> {
        let graph = slot
            .graph
            .get()
            .ok_or_else(|| ModelError::NotFound("ANN graph".into()))?;
        let asked = Instant::now();
        let g = rd(graph);
        self.indexer.note_search_wait(asked.elapsed());
        f(&g)
    }

    /// Poora model data (`0x00..0x20` key range, latest versions) `(key, value)` jodon mein: Raft snapshot ke liye.
    /// Saath mein meta key `meta_name` ki value, **usi snapshot se** (data aur marker ek hi samay ke hon).
    /// Meta, index log aur reserved keys data mein shamil nahi.
    #[allow(clippy::type_complexity)]
    pub fn dump_data(
        &self,
        meta_name: &[u8],
    ) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, Option<Vec<u8>>)> {
        let mut txn = self.manager().begin();
        txn.set_read_tracking(false);
        let (entries, meta) = dump(&txn, meta_name)?;
        Ok((entries.into_iter().map(|(k, v, _)| (k, v)).collect(), meta))
    }

    /// `dump_data`, har key ki `expire_at` (`0` = TTL nahi) ke saath, `now` (unix seconds) par zinda data.
    #[allow(clippy::type_complexity)]
    pub fn dump_data_at(
        &self,
        meta_name: &[u8],
        now: u64,
    ) -> Result<(Vec<(Vec<u8>, Vec<u8>, u64)>, Option<Vec<u8>>)> {
        let mut txn = self.manager().begin_at_time(now);
        txn.set_read_tracking(false);
        dump(&txn, meta_name)
    }

    /// `dump_data` ka ulta: maujooda model data mita kar `entries` likhta hai, saath mein `meta` keys, sab ek
    /// transaction mein. ANN graphs hata deta hai (agli search storage se naye sire se banayegi).
    pub fn restore_data(
        self: &Arc<Self>,
        entries: &[(Vec<u8>, Vec<u8>)],
        meta: &[(Vec<u8>, Vec<u8>)],
    ) -> Result<()> {
        self.restore_data_expiring(entries, &HashMap::new(), meta)
    }

    /// `restore_data`, TTL ke saath: `expiries` = key -> `expire_at` (jo key isme nahi uski TTL nahi).
    pub fn restore_data_expiring(
        self: &Arc<Self>,
        entries: &[(Vec<u8>, Vec<u8>)],
        expiries: &HashMap<Vec<u8>, u64>,
        meta: &[(Vec<u8>, Vec<u8>)],
    ) -> Result<()> {
        // Waqt 0: purana data mitate waqt expired keys bhi dikhein, warna wo disk par reh jaatin.
        let mut txn = self.manager().begin_at_time(0);
        // Purane keys pehle collect (scan chalte hue delete nahi).
        let old: Vec<Vec<u8>> = txn
            .scan(&[0x00], &[DATA_END])?
            .map(|i| i.map(|(k, _)| k.to_vec()))
            .collect::<std::result::Result<_, _>>()?;
        // Poora data badal raha hai, to ye bhi DDL hai: purani aur nayi har table ka schema exclusive (decision 0042).
        let catalog = catalog_prefix();
        for k in old.iter().chain(entries.iter().map(|(k, _)| k)) {
            if k.starts_with(&catalog) {
                txn.guard_exclusive(k);
            }
        }
        for k in old {
            txn.delete(&k)?;
        }
        let families = compaction_prefix();
        for (k, v) in entries {
            txn.put_with_expiry(k, v, expiries.get(k).copied().unwrap_or(0))?;
            // Snapshot wali tables ki column families bhi (khaali node par ban jaati hain).
            if k.starts_with(&families) {
                let spec = crate::family::decode(v)?;
                txn.declare_family(spec.prefixes, spec.strategy);
            }
        }
        for (k, v) in meta {
            txn.put(&meta_key(k), v)?;
        }
        // Naya epoch usi commit mein: iske baad purane data ki koi bhi graph file (crash ke baad bhi) maanya nahi.
        let epoch = ann_epoch(&txn)?.wrapping_add(1);
        txn.put(&meta_key(ANN_EPOCH), &epoch.to_be_bytes())?;
        txn.commit()?;
        self.drop_ann_indexes();
        Ok(())
    }

    /// Graph abhi bana hua hai? (testing/monitoring)
    #[doc(hidden)]
    pub fn ann_len(&self, vector_index_id: u32) -> Option<usize> {
        self.indexer.len(vector_index_id)
    }

    /// Graphs aur unki checkpoint files phenk do; agli search storage ke vectors se dobara banayegi.
    pub fn drop_ann_indexes(&self) {
        self.indexer.clear();
    }
}

// Meta key: poore data ka epoch (dekho `restore_data_expiring`).
const ANN_EPOCH: &[u8] = b"ann_epoch";

// `txn` ke snapshot ka epoch (kabhi restore nahi hua to 0).
pub(crate) fn ann_epoch(txn: &Txn) -> Result<u64> {
    match txn.get(&meta_key(ANN_EPOCH))? {
        None => Ok(0),
        Some(b) => {
            let raw = b[..]
                .try_into()
                .map_err(|_| ModelError::Decode("ann epoch 8 bytes ka nahi".into()))?;
            Ok(u64::from_be_bytes(raw))
        }
    }
}

// `txn` ko dikhta poora model data `(key, value, expire_at)` mein, aur usi snapshot se meta key.
#[allow(clippy::type_complexity)]
fn dump(txn: &Txn, meta_name: &[u8]) -> Result<(Vec<(Vec<u8>, Vec<u8>, u64)>, Option<Vec<u8>>)> {
    let keys = txn
        .scan(&[0x00], &[DATA_END])?
        .map(|item| item.map(|(k, _)| k))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        // Scan expiry nahi deta: har key ka point lookup (snapshot kabhi-kabhi ka kaam hai).
        if let Some((value, expire_at)) = txn.get_with_expiry(&key)? {
            out.push((key.to_vec(), value.to_vec(), expire_at));
        }
    }
    let meta = txn.get(&meta_key(meta_name))?.map(|b| b.to_vec());
    Ok((out, meta))
}

// Partition value ka key roop: barabar values = barabar bytes.
pub(crate) fn partition_value(value: &Datum) -> Vec<u8> {
    let mut out = Vec::new();
    encode_datum(&mut out, value);
    out
}

// Vector column dhoondo aur query (dim, finite) check karo.
pub(crate) fn vector_col<'a>(
    schema: &'a TableSchema,
    column: &str,
    query: &[f32],
) -> Result<&'a VectorColDef> {
    if schema.model != DataModel::Relational {
        return Err(ModelError::WrongModel(format!(
            "`{}` relational nahi hai",
            schema.name
        )));
    }
    let col = schema
        .columns
        .iter()
        .position(|c| c.name == column)
        .ok_or_else(|| ModelError::NotFound(format!("column `{column}`")))?;
    let vc = schema
        .vector_cols
        .iter()
        .find(|v| v.col == col)
        .ok_or_else(|| ModelError::NotFound(format!("vector column `{column}`")))?;
    if query.len() != usize::from(vc.dim) {
        return Err(ModelError::TypeMismatch(format!(
            "query dim {} hai, {} chahiye",
            query.len(),
            vc.dim
        )));
    }
    if !crate::vector::is_finite(query) {
        return Err(ModelError::TypeMismatch("query mein NaN/infinity".into()));
    }
    Ok(vc)
}

/// [`ModelTxn::commit_async`] ka nateeja. `wait()` safal hone se pehle commit ko ack mat samjho; drop karne par bhi
/// durable hone tak ruka jaata hai.
#[derive(Debug)]
#[must_use = "wait() ke bina commit ka nateeja pata nahi chalta"]
pub struct ModelCommitHandle {
    db: Arc<ModelDb>,
    // `None` = poora ho chuka (dobara nahi).
    handle: Option<CommitHandle>,
    // Is commit mein har vector index ke kitne badlav (indexer ko batane ke liye).
    counts: BTreeMap<u32, usize>,
    // Jin vector indexes ka graph is commit ke baad bekaar hai (table hati, ya settings badli).
    reset: Vec<u32>,
}

impl ModelCommitHandle {
    /// Commit ka ts.
    pub fn ts(&self) -> Ts {
        self.handle.as_ref().map_or(Ts(0), CommitHandle::ts)
    }

    /// Durable hone tak ruko.
    pub fn wait(mut self) -> Result<Ts> {
        self.complete()
    }

    // Fsync ka intezaar, phir indexer ko khabar.
    fn complete(&mut self) -> Result<Ts> {
        let Some(handle) = self.handle.take() else {
            return Ok(Ts(0));
        };
        let ts = handle.wait()?;
        for &id in &self.reset {
            self.db.indexer.remove(id); // graph aur file dono
        }
        self.db.indexer.committed(ts.0, &self.counts);
        Ok(ts)
    }
}

impl Drop for ModelCommitHandle {
    fn drop(&mut self) {
        // Error manager ke poison mein yaad rehta hai; yahan lautane ki jagah nahi.
        let _ = self.complete();
    }
}

/// [`ModelDb::conflict_report`] ki ek line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictRow {
    /// Table ka naam (`(other)` = kisi table ki row nahi).
    pub table: String,
    /// `None` = is table ka kul; `Some` = ek garam row ki primary key.
    pub key: Option<String>,
    /// Conflicts (hot key par andaaza: kabhi asli se kam nahi).
    pub conflicts: u64,
}

// Conflict wali key kis table ki hai (row / wide cell / document).
fn table_of_key(key: &[u8]) -> Option<u32> {
    match key.first() {
        Some(&(kind::ROW | kind::WIDE_CELL | kind::DOCUMENT)) => {
            key.get(1..5)?.try_into().ok().map(u32::from_be_bytes)
        }
        _ => None,
    }
}

// Key ka insaan-padhne layak roop: table id ke baad ke encoded datums.
fn describe_key(key: &[u8]) -> String {
    match table_of_key(key).and_then(|_| decode_key(&key[5..]).ok()) {
        Some(datums) => format!("{datums:?}"),
        None => format!("{key:02x?}"),
    }
}

/// Ek transaction jo vectors ka graph bhi sambhalta hai. Vector wali table ke liye `ModelStore` seedha mat chalao;
/// is wrapper se chalao, warna graph storage se alag ho jayega (`drop_ann_indexes` se theek hota hai).
#[derive(Debug)]
pub struct ModelTxn {
    pub(crate) db: Arc<ModelDb>,
    pub(crate) txn: Txn,
    pub(crate) pending: Vec<PendingOp>,
    // Commit hone par in vector indexes ka graph aur uski file hatao.
    reset: Vec<u32>,
}

impl ModelTxn {
    /// Write set ki seema (server ka `--max-txn-bytes`). Dekho `Txn::set_max_write_bytes`.
    pub fn set_max_write_bytes(&mut self, max: Option<usize>) {
        self.txn.set_max_write_bytes(max);
    }

    /// Write set ka abhi ka andaaza (bytes).
    pub fn write_bytes(&self) -> usize {
        self.txn.write_bytes()
    }

    /// Client (session/request) ka maanga durability level; `None` = kuch nahi. Dekho `Txn::set_durability`.
    pub fn set_durability(&mut self, durability: Option<Durability>) {
        self.txn.set_durability(durability);
    }

    /// Commit kis level par hoga. Dekho `Txn::durability`.
    pub fn durability(&self) -> Durability {
        self.txn.durability()
    }

    /// Is transaction ke scans par deadline (server ka per-request timeout). Dekho `Txn::set_deadline`.
    pub fn set_deadline(&mut self, deadline: Option<std::time::Instant>) {
        self.txn.set_deadline(deadline);
    }

    /// Snapshot ts.
    pub fn read_ts(&self) -> Ts {
        self.txn.read_ts()
    }

    /// Aage ke reads conflict ke read set mein jaayein ya nahi (dekho `Txn::set_read_tracking`).
    pub fn set_read_tracking(&mut self, on: bool) {
        self.txn.set_read_tracking(on);
    }

    /// Row par merge changes (dekho `ModelStore::merge_row`). Vector columns merge nahi hote, to graph ka kuch nahi.
    pub fn merge_row(
        &mut self,
        schema: &TableSchema,
        pk: &[Datum],
        changes: &[(usize, MergeKind, Datum)],
    ) -> Result<()> {
        // Merge bhi table ka write hai: us table ka durability level commit par laagu ho.
        self.txn.note_table_durability(schema.durability);
        ModelStore::merge_row(&mut self.txn, schema, pk, changes)
    }

    /// Table ka conflict mode badlo (schema dobara likha jaata hai).
    pub fn set_conflict_mode(&mut self, table: &str, mode: ConflictMode) -> Result<()> {
        let mut schema = Catalog::get_table(&self.txn, table)?
            .ok_or_else(|| ModelError::NotFound(format!("table `{table}`")))?;
        schema.conflict_mode = mode;
        // Schema badlav: hamesha Strict (baaki DDL jaisa).
        self.txn.note_table_durability(Some(Durability::Strict));
        schema.validate()?;
        Catalog::put_schema(&mut self.txn, &schema)
    }

    /// Sirf-padhne ke liye neeche ka `Txn`.
    pub fn raw(&self) -> &Txn {
        &self.txn
    }

    /// Commit. Vector badlav data ke saath usi atomic batch mein index log mein jaate hain; graph baad mein background
    /// indexer banata hai. `Err` ka matlab commit nahi hua: storage commit ke baad koi fail hone wala kaam nahi.
    pub fn commit(self) -> Result<Ts> {
        self.commit_async()?.wait()
    }

    /// `commit` ka pipelined roop: conflict check + WAL append, fsync ka intezaar handle ke `wait()` mein.
    /// Indexer ko commit ki khabar `wait()` ke baad milti hai (usse pehle entries kisi naye snapshot mein hoti hi nahi).
    pub fn commit_async(self) -> Result<ModelCommitHandle> {
        let Self {
            db,
            mut txn,
            pending,
            reset,
        } = self;
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for op in &pending {
            txn.append_log(
                &ann_log_prefix(op.index_id),
                &op.pk,
                &encode_log_value(op.vector.as_deref(), op.part.as_deref()),
            )?;
            *counts.entry(op.index_id).or_insert(0) += 1;
        }
        db.indexer.throttle(&counts); // commit se PEHLE: rukna theek, fail hona nahi
        let handle = txn.commit_async()?;
        Ok(ModelCommitHandle {
            db,
            handle: Some(handle),
            counts,
            reset,
        })
    }

    /// Rollback: storage aur graph dono mein kuch nahi.
    pub fn rollback(self) {}

    // ---- catalog
    /// Nayi table (dekho `Catalog::create_table`).
    pub fn create_table(&mut self, schema: TableSchema) -> Result<TableSchema> {
        // Schema badlav kimti aur kam hote hain: hamesha Strict.
        self.txn.note_table_durability(Some(Durability::Strict));
        Catalog::create_table(&mut self.txn, schema)
    }

    /// `create_table`, saath mein table ki apni column family aur `compaction` strategy (Day 50). `None` = default
    /// family.
    pub fn create_table_with(
        &mut self,
        schema: TableSchema,
        compaction: Option<CompactionStrategy>,
    ) -> Result<TableSchema> {
        let schema = self.create_table(schema)?;
        if let Some(strategy) = compaction {
            crate::family::declare(&mut self.txn, &schema, strategy)?;
        }
        Ok(schema)
    }

    /// Table ki column family entry (`None` = default family).
    pub fn table_family(&self, name: &str) -> Result<Option<TableFamilySpec>> {
        crate::family::get(&self.txn, name)
    }
    /// Table ka schema.
    pub fn get_table(&self, name: &str) -> Result<Option<TableSchema>> {
        // cache sirf JSON decode bachata hai; bytes isi transaction ke snapshot se
        self.db.catalog.schema(&self.txn, name)
    }
    /// Secondary index (dekho `ModelStore::create_index`).
    pub fn create_index(&mut self, table: &str, index: &str, column: &str) -> Result<TableSchema> {
        // Schema badlav kimti aur kam hote hain: hamesha Strict.
        self.txn.note_table_durability(Some(Durability::Strict));
        ModelStore::create_index(&mut self.txn, table, index, column)
    }

    /// Composite / unique index (dekho `ModelStore::create_index_with`).
    pub fn create_index_with(
        &mut self,
        table: &str,
        index: &str,
        columns: &[(&str, bool)],
        unique: bool,
    ) -> Result<TableSchema> {
        // store ko hi de do: vector graph par index ka koi asar nahi
        ModelStore::create_index_with(&mut self.txn, table, index, columns, unique)
    }

    /// Inverted index (dekho `ModelStore::create_inverted_index`).
    pub fn create_inverted_index(
        &mut self,
        table: &str,
        column: Option<&str>,
        path: Option<&JsonPath>,
    ) -> Result<TableSchema> {
        // Schema badlav: hamesha Strict (baaki DDL jaisa).
        self.txn.note_table_durability(Some(Durability::Strict));
        ModelStore::create_inverted_index(&mut self.txn, table, column, path)
    }

    /// Table hatao: schema, rows/cells/docs, secondary index entries aur vectors, sab usi transaction mein.
    /// Naam na ho to `NotFound`. Vector graph aur uski checkpoint file commit ke baad hatte hain.
    pub fn drop_table(&mut self, name: &str) -> Result<()> {
        let schema = Catalog::get_table(&self.txn, name)?
            .ok_or_else(|| ModelError::NotFound(format!("table `{name}`")))?;
        // Schema badlav kimti aur kam hote hain: hamesha Strict.
        self.txn.note_table_durability(Some(Durability::Strict));
        ModelStore::drop_table(&mut self.txn, &schema)?;
        let stats = stats_key(schema.id);
        if self.txn.get(&stats)?.is_some() {
            self.txn.delete(&stats)?;
        }
        // Is transaction ke pending vector badlav us table ke the: graph mein na lagao.
        let dead: Vec<u32> = schema.vector_cols.iter().map(|v| v.index_id).collect();
        self.pending.retain(|op| !dead.contains(&op.index_id));
        self.reset.extend(dead);
        Ok(())
    }

    /// Vector column par ANN (HNSW, ya `settings.ivf` ho to IVF) index chalu karo: schema mein settings likhta hai. Naya schema lautata hai.
    /// Pehle se ho to settings badal jaati hain (graph agli baar phir se banta hai).
    pub fn enable_ann(
        &mut self,
        table: &str,
        column: &str,
        settings: HnswSettings,
    ) -> Result<TableSchema> {
        let mut schema = Catalog::get_table(&self.txn, table)?
            .ok_or_else(|| ModelError::NotFound(format!("table `{table}`")))?;
        let col = schema
            .columns
            .iter()
            .position(|c| c.name == column)
            .ok_or_else(|| ModelError::NotFound(format!("column `{column}`")))?;
        let vc = schema
            .vector_cols
            .iter_mut()
            .find(|v| v.col == col)
            .ok_or_else(|| ModelError::NotFound(format!("vector column `{column}`")))?;
        vc.hnsw = Some(settings);
        let id = vc.index_id;
        // Partition column ke niyam.
        schema.validate()?;
        // Schema badlav kimti aur kam hote hain: hamesha Strict.
        self.txn.note_table_durability(Some(Durability::Strict));
        Catalog::put_schema(&mut self.txn, &schema)?;
        // Purana graph (agar tha) naye settings se nahi bana: commit par hatega, agli search naya banayegi.
        self.reset.push(id);
        Ok(schema)
    }

    /// Meta key likho (Raft ka applied-marker jaisi cheezein). Model data ke key range (`0x00..0x20`) se bahar hai,
    /// to `ModelDb::dump_data` mein nahi aati, par isi transaction ke saath atomic commit hoti hai.
    pub fn meta_put(&mut self, name: &[u8], value: &[u8]) -> Result<()> {
        self.txn.put(&meta_key(name), value)?;
        Ok(())
    }

    /// Meta key padho.
    pub fn meta_get(&self, name: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.txn.get(&meta_key(name))?.map(|b| b.to_vec()))
    }

    /// Raw key-value likho (model keys se alag namespace).
    pub fn kv_put(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        // Raw key-value ki koi table nahi: level client / default se.
        self.txn.note_table_durability(None);
        self.txn.put(&kv_key(key), value)?;
        Ok(())
    }

    /// Raw key-value padho.
    pub fn kv_get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.txn.get(&kv_key(key))?.map(|b| b.to_vec()))
    }

    // ---- relational (vector columns ka graph-pending yahin banta hai)
    fn record(&mut self, schema: &TableSchema, row: Option<&[Datum]>, pk: &[Datum]) -> Result<()> {
        if schema.vector_cols.is_empty() {
            return Ok(());
        }
        let pk_bytes = encode_key(pk)?;
        for vc in &schema.vector_cols {
            let vector = match row.map(|r| &r[vc.col]) {
                Some(Datum::Vector(v)) => Some(v.clone()),
                _ => None,
            };
            let part = match (row, vc.partition()) {
                (Some(row), Some(col)) => Some(partition_value(&row[col])),
                _ => None,
            };
            self.pending.push(PendingOp {
                index_id: vc.index_id,
                pk: pk_bytes.clone(),
                vector,
                part,
            });
        }
        Ok(())
    }

    fn pk_of(schema: &TableSchema, row: &[Datum]) -> Vec<Datum> {
        schema.primary_key.iter().map(|&i| row[i].clone()).collect()
    }

    /// Nayi row (dekho `ModelStore::insert_row`).
    pub fn insert_row(&mut self, schema: &TableSchema, row: Vec<Datum>) -> Result<()> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::insert_row(&mut self.txn, schema, row.clone())?;
        self.record(schema, Some(&row), &Self::pk_of(schema, &row))
    }
    /// Nayi row, TTL ke saath (dekho `ModelStore::insert_row_with_ttl`).
    pub fn insert_row_with_ttl(
        &mut self,
        schema: &TableSchema,
        row: Vec<Datum>,
        ttl: Option<u64>,
    ) -> Result<()> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::insert_row_with_ttl(&mut self.txn, schema, row.clone(), ttl)?;
        self.record(schema, Some(&row), &Self::pk_of(schema, &row))
    }
    /// Row likho/badlo.
    pub fn upsert_row(&mut self, schema: &TableSchema, row: Vec<Datum>) -> Result<()> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::upsert_row(&mut self.txn, schema, row.clone())?;
        self.record(schema, Some(&row), &Self::pk_of(schema, &row))
    }
    /// Row hatao.
    pub fn delete_row(&mut self, schema: &TableSchema, pk: &[Datum]) -> Result<bool> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        let was = ModelStore::delete_row(&mut self.txn, schema, pk)?;
        if was {
            self.record(schema, None, pk)?;
        }
        Ok(was)
    }
    /// Primary key se row.
    pub fn get_row(&self, schema: &TableSchema, pk: &[Datum]) -> Result<Option<Vec<Datum>>> {
        ModelStore::get_row(&self.txn, schema, pk)
    }
    /// Rows, pk order mein.
    pub fn scan_rows(&self, schema: &TableSchema, limit: Option<usize>) -> Result<Vec<Vec<Datum>>> {
        ModelStore::scan_rows(&self.txn, schema, limit)
    }
    /// Rows ki ginti, values decode kiye bina (dekho `ModelStore::count_rows`).
    pub fn count_rows(&self, schema: &TableSchema) -> Result<usize> {
        ModelStore::count_rows(&self.txn, schema)
    }
    /// Rows ka lazy stream, pk order mein (dekho `ModelStore::scan_rows_iter`). Stream is transaction ko udhaar leta hai.
    pub fn scan_rows_iter<'a>(
        &'a self,
        schema: &'a TableSchema,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        ModelStore::scan_rows_iter(&self.txn, schema, after)
    }
    /// Rows ka lazy stream, sirf zaroori columns / keys ke saath (dekho `ModelStore::scan_rows_projected`).
    pub fn scan_rows_projected<'a>(
        &'a self,
        schema: &'a TableSchema,
        after: Option<&[u8]>,
        wanted: Option<Vec<bool>>,
        keys: bool,
        spare: crate::store::Spare,
    ) -> Result<impl Iterator<Item = Result<(Vec<u8>, Vec<Datum>)>> + 'a> {
        ModelStore::scan_rows_projected(&self.txn, schema, after, wanted, keys, spare)
    }
    /// Inverted index se matching pks, lazy (dekho `ModelStore::scan_inverted_iter`).
    pub fn scan_inverted_iter<'a>(
        &'a self,
        schema: &TableSchema,
        probe: &Probe,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        ModelStore::scan_inverted_iter(&self.txn, schema, probe, after)
    }
    /// Secondary index se rows, lazy (dekho `ModelStore::find_by_index_iter`).
    pub fn find_by_index_iter<'a>(
        &'a self,
        schema: &'a TableSchema,
        index: &str,
        value: &Datum,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        ModelStore::find_by_index_iter(&self.txn, schema, index, value, after)
    }
    /// Primary key range / prefix ki rows, lazy (dekho `ModelStore::scan_pk_range_iter`).
    pub fn scan_pk_range_iter<'a>(
        &'a self,
        schema: &'a TableSchema,
        range: &KeyRange,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        ModelStore::scan_pk_range_iter(&self.txn, schema, range, after)
    }
    /// Secondary index range ki rows, lazy (dekho `ModelStore::scan_index_range_iter`).
    pub fn scan_index_range_iter<'a>(
        &'a self,
        schema: &'a TableSchema,
        index: &str,
        range: &KeyRange,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        ModelStore::scan_index_range_iter(&self.txn, schema, index, range, after)
    }
    /// Wide partition ki rows, lazy (dekho `ModelStore::scan_partition_iter`).
    pub fn scan_partition_iter<'a>(
        &'a self,
        schema: &'a TableSchema,
        partition: &[Datum],
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, WideRow>> {
        ModelStore::scan_partition_iter(&self.txn, schema, partition, after)
    }
    /// Documents ka lazy stream (dekho `ModelStore::scan_docs_iter`).
    pub fn scan_docs_iter<'a>(
        &'a self,
        schema: &'a TableSchema,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, (Datum, Value)>> {
        ModelStore::scan_docs_iter(&self.txn, schema, after)
    }
    /// Secondary index se rows.
    pub fn find_by_index(
        &self,
        schema: &TableSchema,
        index: &str,
        value: &Datum,
    ) -> Result<Vec<Vec<Datum>>> {
        ModelStore::find_by_index(&self.txn, schema, index, value)
    }

    // ---- vector search

    // Index log ki `(indexed_ts, read_ts]` entries mein se query ke sabse paas wale pks (brute force). Har pk ki sirf
    // aakhri entry maayne rakhti hai. Kuch ko apni uncommitted writes badal sakti hain, isliye itne extra lete hain.
    pub(crate) fn delta_candidates(
        &self,
        vc: &VectorColDef,
        indexed_ts: u64,
        query: &[f32],
        k: usize,
        accept: Option<&HashSet<&[u8]>>,
    ) -> Result<Vec<Vec<u8>>> {
        let mut scored = self.delta_scored(vc, indexed_ts, query, accept)?;
        scored.truncate(k.saturating_add(self.pending.len()));
        Ok(scored.into_iter().map(|(_, pk)| pk).collect())
    }

    // `(indexed_ts, read_ts]` mein badle har pk ki aakhri log value (delete samet).
    pub(crate) fn delta_latest(
        &self,
        vc: &VectorColDef,
        indexed_ts: u64,
        accept: Option<&HashSet<&[u8]>>,
    ) -> Result<HashMap<Vec<u8>, impl std::ops::Deref<Target = [u8]>>> {
        let mut latest = HashMap::new();
        if self.txn.read_ts().0 <= indexed_ts {
            return Ok(latest);
        }
        let prefix = ann_log_prefix(vc.index_id);
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        // ts order mein padhte hain: map mein aakhri value hi bachti hai.
        for item in self
            .txn
            .scan(&log_from(vc.index_id, indexed_ts + 1), &end)?
        {
            let (key, value) = item?;
            let (_, pk) = split_log_key(&key, prefix.len())?;
            if accept.is_none_or(|set| set.contains(pk)) {
                latest.insert(pk.to_vec(), value);
            }
        }
        Ok(latest)
    }

    // `(indexed_ts, read_ts]` ke saare badle hue vectors, query se paas wale pehle.
    pub(crate) fn delta_scored(
        &self,
        vc: &VectorColDef,
        indexed_ts: u64,
        query: &[f32],
        accept: Option<&HashSet<&[u8]>>,
    ) -> Result<Vec<(f32, Vec<u8>)>> {
        let latest = self.delta_latest(vc, indexed_ts, accept)?;
        let mut scored = Vec::with_capacity(latest.len());
        for (pk, value) in latest {
            if let Some(c) = decode_log_value(&value, usize::from(vc.dim))? {
                scored.push((distance(vc.metric, query, &c.vector), pk));
            }
        }
        scored.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        Ok(scored)
    }

    /// Is column ke index ka auto-tuned `ef` (IVF: `nprobe`), `k` nateejon ke liye (recall target ho tabhi; dekho
    /// `Hnsw::ef_for_k`). Index na bana ho to banata hai.
    pub fn tuned_ef(&self, schema: &TableSchema, column: &str, k: usize) -> Result<Option<usize>> {
        let col = schema
            .columns
            .iter()
            .position(|c| c.name == column)
            .ok_or_else(|| ModelError::NotFound(format!("column `{column}`")))?;
        let vc = schema
            .vector_cols
            .iter()
            .find(|v| v.col == col)
            .ok_or_else(|| ModelError::NotFound(format!("vector column `{column}`")))?;
        let slot = self.db.index(vc)?;
        self.db.with_graph(&slot, |g| {
            Ok(g.tuned_ef().map(|tuned| match g.engine {
                Engine::Hnsw(_) => Hnsw::ef_for_k(tuned, k),
                Engine::Ivf(_) => crate::ivf::nprobe_for_k(tuned, k),
            }))
        })
    }

    /// Exact brute-force search (storage se, dekho `ModelStore::vector_search`).
    pub fn vector_search(
        &self,
        schema: &TableSchema,
        column: &str,
        query: &[f32],
        k: usize,
    ) -> Result<Vec<VectorHit>> {
        ModelStore::vector_search(&self.txn, schema, column, query, k)
    }

    /// Approximate (HNSW / IVF) search. `ef` beam ki chaudai (bada = behtar recall, dheema; `max(ef, k)` use hota hai).
    /// IVF index par `ef` = `nprobe`, kitni lists dekhni hain; saari lists ho to jawab [`Self::vector_search`] wala hi.
    ///
    /// Graph pehli baar storage ke vectors se banta hai (bade table par kuch der). Nateeje is transaction ke snapshot
    /// par verify hote hain (upar module doc dekho). Barabari par pk order.
    pub fn vector_search_ann(
        &self,
        schema: &TableSchema,
        column: &str,
        query: &[f32],
        k: usize,
        ef: usize,
    ) -> Result<Vec<VectorHit>> {
        if schema.model != DataModel::Relational {
            return Err(ModelError::WrongModel(format!(
                "`{}` relational nahi hai",
                schema.name
            )));
        }
        let col = schema
            .columns
            .iter()
            .position(|c| c.name == column)
            .ok_or_else(|| ModelError::NotFound(format!("column `{column}`")))?;
        let vc = schema
            .vector_cols
            .iter()
            .find(|v| v.col == col)
            .ok_or_else(|| ModelError::NotFound(format!("vector column `{column}`")))?;
        if query.len() != usize::from(vc.dim) {
            return Err(ModelError::TypeMismatch(format!(
                "query dim {} hai, {} chahiye",
                query.len(),
                vc.dim
            )));
        }
        if k == 0 {
            return Ok(Vec::new());
        }
        let slot = self.db.index(vc)?;
        if self.is_ivf(&slot)? {
            let q = IvfQuery {
                schema,
                vc,
                slot: &slot,
                query,
                only: None,
            };
            return self.ivf_hits(&q, k, ef);
        }
        let prefix = vector_prefix(vc.index_id);
        let mut beam = ef.max(k);
        // Kitne nateejon ke liye candidates (TTL se kam padein to badhta hai).
        let mut want = k;
        let hits = loop {
            // Candidates: graph ke nateeje + graph mein na lage commits + is transaction ke apne (uncommitted) upserts.
            let (mut cand, indexed_ts, wider) = self.db.with_graph(&slot, |g| {
                // f32 graph: beam ke saare candidates verify hote hain. Quantized: sabse paas ke `candidates`, neeche
                // storage ke asli vectors se rerank.
                let h = g.hnsw()?;
                let quantized = h.is_quantized();
                let take = if quantized {
                    g.candidates(want, beam)
                } else {
                    beam
                };
                let found: Vec<Vec<u8>> = h
                    .search(query, take, beam, None)?
                    .into_iter()
                    .filter_map(|(node, _)| g.rev.get(&node).cloned())
                    .collect();
                Ok((found, g.indexed_ts, take < h.len()))
            })?;
            cand.extend(self.delta_candidates(vc, indexed_ts, query, k, None)?);
            for op in &self.pending {
                if op.index_id == vc.index_id && op.vector.is_some() {
                    cand.push(op.pk.clone());
                }
            }
            cand.sort();
            cand.dedup();
            // Verify: snapshot (+ apni likhi hui) se vector padho, distance wahin se.
            let mut hits: Vec<(f32, Vec<u8>)> = Vec::with_capacity(cand.len());
            for pk in cand {
                let mut key = prefix.clone();
                key.extend_from_slice(&pk);
                if let Some(bytes) = self.txn.get(&key)? {
                    let v = decode_vector(&bytes, usize::from(vc.dim))?;
                    hits.push((distance(vc.metric, query, &v), pk));
                }
            }
            // Expired (TTL) vectors graph mein rebuild tak rehte hain: kam pade to beam chaudi karke dobara.
            if hits.len() >= k || !wider {
                break hits;
            }
            beam = beam.saturating_mul(2);
            want = want.saturating_mul(2);
        };
        let mut hits = hits;
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        hits.truncate(k);
        hits.into_iter()
            .map(|(d, pk)| {
                Ok(VectorHit {
                    pk: decode_key(&pk)?,
                    distance: d,
                })
            })
            .collect()
    }

    // ---- wide-column aur document (vector se alag; seedha pass-through)
    /// Dekho `ModelStore::put_cells`.
    pub fn put_cells(
        &mut self,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
        cells: &[(&str, Datum)],
    ) -> Result<()> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::put_cells(&mut self.txn, schema, partition, clustering, cells)
    }
    /// Dekho `ModelStore::put_cells_with_ttl`.
    pub fn put_cells_with_ttl(
        &mut self,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
        cells: &[(&str, Datum)],
        ttl: Option<u64>,
    ) -> Result<()> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::put_cells_with_ttl(&mut self.txn, schema, partition, clustering, cells, ttl)
    }
    /// Dekho `ModelStore::get_cells`.
    pub fn get_cells(
        &self,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
    ) -> Result<Vec<(String, Datum)>> {
        ModelStore::get_cells(&self.txn, schema, partition, clustering)
    }
    /// Dekho `ModelStore::scan_partition`.
    pub fn scan_partition(
        &self,
        schema: &TableSchema,
        partition: &[Datum],
        limit: Option<usize>,
    ) -> Result<Vec<WideRow>> {
        ModelStore::scan_partition(&self.txn, schema, partition, limit)
    }
    /// Dekho `ModelStore::delete_wide_row`.
    pub fn delete_wide_row(
        &mut self,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
    ) -> Result<usize> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::delete_wide_row(&mut self.txn, schema, partition, clustering)
    }
    /// Dekho `ModelStore::put_doc`.
    pub fn put_doc(&mut self, schema: &TableSchema, id: &Datum, doc: &Value) -> Result<()> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::put_doc(&mut self.txn, schema, id, doc)
    }
    /// Dekho `ModelStore::put_doc_with_ttl`.
    pub fn put_doc_with_ttl(
        &mut self,
        schema: &TableSchema,
        id: &Datum,
        doc: &Value,
        ttl: Option<u64>,
    ) -> Result<()> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::put_doc_with_ttl(&mut self.txn, schema, id, doc, ttl)
    }
    /// Dekho `ModelStore::get_doc`.
    pub fn get_doc(&self, schema: &TableSchema, id: &Datum) -> Result<Option<Value>> {
        ModelStore::get_doc(&self.txn, schema, id)
    }
    /// Dekho `ModelStore::delete_doc`.
    pub fn delete_doc(&mut self, schema: &TableSchema, id: &Datum) -> Result<bool> {
        // Is table ka durability level commit ke faisle mein jodo.
        self.txn.note_table_durability(schema.durability);
        ModelStore::delete_doc(&mut self.txn, schema, id)
    }
    /// Dekho `ModelStore::scan_docs`.
    pub fn scan_docs(
        &self,
        schema: &TableSchema,
        limit: Option<usize>,
    ) -> Result<Vec<(Datum, Value)>> {
        ModelStore::scan_docs(&self.txn, schema, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{HnswSettings, Metric};

    fn vc() -> VectorColDef {
        VectorColDef {
            col: 0,
            dim: 2,
            metric: Metric::L2,
            index_id: 1,
            hnsw: None,
        }
    }

    #[test]
    fn older_op_cannot_overwrite_newer() {
        let mut ix = AnnIndex::new(&vc(), HnswParams::default()).unwrap();
        // ts 5 pehle lagta hai, ts 3 baad mein (kram ulta): ts 5 jeetna chahiye.
        ix.apply(b"k", Some(&[5.0, 5.0]), 5).unwrap();
        ix.apply(b"k", Some(&[3.0, 3.0]), 3).unwrap();
        assert_eq!(ix.len(), 1);
        let node = ix.pks[b"k".as_slice()].node.unwrap();
        assert_eq!(ix.rev[&node], b"k");
        let hit = ix
            .engine
            .hnsw()
            .unwrap()
            .search(&[5.0, 5.0], 1, 8, None)
            .unwrap();
        assert_eq!(hit[0].1, 0.0);
        // Purana delete naye insert ko nahi mita sakta.
        ix.apply(b"k", None, 4).unwrap();
        assert_eq!(ix.len(), 1);
        // Naya delete mita deta hai.
        ix.apply(b"k", None, 6).unwrap();
        assert!(ix.is_empty());
        // Delete ke baad purana insert wapas nahi aata.
        ix.apply(b"k", Some(&[1.0, 1.0]), 5).unwrap();
        assert!(ix.is_empty());
    }

    // Bade bulk load par parallel build, phir auto-tune; data do guna hone par hi dobara.
    #[test]
    fn bulk_load_tunes_ef_and_retunes_only_after_doubling() {
        let col = VectorColDef {
            hnsw: Some(HnswSettings {
                m: None,
                ef: None,
                recall: Some(90),
                ..HnswSettings::default()
            }),
            ..vc()
        };
        let row = |i: u32| {
            let x = (i * 7919 % 10_007) as f32;
            let y = (i * 104_729 % 10_009) as f32;
            (i.to_be_bytes().to_vec(), vec![x, y])
        };
        let mut ix = AnnIndex::new(&col, HnswParams::default()).unwrap();
        assert_eq!(ix.tuned_ef(), None);
        ix.load((0..PARALLEL_FROM as u32).map(row).collect(), 1)
            .unwrap();
        ix.engine.hnsw().unwrap().check_invariants().unwrap();
        assert_eq!(ix.len(), PARALLEL_FROM);
        assert_eq!(ix.indexed_ts, 1);
        assert!(ix.tuned_ef().unwrap() >= TUNE_K);
        assert_eq!(ix.tuned_rows.load(Ordering::Relaxed), PARALLEL_FROM);
        // Do guna se kam: tune dobara nahi.
        for i in PARALLEL_FROM as u32..2 * PARALLEL_FROM as u32 - 1 {
            let (pk, v) = row(i);
            ix.apply(&pk, Some(&v), 2).unwrap();
        }
        ix.retune_if_needed(1, &AtomicBool::new(false));
        assert_eq!(ix.tuned_rows.load(Ordering::Relaxed), PARALLEL_FROM);
        let (pk, v) = row(2 * PARALLEL_FROM as u32 - 1);
        ix.apply(&pk, Some(&v), 3).unwrap();
        ix.retune_if_needed(1, &AtomicBool::new(false));
        assert_eq!(ix.tuned_rows.load(Ordering::Relaxed), 2 * PARALLEL_FROM);
        // Target na ho to kabhi tune nahi.
        let mut plain = AnnIndex::new(&vc(), HnswParams::default()).unwrap();
        plain.load((0..100).map(row).collect(), 1).unwrap();
        assert_eq!(plain.tuned_ef(), None);
    }
}
