//! Graph ki dekhbhaal (Day 61): checkpoint file likhna / load karna, aur deleted nodes ki safai. Sab indexer se alag
//! thread par, taaki na commits rukein na searches.
//!
//! # Checkpoint
//! 1. `maint` lock mein (graph sthir, searches chalu): `last_applied_ts` tay, deleted flags + links + keys `.tmp` mein.
//! 2. Lock chhod kar: vectors (kabhi nahi badalte, aur file ka 80-98% hain) chhote tukdon mein.
//! 3. File fsync, phir **WAL fsync**: `Async` commit file mein ho aur WAL mein na bache to crash ke baad wahi ts kisi
//!    aur commit ko mil sakta tha. Phir rename + folder sync.
//!
//! Kadam 1 se pehle wale ts ke baad ka log trim nahi hota ([`Slot::hold_ts`]). Crash kahin bhi ho: purani file + poora
//! log, ya nayi file + uske baad ka log.
//!
//! # Load
//! Index id, dim, metric, params, epoch (restore), trim ka nishaan, aur har section ka crc jaancha jaata hai. Kuch bhi
//! na mile to warning aur storage ke vectors se poora build: galat nateeja kabhi nahi.
//!
//! # Cleanup
//! Deleted nodes 20% se upar: storage ke snapshot se naya graph banta hai jab purana search aur inserts sambhalta hai,
//! phir log se barabari, phir swap. Tab tak RAM mein dono graphs hote hain.
//!
//! # Retrain (Day 62)
//! Quantized index ka codec purana pad jaaye (naye vectors ka error 1.5 guna), ya index ab itna bada ho gaya ho ki codec
//! train ho sake: wahi cleanup wala rasta, naya graph naye codec ke saath. Codes aur codec hamesha ek saath badalte hain.
//!
//! # DiskANN (Day 65)
//! Graph ki asli file (`<index_id>.<number>.dann`) build ke waqt hi ban jaati hai aur phir badalti nahi; checkpoint file mein
//! sirf uska number, tombstones aur RAM wale naye vectors. Jis `.dann` ka zikr checkpoint mein nahi wo bekaar hai: naya
//! checkpoint dikhne ke baad purani wali hatti hai, aur khulte waqt baaki sab. Merge = retrain wala rasta.
//!
//! # IVF (Day 64)
//! Retrain wahi, bas wajah drift hai (`ivf/upkeep.rs`). Cleanup ko naya index nahi chahiye: [`Indexer::tidy_lists`].

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use super::{all_cores, lock, stopped, trim_mark, Indexer, Slot};
use crate::ann::{ann_epoch, rd, wr, AnnIndex, Entry};
use crate::ann_file::{self, bad, metric_code, recall_code, tag, Kind, Meta, Reader, Writer};
use crate::catalog::decode_schema;
use crate::engine::{Engine, Rows};
use crate::error::Result;
use crate::ivf::{Ivf, Rework};
use crate::keys::{catalog_prefix, prefix_end};
use crate::schema::VectorColDef;
use crate::vamana::{is_disk_file, remove_disk_files};

// Itne badlavon ke baad checkpoint (bade graph par: graph ka 10%).
const DEFAULT_EVERY: usize = 50_000;
// Kam badlav hon to bhi itni der baad.
const DEFAULT_INTERVAL: Duration = Duration::from_secs(300);
// Do checkpoints ke beech kam se kam pichhle checkpoint ke waqt ka itna guna (disk ka ~5%).
const MIN_REST: u32 = 20;
// Upkeep thread kam se kam itni der mein ek baar waqt dekhta hai.
const TICK: Duration = Duration::from_secs(5);
// Checkpoint / cleanup fail ho to itni der baad hi dobara.
const RETRY_AFTER: Duration = Duration::from_secs(60);
// Vectors ek baar mein itne bytes tak copy (read lock isi copy tak).
const COPY_BYTES: usize = 1 << 20;
// Cleanup: deleted nodes itne percent se zyada, aur graph itna bada ho.
const CLEAN_PERCENT: usize = 20;
const CLEAN_MIN_NODES: usize = 1_000;
// Restart ke baad graph load hue bina itne badlav aa jaayein to file chhod do, warna log badhta hi rahega.
const MAX_WAITING: usize = 200_000;

/// **Sirf tests:** checkpoint ke kadmon par chalne wala hook.
#[doc(hidden)]
pub type CheckpointHook = Arc<dyn Fn(&'static str) -> io::Result<()> + Send + Sync>;

/// Kab checkpoint karna hai, aur ab tak ka hisaab.
pub(super) struct Policy {
    every: AtomicUsize,
    interval_ms: AtomicU64,
    // Har tmp file ka alag naam: hataye hue purane slot ka aur naye slot ka checkpoint aapas mein na takrayein.
    next_tmp: AtomicU64,
    hook: Mutex<Option<CheckpointHook>>,
    pub(super) checkpoints: AtomicU64,
    pub(super) loads: AtomicU64,
    pub(super) rejected: AtomicU64,
    pub(super) cleanups: AtomicU64,
    pub(super) retrains: AtomicU64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            every: AtomicUsize::new(DEFAULT_EVERY),
            interval_ms: AtomicU64::new(millis(DEFAULT_INTERVAL)),
            next_tmp: AtomicU64::new(0),
            hook: Mutex::new(None),
            checkpoints: AtomicU64::new(0),
            loads: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            cleanups: AtomicU64::new(0),
            retrains: AtomicU64::new(0),
        }
    }
}

impl fmt::Debug for Policy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Policy")
            .field("every", &self.every)
            .field("interval_ms", &self.interval_ms)
            .finish_non_exhaustive()
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Ek slot ki dekhbhaal ka waqt.
#[derive(Debug)]
pub(super) struct Upkeep {
    // Pichhla checkpoint (ya slot banna) kab, aur usme kitna waqt laga.
    last: Instant,
    took: Duration,
    // Fail hua tha: isse pehle dobara nahi.
    retry_at: Option<Instant>,
}

impl Default for Upkeep {
    fn default() -> Self {
        Self {
            last: Instant::now(),
            took: Duration::ZERO,
            retry_at: None,
        }
    }
}

// Itne deleted nodes ke saath safai chahiye?
fn needs_cleaning(nodes: usize, dead: usize) -> bool {
    nodes >= CLEAN_MIN_NODES && dead.saturating_mul(100) > nodes.saturating_mul(CLEAN_PERCENT)
}

impl AnnIndex {
    fn meta(&self, vc: &VectorColDef) -> Meta {
        // Kism ke apne hisse: (m, ef_construction, seed), entry, rng.
        let ((m, ef_construction, seed), entry, rng_state) = match &self.engine {
            Engine::Hnsw(h) => {
                let p = h.params();
                let params = (p.m as u32, p.ef_construction as u32, p.seed);
                (params, h.entry_point().unwrap_or((0, 0)), h.rng_state())
            }
            Engine::Ivf(i) => {
                let p = i.params();
                ((p.nlist as u32, 0, p.seed), (0, 0), 0)
            }
            Engine::Disk(d) => {
                let (p, number) = d.meta();
                ((p.r as u32, p.l as u32, p.seed), (0, 0), number)
            }
        };
        Meta {
            index_id: vc.index_id,
            dim: u32::from(vc.dim),
            metric: metric_code(vc.metric),
            m,
            ef_construction,
            seed,
            epoch: self.epoch,
            last_applied_ts: self.indexed_ts,
            nodes: self.engine.nodes() as u64,
            entry,
            rng_state,
            next_node: self.next_node,
            recall: recall_code(vc),
            tuned_ef: self.tuned_ef.load(Ordering::Relaxed) as u64,
            tuned_rows: self.tuned_rows.load(Ordering::Relaxed) as u64,
            quantization: self.quantization,
            coded: self.engine.is_quantized(),
            partition: vc.partition().map(|c| c as u32), // columns 1024 tak
            kind: match &self.engine {
                Engine::Hnsw(_) => Kind::Hnsw,
                Engine::Ivf(_) => Kind::Ivf,
                Engine::Disk(_) => Kind::Disk,
            },
        }
    }

    // KEYS section: har zinda node ki pk, node ke kram mein. (Deleted pks file mein nahi: unke purane ops log mein
    // `last_applied_ts` ke baad aa hi nahi sakte.)
    fn write_keys(&self, w: &mut Writer) -> io::Result<()> {
        let mut pks = Vec::with_capacity(self.engine.len());
        for (id, live) in self.engine.rows() {
            if live {
                pks.push(self.rev.get(&id).ok_or_else(|| bad("node ki pk nahi"))?);
            }
        }
        w.begin(tag::KEYS, pks.iter().map(|pk| 4 + pk.len() as u64).sum())?;
        for pk in pks {
            w.u32(pk.len() as u32)?;
            w.put(pk)?;
        }
        w.end()?;
        if self.engine.is_grouped() {
            // PARTS section: group ke kram mein uski partition value.
            let mut parts: Vec<(&u32, &Vec<u8>)> = self.parts.iter().map(|(p, g)| (g, p)).collect();
            parts.sort();
            w.begin(tag::PARTS, parts.iter().map(|p| 4 + p.1.len() as u64).sum())?;
            for (_, part) in parts {
                w.u32(part.len() as u32)?;
                w.put(part)?;
            }
            w.end()?;
        }
        Ok(())
    }

    // File ka baaki hissa (META ke baad) padho.
    fn read(&mut self, mut r: Reader, meta: &Meta, vc: &VectorColDef) -> io::Result<()> {
        let ts = meta.last_applied_ts;
        let (pks, rev, parts) = (&mut self.pks, &mut self.rev, &mut self.parts);
        let read_keys = |r: &mut Reader, rows: Rows<'_>| {
            r.begin(tag::KEYS)?;
            pks.reserve(rows.live);
            rev.reserve(rows.live);
            for (id, live) in rows.all {
                if !live {
                    continue;
                }
                let pk = r.bytes()?;
                let entry = Entry { node: Some(id), ts };
                if pks.insert(pk.clone(), entry).is_some() {
                    return Err(bad("ek pk ke do nodes"));
                }
                rev.insert(id, pk);
            }
            r.end()?;
            if let Some(groups) = rows.groups {
                r.begin(tag::PARTS)?;
                for group in 0..groups as u32 {
                    if parts.insert(r.bytes()?, group).is_some() {
                        return Err(bad("ek partition ke do groups"));
                    }
                }
                r.end()?;
            }
            Ok(())
        };
        self.engine = self.engine.read(&mut r, meta, vc, read_keys)?;
        r.finish()?;
        self.next_node = meta.next_node;
        self.epoch = meta.epoch;
        self.indexed_ts = ts;
        self.changed_ts = ts;
        self.recent_from = ts;
        // `ef` usi target ke liye tuna gaya ho tabhi kaam ka; warna indexer dobara chunega.
        if meta.recall == recall_code(vc) {
            self.tuned_ef = AtomicUsize::new(meta.tuned_ef as usize);
            self.tuned_rows = AtomicUsize::new(meta.tuned_rows as usize);
        }
        Ok(())
    }
}

impl Indexer {
    pub(crate) fn set_checkpoint(&self, every: usize, interval: Duration) {
        self.policy.every.store(every.max(1), Ordering::Relaxed);
        self.policy
            .interval_ms
            .store(millis(interval), Ordering::Relaxed);
        self.wake_upkeep();
    }

    pub(crate) fn set_hook(&self, hook: Option<CheckpointHook>) {
        *lock(&self.policy.hook) = hook;
    }

    fn hook(&self, step: &'static str) -> io::Result<()> {
        let hook = lock(&self.policy.hook).clone();
        hook.map_or(Ok(()), |h| h(step))
    }

    // ---- files

    // Folder ki `(index id, path)`: sirf asli graph files.
    pub(super) fn files(&self) -> Vec<(u32, PathBuf)> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new(); // folder abhi bana hi nahi
        };
        entries
            .flatten()
            .filter_map(|e| Some((ann_file::id_of(e.file_name().to_str()?)?, e.path())))
            .collect()
    }

    // Index ki file hatao. Na hate to bas warning: load ki jaanch (params, epoch, trim) use waise bhi pakdegi.
    pub(super) fn delete_file(&self, id: u32) {
        if let Err(e) = ann_file::remove(&ann_file::path_of(&self.dir, id)) {
            tracing::warn!(index_id = id, error = %e, "ann graph file nahi hati");
        }
        remove_disk_files(&self.dir, id, None);
    }

    /// Khulte waqt: crash mein bachi `.tmp` aur hati hui tables ki files saaf, aur har bachi file ka ts yaad (uske baad
    /// ka log trim nahi hoga). File poori baad mein, pehli search par padhi jaati hai.
    pub(super) fn adopt_files(&self) {
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().ends_with(".tmp") {
                    let _ = std::fs::remove_file(e.path()); // adhoori: hamesha bekaar
                }
            }
        }
        self.drop_stray_disk_files();
        let files = self.files();
        if files.is_empty() {
            return;
        }
        let known = match self.known_indexes() {
            Ok(ids) => Some(ids),
            Err(e) => {
                tracing::warn!(error = %e, "catalog nahi padha: ann graph files ki safai nahi hui");
                None
            }
        };
        for (id, path) in files {
            if known.as_ref().is_some_and(|ids| !ids.contains(&id)) {
                self.delete_file(id);
            } else if let Ok((_, meta)) = Reader::open(&path) {
                self.slot(id)
                    .file_ts
                    .store(meta.last_applied_ts, Ordering::Release);
            }
            // Header hi kharab: log bachane ka fayda nahi. Warning load ke waqt.
        }
    }

    // Wo disk graph files jinka zikr kisi checkpoint mein nahi (checkpoint se pehle crash, ya merge ke baad ki purani).
    fn drop_stray_disk_files(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let ids: HashSet<u32> = entries
            .flatten()
            .filter_map(|e| Some(is_disk_file(e.file_name().to_str()?)?.0))
            .collect();
        for id in ids {
            let used = match Reader::open(&ann_file::path_of(&self.dir, id)) {
                Ok((_, meta)) if meta.kind == Kind::Disk => Some(meta.rng_state),
                _ => None,
            };
            remove_disk_files(&self.dir, id, used);
        }
    }

    // Catalog ke saare vector index ids.
    fn known_indexes(&self) -> Result<HashSet<u32>> {
        let txn = self.manager.begin();
        let prefix = catalog_prefix();
        let end = prefix_end(&prefix).unwrap_or_default();
        let mut ids = HashSet::new();
        for item in txn.scan(&prefix, &end)? {
            let schema = decode_schema(&item?.1)?;
            ids.extend(schema.vector_cols.iter().map(|v| v.index_id));
        }
        Ok(ids)
    }

    /// Checkpoint file se graph. `None` = file nahi hai ya bharose layak nahi (warning ke saath): poora build karo.
    /// Caller `maint` lock pakde ho (beech mein log trim na ho).
    pub(super) fn load_file(&self, vc: &VectorColDef) -> Result<Option<AnnIndex>> {
        let path = ann_file::path_of(&self.dir, vc.index_id);
        let started = Instant::now();
        let (reader, meta) = match Reader::open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                tracing::info!(index_id = vc.index_id, "ann graph file nahi: poora build");
                return Ok(None);
            }
            Err(e) => return Ok(self.reject(vc, &e)),
            Ok(opened) => opened,
        };
        let mut ix = AnnIndex::new(vc, self.params_for(vc))?;
        ix.engine.set_home(&self.dir, vc.index_id);
        let txn = self.manager.begin();
        ix.epoch = ann_epoch(&txn)?;
        // Jo bhi is graph ka matlab badalta hai wo barabar hona chahiye.
        let want = ix.meta(vc);
        let same = meta.index_id == want.index_id
            && meta.dim == want.dim
            && meta.metric == want.metric
            && meta.quantization == want.quantization
            && meta.partition == want.partition
            && meta.kind == want.kind
            && (meta.m, meta.ef_construction, meta.seed)
                == (want.m, want.ef_construction, want.seed);
        let problem = if !same {
            Some("index ke params alag hain")
        } else if meta.epoch != want.epoch {
            Some("restore se pehle ke data ki hai")
        } else if meta.last_applied_ts > txn.read_ts().0 {
            Some("database se aage ki hai")
        } else if meta.last_applied_ts < trim_mark(&txn, vc.index_id)? {
            Some("iske baad ka log trim ho chuka hai")
        } else {
            None
        };
        drop(txn);
        if let Some(why) = problem {
            return Ok(self.reject(vc, &bad(why)));
        }
        if let Err(e) = ix.read(reader, &meta, vc) {
            return Ok(self.reject(vc, &e));
        }
        self.policy.loads.fetch_add(1, Ordering::Relaxed);
        tracing::info!(
            index_id = vc.index_id,
            vectors = ix.len(),
            ms = millis(started.elapsed()),
            "ann graph file se load hua"
        );
        Ok(Some(ix))
    }

    fn reject(&self, vc: &VectorColDef, why: &io::Error) -> Option<AnnIndex> {
        self.policy.rejected.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(
            index_id = vc.index_id,
            error = %why,
            "ann graph file kaam ki nahi: vectors se poora build"
        );
        None
    }

    // Graph load hue bina bahut badlav aa chuke: file chhod do, taaki log trim ho sake. Caller `maint` lock pakde ho.
    pub(super) fn give_up_stale_file(&self, id: u32, slot: &Arc<Slot>) {
        if slot.file_ts.load(Ordering::Acquire) == u64::MAX
            || slot.waiting.load(Ordering::Relaxed) <= MAX_WAITING
        {
            return;
        }
        let _gate = lock(&self.trim_gate);
        if self.registered(id, slot) {
            tracing::warn!(index_id = id, "ann graph file bahut purani: chhod di");
            self.delete_file(id);
            slot.file_ts.store(u64::MAX, Ordering::Release);
        }
    }

    // ---- thread

    fn wake_upkeep(&self) {
        lock(&self.signal).upkeep = true;
        self.tend.notify_all();
    }

    // Indexer ke har step ke baad: kaam ka waqt ho gaya ho to upkeep thread ko jagao.
    pub(super) fn poke_upkeep(&self, slot: &Slot) {
        let Some(graph) = slot.graph.get() else {
            return;
        };
        let (nodes, due) = {
            let g = rd(graph);
            let nodes = g.engine.nodes();
            let due = needs_cleaning(nodes, g.engine.dead())
                || g.needs_retrain()
                || (g.engine.tunes_in_upkeep() && g.retune_due());
            (nodes, due)
        };
        if due || slot.dirty.load(Ordering::Relaxed) >= self.every_for(nodes) {
            self.wake_upkeep();
        }
    }

    // Itne nodes wale graph par kitne badlav ke baad checkpoint.
    fn every_for(&self, nodes: usize) -> usize {
        self.policy.every.load(Ordering::Relaxed).max(nodes / 10)
    }

    pub(super) fn run_upkeep(&self) {
        loop {
            {
                let mut s = lock(&self.signal);
                if !s.upkeep && !s.stop {
                    let interval =
                        Duration::from_millis(self.policy.interval_ms.load(Ordering::Relaxed));
                    let nap = TICK.min(interval.max(Duration::from_millis(1)));
                    s = self
                        .tend
                        .wait_timeout(s, nap)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
                if s.stop {
                    return;
                }
                s.upkeep = false;
                if s.paused {
                    continue; // tests ne graph rok rakha hai
                }
            }
            let slots: Vec<(u32, Arc<Slot>)> = rd(&self.indexes)
                .iter()
                .map(|(&id, s)| (id, Arc::clone(s)))
                .collect();
            for (id, slot) in slots {
                self.tend_slot(id, &slot);
            }
        }
    }

    // Ek index: zaroorat ho to safai, phir waqt ho to checkpoint. Error par search/commit ka kuch nahi bigadta.
    fn tend_slot(&self, id: u32, slot: &Arc<Slot>) {
        let mut up = lock(&slot.upkeep);
        if up.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        up.retry_at = None;
        let done = self.clean_slot(id, slot).and_then(|_| {
            if let (Some(graph), Some(vc)) = (slot.graph.get(), slot.vc.get()) {
                self.retune_from_storage(graph, vc, true)?;
            }
            if self.checkpoint_due(slot, &up) {
                self.checkpoint_slot(id, slot, &mut up)?;
            }
            Ok(())
        });
        if let Err(e) = done {
            up.retry_at = Some(Instant::now() + RETRY_AFTER);
            if !self.stopping.load(Ordering::Relaxed) {
                tracing::warn!(index_id = id, error = %e, "ann graph ka checkpoint / cleanup fail");
            }
        }
    }

    fn checkpoint_due(&self, slot: &Slot, up: &Upkeep) -> bool {
        let Some(graph) = slot.graph.get() else {
            return false;
        };
        let dirty = slot.dirty.load(Ordering::Relaxed);
        let since = up.last.elapsed();
        // Pichhla checkpoint lamba tha to agla utna hi door.
        if dirty == 0 || since < up.took.saturating_mul(MIN_REST) {
            return false;
        }
        let interval = Duration::from_millis(self.policy.interval_ms.load(Ordering::Relaxed));
        dirty >= self.every_for(rd(graph).engine.nodes()) || since >= interval
    }

    // ---- checkpoint

    /// Is index ka checkpoint abhi. `false` = graph nahi bana ya khaali hai.
    pub(crate) fn checkpoint(&self, id: u32) -> Result<bool> {
        let Some(slot) = rd(&self.indexes).get(&id).cloned() else {
            return Ok(false);
        };
        let mut up = lock(&slot.upkeep);
        self.checkpoint_slot(id, &slot, &mut up)
    }

    // Caller `slot.upkeep` pakde hai: ek waqt mein ek checkpoint, aur beech mein cleanup graph nahi badalta.
    fn checkpoint_slot(&self, id: u32, slot: &Arc<Slot>, up: &mut Upkeep) -> Result<bool> {
        let (Some(graph), Some(vc)) = (slot.graph.get(), slot.vc.get()) else {
            return Ok(false);
        };
        let started = Instant::now();
        std::fs::create_dir_all(&self.dir)?;
        let n = self.policy.next_tmp.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!("{id}.{n}.tmp"));
        let before = slot.file_ts.load(Ordering::Acquire);
        let dirty = AtomicUsize::new(0);
        let written = self.write_file(id, slot, (graph, vc), &tmp, &dirty);
        if !matches!(written, Ok(true)) {
            // Purani file (ho to) ab bhi disk par hai: log usi ke hisaab se bachao.
            slot.file_ts.store(before, Ordering::Release);
            slot.dirty
                .fetch_add(dirty.load(Ordering::Relaxed), Ordering::Relaxed);
            // Hook laga ho to test crash ki nakal kar raha hai: tmp file waisi hi chhodo.
            if lock(&self.policy.hook).is_none() {
                let _ = std::fs::remove_file(&tmp);
            }
            return written;
        }
        up.last = Instant::now();
        up.took = started.elapsed();
        self.policy.checkpoints.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(
            index_id = id,
            ms = millis(up.took),
            "ann graph checkpoint hua"
        );
        // Ab file tak ka log bekaar. Fail ho to bhi checkpoint safal hai: agla step phir koshish karega.
        loop {
            let mut maint = lock(&slot.maint);
            let below = rd(graph).indexed_ts.min(slot.hold_ts()).saturating_add(1);
            if !self.trim(id, slot, &mut maint, below, 1).unwrap_or(false) {
                break;
            }
            maint.untrimmed = 0;
        }
        Ok(true)
    }

    // `false` = likhne ko kuch nahi, ya is beech index hata diya gaya.
    fn write_file(
        &self,
        id: u32,
        slot: &Arc<Slot>,
        (graph, vc): (&RwLock<AnnIndex>, &VectorColDef),
        tmp: &std::path::Path,
        dirty: &AtomicUsize,
    ) -> Result<bool> {
        // Kadam 1: `maint` ke saath koi likhne wala nahi, isliye read lock poore hisse par bhi search ko nahi rokta.
        let (mut w, ts, layout) = {
            let _maint = lock(&slot.maint);
            let g = rd(graph);
            let ts = g.indexed_ts;
            if g.engine.nodes() == 0 && slot.file_ts.load(Ordering::Acquire) == u64::MAX {
                return Ok(false);
            }
            // `maint` ke andar hi: agla trim is ts ke baad ka log chhodega. Purani file ho to uska (chhota) ts hi rahe.
            slot.file_ts.fetch_min(ts, Ordering::AcqRel);
            dirty.store(slot.dirty.swap(0, Ordering::Relaxed), Ordering::Relaxed);
            let mut w = Writer::create(tmp, &g.meta(vc))?;
            g.engine.write_structure(&mut w)?;
            g.write_keys(&mut w)?;
            g.engine.write_codec(&mut w)?;
            (w, ts, g.engine.vector_layout())
        };
        self.hook("graph")?;

        // Kadam 2: vectors (ya unke codes). Naye rows har tukde ke ant mein judte hain, purane kabhi nahi badalte;
        // codec, compaction aur split `slot.upkeep` (caller ke paas) ke bina nahi ho sakte.
        let (each, nodes) = (layout.each, layout.parts.iter().sum::<usize>());
        let step = (COPY_BYTES / each).max(1);
        let mut buf = Vec::with_capacity(step.min(nodes) * each);
        w.begin(layout.tag, (nodes * each) as u64)?;
        for (part, &rows) in layout.parts.iter().enumerate() {
            for from in (0..rows).step_by(step) {
                if self.stopping.load(Ordering::Relaxed) {
                    return Err(stopped());
                }
                buf.clear();
                let to = rows.min(from + step);
                rd(graph).engine.copy_vectors(part, from, to, &mut buf);
                w.put(&buf)?; // disk ka kaam lock ke bahar
            }
        }
        w.end()?;
        w.finish()?;
        // Kadam 3: file ke saare commits WAL mein bhi pakke hon, tabhi file dikhe.
        self.manager
            .engine()
            .inner()
            .sync()
            .map_err(wisedb_txn::TxnError::from)?;
        self.hook("written")?;
        let _gate = lock(&self.trim_gate);
        if !self.registered(id, slot) {
            return Ok(false); // table hat gayi / restore hua: ye file kisi kaam ki nahi
        }
        ann_file::publish(tmp, &ann_file::path_of(&self.dir, id))?;
        slot.file_ts.store(ts, Ordering::Release);
        // Nayi checkpoint file dikh chuki: ab uski disk graph file rahegi aur purani wali bekaar.
        if let Some(d) = rd(graph).engine.disk() {
            remove_disk_files(&self.dir, id, d.checkpointed());
        }
        Ok(true)
    }

    // ---- cleanup

    /// Deleted nodes 20% se zyada hon, ya quantization codec dobara train karna ho, to graph dobara bana kar badlo.
    /// `false` = zaroorat nahi.
    pub(crate) fn clean(&self, id: u32) -> Result<bool> {
        let Some(slot) = rd(&self.indexes).get(&id).cloned() else {
            return Ok(false);
        };
        let _up = lock(&slot.upkeep);
        self.clean_slot(id, &slot)
    }

    // Caller `slot.upkeep` pakde hai.
    fn clean_slot(&self, id: u32, slot: &Arc<Slot>) -> Result<bool> {
        let (Some(graph), Some(vc)) = (slot.graph.get(), slot.vc.get()) else {
            return Ok(false);
        };
        let tidied = rd(graph).engine.ivf().is_some() && self.tidy_lists(slot, graph)?;
        let retrain = {
            let g = rd(graph);
            let retrain = g.needs_retrain();
            if !retrain && !needs_cleaning(g.engine.nodes(), g.engine.dead()) {
                return Ok(tidied);
            }
            retrain
        };
        {
            // Naye graph ka snapshot isse purana nahi hoga: iske baad ka log barabari tak bachao.
            let _maint = lock(&slot.maint);
            slot.clean_ts.store(rd(graph).indexed_ts, Ordering::Release);
        }
        let swapped = self.rebuild_and_swap(id, slot, (graph, vc), retrain);
        slot.clean_ts.store(u64::MAX, Ordering::Release);
        let old = swapped?;
        drop(old); // bada `drop` saare locks ke bahar
        let count = if retrain {
            &self.policy.retrains
        } else {
            &self.policy.cleanups
        };
        count.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    // IVF ki sasti safai, index badle bina: tedhi lists ka split (chalu ho to), aur tombstones wali lists dobara likhna.
    // Ek waqt mein ek list: plan `maint` mein (koi likh nahi raha, searches chalu), write lock sirf nayi list rakhne tak.
    // Caller `slot.upkeep` pakde hai, isliye chalte checkpoint ke neeche se lists nahi khisakti.
    fn tidy_lists(&self, slot: &Slot, graph: &RwLock<AnnIndex>) -> Result<bool> {
        let mut changed = false;
        let mut rework = |plan: &dyn Fn(&Ivf) -> Option<Rework>| {
            let _maint = lock(&slot.maint);
            let Some(work) = rd(graph).engine.ivf().and_then(plan) else {
                return false;
            };
            if let Some(ivf) = wr(graph).engine.ivf_mut() {
                ivf.install(work);
            }
            changed = true;
            true
        };
        let nlist = rd(graph).ivf()?.nlist();
        if self.local_split.load(Ordering::Relaxed) && rd(graph).ivf()?.is_unbalanced() {
            // Har split sabse badi list ko aadha karta hai: `nlist` baar mein na sudhre to data hi aisa hai.
            for _ in 0..nlist {
                if self.stopping.load(Ordering::Relaxed) {
                    return Err(stopped());
                }
                let split = |i: &Ivf| i.is_unbalanced().then(|| i.plan_split()).flatten();
                if !rework(&split) {
                    break;
                }
            }
            let mut g = wr(graph);
            if let Some(ivf) = g.engine.ivf_mut().filter(|i| i.is_unbalanced()) {
                ivf.accept_imbalance();
            }
            // Centroids badle: `nprobe` dobara chuno.
            g.tuned_rows.store(0, Ordering::Relaxed);
        }
        let dirty = {
            let g = rd(graph);
            needs_cleaning(g.engine.nodes(), g.engine.dead())
        };
        if dirty {
            for l in 0..nlist {
                if self.stopping.load(Ordering::Relaxed) {
                    return Err(stopped());
                }
                rework(&|i: &Ivf| i.plan_compact(l));
            }
        }
        if changed {
            let g = rd(graph);
            slot.bytes.store(g.memory_bytes(), Ordering::Relaxed);
            // Disk wali file mein purani lists hain: agla checkpoint jaldi.
            slot.dirty.fetch_add(g.engine.nodes(), Ordering::Relaxed);
            self.policy.cleanups.fetch_add(1, Ordering::Relaxed);
        }
        Ok(changed)
    }

    // Naya graph bana kar rakho, purana lautao.
    fn rebuild_and_swap(
        &self,
        id: u32,
        slot: &Arc<Slot>,
        (graph, vc): (&RwLock<AnnIndex>, &VectorColDef),
        retrain: bool,
    ) -> Result<AnnIndex> {
        // Aadhe cores: baaki commits aur searches ke liye.
        let threads = (all_cores() / 2).max(1);
        let live = rd(graph).len();
        let fresh = self.build(vc, live, threads, &self.stopping)?;
        let lists = fresh.engine.ivf().is_some();
        if lists {
            // Naye centroids, naya `nprobe`: purana yahan ke liye bekaar hai, isliye swap se pehle hi chuno.
            fresh.retune_if_needed(threads, &self.stopping);
        }
        let fresh = RwLock::new(fresh);
        let dim = usize::from(vc.dim);
        let mut resume = None;
        self.hook("rebuilt")?;
        // Build ke dauran aaye commits, pehle bina kisi lock ke.
        while self.apply_batch(&fresh, id, dim, &mut resume)?.more {
            if self.stopping.load(Ordering::Relaxed) {
                return Err(stopped());
            }
        }
        // Phir `maint` ke andar aakhri tukda: ab purane graph par koi nahi likh raha.
        let mut maint = lock(&slot.maint);
        while slot.tuning.load(Ordering::Acquire) > 0 {
            // `ef` tune purane graph ke node numbers se chal raha hai: poora hone do, indexer ko roke bina.
            drop(maint);
            if self.stopping.load(Ordering::Relaxed) {
                return Err(stopped());
            }
            std::thread::sleep(Duration::from_millis(10));
            maint = lock(&slot.maint);
        }
        while self.apply_batch(&fresh, id, dim, &mut resume)?.more {}
        let fresh = fresh.into_inner().unwrap_or_else(PoisonError::into_inner);
        let indexed = fresh.indexed_ts;
        slot.bytes.store(fresh.memory_bytes(), Ordering::Relaxed);
        let old = {
            let mut g = wr(graph);
            // Data wahi hai, to chuna hua `ef` bhi wahi. Codec naya ho to ye bas tab tak ke liye: `tuned_rows` 0
            // rehta hai, isliye agla tune turant.
            if !lists {
                let ef = g.tuned_ef.load(Ordering::Relaxed);
                fresh.tuned_ef.store(ef, Ordering::Relaxed);
            }
            if !retrain && !lists {
                let rows = g.tuned_rows.load(Ordering::Relaxed);
                fresh.tuned_rows.store(rows, Ordering::Relaxed);
            }
            std::mem::replace(&mut *g, fresh)
        };
        maint.resume = None; // purane graph ka aadha padha batch: naya graph usse aage hai
        drop(maint);
        slot.drain_backlog(indexed);
        // Disk par abhi bhi deleted nodes wali file hai: agla checkpoint jaldi.
        slot.dirty.fetch_add(old.engine.nodes(), Ordering::Relaxed);
        Ok(old)
    }
}
