//! Db: LSM engine. WAL + MemTable + SSTables + Manifest ko jodkar crash-safe key-value store.
//!
//! # Write ka rasta
//! `WAL mein likho -> MemTable mein daalo`. MemTable `memtable_size_limit` se bhar jaaye (ya WAL
//! `max_wal_bytes` / `max_wal_age_secs` paar kare) to wo **immutable** ban jaata hai (naya MemTable aur naya WAL
//! shuru), aur `wisedb-flush` thread use disk par SSTable (L0) mein flush karta hai.
//!
//! # Background threads aur stall
//! `wisedb-flush` sirf flush karta hai aur `wisedb-compact-N` threads ko signal deta hai, taaki lambi compaction
//! flush ko na roke. Compaction peeche reh jaaye to writes par brake: L0 `l0_slowdown_trigger` par har write ko
//! chhota delay, `l0_stop_trigger` par writes tab tak rukte hain jab tak compaction L0 kam na kare.
//!
//! # Read ka rasta (pehla match jeet-ta hai)
//! `MemTable -> immutables (newest pehle) -> L0 SSTables (newest pehle) -> L1 -> L2 ...`. L1 se neeche har level mein
//! files aapas mein overlap nahi karti, to ek key ke liye ek hi file. Match `Delete` (tombstone) ho to "nahi mila":
//! neeche ki purani value dikhni nahi chahiye.
//!
//! # Leveled compaction (Day 47-48)
//! Picker (compaction.rs) sabse bhari level se ek file (L0 se saari) agli level ki overlap files ke saath merge karwata
//! hai. Tombstone tabhi hatta hai jab output ke neeche kisi level mein us key ka data ho hi nahi sakta.
//!
//! # Directory ki files
//! - `MANIFEST`: kaun si SSTable live hai aur kaun se WAL bekaar (dekho manifest.rs).
//! - `NNNNNN.sst`: SSTable. `NNNNNN.wal`: WAL. `LOCK`: ek hi Db ek folder khol sake.
//!
//! # Flush ka kram aur crash safety
//! 1. SSTable `.tmp` mein likho -> `sync_all` -> rename (sstable.rs).
//! 2. Manifest mein ek atomic edit: "ye SSTable jodo + is WAL se pehle ke WAL bekaar" (`sync_all`).
//! 3. In-memory state badlo (naya table jodo, immutable hatao) **ek saath**, taaki readers ko data kabhi
//!    gayab na dikhe.
//! 4. Purana WAL file hatao.
//!
//! Har kadam ke beech crash ho to bhi data surakshit hai: kadam 2 se pehle WAL abhi bhi maujood hai
//! (SSTable orphan hai, startup par hata di jaati hai); kadam 2 ke baad SSTable manifest mein hai aur
//! WAL bekaar ginta hai (startup par hata diya jaata hai).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::batch::{BatchOp, WriteBatch};
use crate::cache::BlockCache;
use crate::compaction::{
    CompactionJob, CompactionPicker, ExpandRange, LeveledPicker, PickInput, TableMeta,
};
use crate::engine::{Engine, Key, ScanIter, Value};
use crate::error::{Result, StorageError};
use crate::filter::{CompactionFilter, CompactionSession};
use crate::fsutil::sync_dir;
use crate::manifest::{Manifest, VersionEdit};
use crate::memtable::{Entry, MemTable, MemTableCursor};
use crate::merge::{EntryResult, MergeIterator};
use crate::metrics::{Metrics, MetricsSnapshot};
use crate::rate_limiter::RateLimiter;
use crate::sstable::{write_memtable_with, SsTableBuilder, SsTableOptions};
use crate::sstable_reader::SsTable;
use crate::wal::{encode_record, replay_prefix, Durability, SyncMode, Wal, WalRecord};
use bytes::Bytes;

/// Directory lock file ka naam.
const LOCK_FILE: &str = "LOCK";
/// Condvar ka wait kitni der ka ho. Notification chhoot bhi jaaye to itni der baad khud dekh leta hai.
const WAIT_SLICE: Duration = Duration::from_millis(200);
/// Flusher kaam na ho to itni der sota hai (WAL ki umar itni der ki chook se dekhi jaati hai).
const FLUSH_IDLE: Duration = Duration::from_millis(500);
/// Compaction thread bina signal ke bhi itni der mein ek baar dekhta hai.
const COMPACT_IDLE: Duration = Duration::from_secs(1);
/// Manifest mein isse gehra level = kharab data (hostile number par bada allocation na ho).
const MAX_LEVEL: u32 = 63;
/// Output file level+2 ki itne `target_file_size` se zyada data ko dhak le to wahin kaat do, warna agli compaction
/// mehngi hogi (grandparent overlap limit).
const GRANDPARENT_LIMIT_FILES: u64 = 10;
/// Async writes ka bina-fsync buffer itne bytes paar kare to likhne wala khud sync karwata hai (memory ki seema).
const ASYNC_BUFFER_LIMIT: usize = 4 * 1024 * 1024;

/// Db ki settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DbOptions {
    /// MemTable itne bytes (key+value) ka ho jaaye to flush ke liye freeze hota hai. Default 4 MiB.
    pub memtable_size_limit: usize,
    /// Flush ka intezaar karte kitne frozen MemTables ho sakte hain. Isse zyada hon to naye writes ruk jaate
    /// hain (backpressure), warna flush dheema ho to memory badhti jaati. Kam se kam 1.
    pub max_immutables: usize,
    /// WAL kab `sync_all` kare (durability vs speed).
    pub sync_mode: SyncMode,
    /// SSTable ke settings (block size, bloom).
    pub sstable: SsTableOptions,
    /// Decoded data blocks ka shared cache (bytes). Default 32 MiB; 0 = cache band.
    pub block_cache_bytes: usize,
    /// L0 mein itne se **zyada** tables ho jaayein to L0 -> L1 compaction chalti hai. Default 4. Kam se kam 1.
    pub l0_compaction_trigger: usize,
    /// Compaction ki output files ka lakshya size (bytes). Default 8 MiB.
    pub target_file_size: usize,
    /// MemTable ka sabse purana write itne seconds purana ho jaaye to kam data par bhi flush (WAL chhota, restart
    /// jaldi). Default 300; 0 = band.
    pub max_wal_age_secs: u64,
    /// Abhi ka WAL itne bytes ka ho jaaye to flush. Default 64 MiB; 0 = band.
    pub max_wal_bytes: u64,
    /// `wisedb-compact-N` threads. Default 1. (Abhi ek waqt par ek hi compaction chalti hai.)
    pub compaction_threads: usize,
    /// L0 mein itni ya zyada tables hon to har write ko `l0_slowdown_micros` ka delay. Default 12.
    pub l0_slowdown_trigger: usize,
    /// L0 mein itni ya zyada tables hon to writes ruk jaate hain. Default 20. `l0_compaction_trigger + 1` se kam
    /// ho to utna maana jaata hai (warna compaction kabhi shuru hi na hoti).
    pub l0_stop_trigger: usize,
    /// Slowdown ka delay (microseconds). Default 1000.
    pub l0_slowdown_micros: u64,
    /// Compaction I/O (padhe + likhe key+value bytes) ki limit, bytes/sec. Default 0 = koi limit nahi.
    pub compaction_rate_bytes: u64,
    /// Manifest is size se bada ho to naya likha jaata hai. Default 4 MiB; 0 = band.
    pub max_manifest_bytes: u64,
    /// `Durability::Async` writes ko background thread itne milliseconds ke andar fsync karta hai. Default 10. Crash mein
    /// lagbhag itni der ke Async writes ja sakte hain. Sirf `SyncMode::EveryWrite` mein maayne rakhta hai.
    pub async_sync_ms: u64,
    /// Kul levels, L0 samet (7 = L0..L6). Default 7. Pehle se isse gehra data ho to wo waise hi padha jaata hai.
    pub max_levels: usize,
    /// L1 ka lakshya size (bytes); isse bada ho to compaction data L2 mein bhejti hai. Default 64 MiB.
    pub l1_bytes: u64,
    /// L2 se har level pichhle se itne guna bada. Default 10.
    pub level_multiplier: u64,
}

impl DbOptions {
    // Stall ki asli seemayein (slowdown, stop): compaction `len > trigger` par hi chalti hai, to brake usse pehle
    // nahi lagna chahiye (stop <= trigger hota to writes hamesha ke liye atak jaate).
    fn stall_limits(&self) -> (usize, usize) {
        let floor = self.l0_compaction_trigger.saturating_add(1);
        let stop = self.l0_stop_trigger.max(floor);
        (self.l0_slowdown_trigger.clamp(floor, stop), stop)
    }
}

impl Default for DbOptions {
    fn default() -> Self {
        Self {
            memtable_size_limit: 4 * 1024 * 1024,
            max_immutables: 2,
            sync_mode: SyncMode::EveryWrite,
            sstable: SsTableOptions::default(),
            block_cache_bytes: 32 * 1024 * 1024,
            l0_compaction_trigger: 4,
            target_file_size: 8 * 1024 * 1024,
            max_wal_age_secs: 300,
            max_wal_bytes: 64 * 1024 * 1024,
            compaction_threads: 1,
            l0_slowdown_trigger: 12,
            l0_stop_trigger: 20,
            l0_slowdown_micros: 1000,
            compaction_rate_bytes: 0,
            max_manifest_bytes: 4 * 1024 * 1024,
            async_sync_ms: 10,
            max_levels: 7,
            l1_bytes: 64 * 1024 * 1024,
            level_multiplier: 10,
        }
    }
}

/// Db ki abhi ki haalat ka chhota saar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbStats {
    /// Active MemTable mein ab tak likhe bytes ka andaaza.
    pub memtable_bytes: usize,
    /// Flush ka intezaar karte frozen MemTables.
    pub immutable_memtables: usize,
    /// Live L0 SSTable ke file ids, newest pehle.
    pub l0_table_ids: Vec<u64>,
    /// Live L1 SSTable ke file ids, key order mein (chhoti keys pehle).
    pub l1_table_ids: Vec<u64>,
    /// Har level ke file ids: `[0]` = L0, `[n]` = Ln (key order mein).
    pub level_table_ids: Vec<Vec<u64>>,
    /// Har level ki files ka kul size (bytes); index wahi.
    pub level_bytes: Vec<u64>,
    /// `EveryWrite` mein group commit ke kitne `sync_all` chale (writes se kam hone chahiye jab kai writers hon).
    pub group_syncs: u64,
}

/// Storage engine ki RAM ka andaaza (Day 44 ka memory budget isse padhta hai).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageMemory {
    /// Block cache mein abhi ke bytes.
    pub block_cache: usize,
    /// Active + frozen MemTables.
    pub memtables: usize,
    /// Live SSTables ke index aur Bloom filter.
    pub table_meta: usize,
}

// MemTable ki har entry ka skiplist node wala overhead (andaaza); `approx_size` sirf key+value ginta hai.
const MEM_ENTRY_OVERHEAD: usize = 64;

// Ek frozen MemTable aur wo WAL jisme uska data hai.
#[derive(Debug)]
struct ImmMem {
    mem: Arc<MemTable>,
    wal_id: u64,
}

// Ek khuli SSTable aur uski file id.
#[derive(Debug)]
struct TableHandle {
    id: u64,
    table: Arc<SsTable>,
}

// Db ka ek "snapshot": reader isko clone karke (sasta, sirf Arcs) bina lock ke padhta hai.
// Badlav hamesha poora naya `LsmState` banakar ek jhatke mein swap hota hai.
#[derive(Clone, Debug)]
struct LsmState {
    // Active MemTable: writes yahin jaate hain.
    memtable: Arc<MemTable>,
    // Active MemTable ka WAL id.
    memtable_wal: u64,
    // Frozen MemTables, newest pehle.
    immutables: Vec<Arc<ImmMem>>,
    // `levels[0]` = L0 SSTables, newest pehle. `levels[n]` (n >= 1): keys ke hisaab se sorted aur **ek dusre se overlap
    // nahi karte**, isliye ek key ke liye har level mein zyada se zyada ek table. Kam se kam `max_levels` lambi.
    levels: Levels,
}

// Har level ki tables.
type Levels = Vec<Vec<Arc<TableHandle>>>;

// Sirf writer ke paas rehne wali cheezein (ek waqt par ek writer).
#[derive(Debug)]
struct WriteState {
    wal: Wal,
    wal_id: u64,
    // Is write ka sequence number (group commit mein "kahan tak durable" batane ke liye).
    next_seq: u64,
    // Active MemTable ke pehle write ka waqt (khaali ho to `None`): WAL ki umar.
    first_write: Option<Instant>,
    // Group commit mein is WAL ke liye encode hue bytes (bina group commit ke `Wal` khud ginta hai).
    group_bytes: u64,
}

impl WriteState {
    // Abhi ke WAL ka size.
    fn wal_bytes(&self) -> u64 {
        self.group_bytes + self.wal.appended_bytes()
    }
}

// Group commit ki saanjhi state: `EveryWrite` mein kai writers ek hi `sync_all` baantte hain.
//
// Writer `write` lock ke andar record ko **memory ke `pending` buffer** mein daalta hai (file I/O nahi) aur `appended`
// badhata hai, lock chhodta hai, phir `synced >= seq` hone tak intezaar karta hai. Jo pehle aaye wo "leader" banta
// hai: poora `pending` ek `write_all` + ek `sync_all` se disk par, bina kisi lock ke. Is dauran doosre writers agle
// `pending` mein daalte rehte hain (unhe file I/O ka intezaar nahi), aur agla leader unhe ek saath sync karta hai.
// (File I/O ke dauran append rokne se batching khatam ho jaati: pehle try mein wahi hua tha.)
struct Group {
    // Abhi tak file mein na gaye records ke bytes (agle leader ke liye).
    pending: Vec<u8>,
    // Ab tak (pending samet) WAL mein daale gaye records ka aakhri seq.
    appended: u64,
    // Is seq tak ke sab records disk par pakke hain.
    synced: u64,
    // Koi leader abhi sync_all chala raha hai.
    syncing: bool,
    // Abhi ke WAL ka handle (rotation par badalta hai).
    handle: Arc<File>,
    // Ab tak kitni baar leader ne sync_all chalaya.
    sync_calls: u64,
    // Sync fail hua to wajah (sticky: fsync error ke baad data par bharosa nahi).
    err: Option<String>,
    // `pending` mein abhi padi sabse purani Async write ka waqt (`None` = koi Async write fsync ka intezaar nahi kar rahi).
    // Background syncer isi se apni deadline nikalta hai, aur lag metric bhi.
    async_since: Option<Instant>,
    // Ab tak ka sabse bada "Async append -> fsync poora" antar, milliseconds.
    async_lag_max_ms: u64,
}

// Saare threads (writers, readers, flusher) ki saanjhi cheezein.
struct Inner {
    dir: PathBuf,
    options: DbOptions,
    // Snapshot ka pointer. Lock sirf pointer padhne/badalne ke liye, padhai ke dauran nahi.
    state: RwLock<Arc<LsmState>>,
    // Writers ka lock: WAL append + MemTable apply + rotation ek saath, taaki WAL order = apply order.
    write: Mutex<WriteState>,
    // "Jagah bani / flush ho gaya" ka signal. `write` Mutex ke saath juda hai.
    space_cv: Condvar,
    // Flusher ko "kaam aaya" batane ka signal.
    flush_lock: Mutex<()>,
    flush_cv: Condvar,
    manifest: Mutex<Manifest>,
    // Group commit ki state aur uska signal.
    group: Mutex<Group>,
    group_cv: Condvar,
    // Saanjhi cheezein jo har SSTable ko milti hain (block cache, counters).
    ctx: TableCtx,
    // Ek waqt par ek hi compaction (background thread ka ya `Db::compact` ka). Andar round-robin pointers:
    // level -> pichhli compaction ki aakhri key (manifest mein bhi).
    compaction: Mutex<BTreeMap<u32, Vec<u8>>>,
    // "Naya L0 table aaya" ka signal compaction threads ko (flag taaki signal na chhoote).
    compact_pending: Mutex<bool>,
    compact_cv: Condvar,
    // Kya compact karna hai, ka niyam.
    picker: RwLock<Arc<dyn CompactionPicker>>,
    // Compaction I/O ki limit.
    limiter: RateLimiter,
    // Upar ki layer (MVCC) ka compaction niyam, agar laga ho.
    filter: RwLock<Option<Arc<dyn CompactionFilter>>>,
    // WAL aur SSTable dono ke liye ek hi id ginti.
    next_file_id: AtomicU64,
    // Db band ho raha hai.
    shutdown: AtomicBool,
    // Background kaam fail hua to pehla error yahan; uske baad writes band (fail-stop).
    bg_error: Mutex<Option<String>>,
    // Directory ka exclusive lock (drop par chhootta hai).
    _lock: File,
    // Sirf tests: flush ke state swap ke TURANT baad flusher ko yahan rok kar race ko deterministic banane ke liye.
    #[cfg(test)]
    after_swap_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

fn wal_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:06}.wal"))
}

fn sst_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:06}.sst"))
}

// "000012.wal" jaise naam se 12 nikalta hai (extension match hone par).
fn parse_id(name: &str, ext: &str) -> Option<u64> {
    name.strip_suffix(ext)?.parse().ok()
}

fn sync_failed(msg: &str) -> StorageError {
    StorageError::Io(io::Error::other(format!(
        "WAL sync fail ho chuka hai: {msg}"
    )))
}

fn poisoned(what: &str) -> StorageError {
    StorageError::Corruption(format!("{what} lock poisoned (kisi thread ne panic kiya)"))
}

// Ek WAL record ko MemTable par laagu karta hai. Live write aur replay dono yahi function
// use karte hain, isliye "jo likha wahi replay hua" ki guarantee code mein hi bani rehti hai.
fn apply_record(memtable: &MemTable, record: &WalRecord) {
    match record {
        WalRecord::Put { key, value } => memtable.put(key.clone(), value.clone()),
        WalRecord::Delete { key } => memtable.delete(key.clone()),
        WalRecord::Batch(batch) => {
            // Batch ke operations usi order mein, taaki aakhri op jeete.
            for op in batch.iter() {
                match op {
                    BatchOp::Put { key, value } => memtable.put(key.clone(), value.clone()),
                    BatchOp::Delete { key } => memtable.delete(key.clone()),
                }
            }
        }
    }
}

// Directory par exclusive lock. Do Db ek hi folder kholein to WAL/manifest bigad jaayenge.
fn acquire_lock(dir: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(StorageError::Io(io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("{} kisi aur Db ne khola hua hai", dir.display()),
        ))),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

// Har khuli SSTable ko jo saanjhi cheezein deni hain: block cache (agar on) aur counters.
struct TableCtx {
    cache: Option<Arc<BlockCache>>,
    metrics: Arc<Metrics>,
}

// Ek SSTable kholo, aur file na ho to saaf Corruption batao (manifest kehta hai honi chahiye).
fn open_table(dir: &Path, id: u64, ctx: &TableCtx) -> Result<Arc<TableHandle>> {
    let path = sst_path(dir, id);
    if !path.exists() {
        return Err(StorageError::Corruption(format!(
            "manifest ke hisaab se {} honi chahiye, par nahi mili",
            path.display()
        )));
    }
    Ok(Arc::new(TableHandle {
        id,
        table: Arc::new(
            match &ctx.cache {
                Some(cache) => SsTable::open_cached(&path, Arc::clone(cache), id)?,
                None => SsTable::open(&path)?,
            }
            .with_metrics(Arc::clone(&ctx.metrics)),
        ),
    }))
}

// Table ki sabse chhoti/badi key. Kisi level mein khaali table nahi hoti (flush/compaction khaali table nahi banate).
fn table_first(t: &TableHandle) -> &[u8] {
    t.table.first_key().map_or(&[][..], |k| &k[..])
}

fn table_last(t: &TableHandle) -> &[u8] {
    t.table.last_key().map_or(&[][..], |k| &k[..])
}

// Sorted, non-overlapping level mein pehli table jiski last key `key` ya usse badi ho (binary search).
fn first_reaching(level: &[Arc<TableHandle>], key: &[u8]) -> usize {
    level.partition_point(|t| table_last(t) < key)
}

// In levels (L1+) mein se kisi ki table `[lo, hi]` ko chhooti hai?
fn any_overlap(levels: &[Vec<Arc<TableHandle>>], lo: &[u8], hi: &[u8]) -> bool {
    levels.iter().any(|level| {
        level
            .get(first_reaching(level, lo))
            .is_some_and(|t| table_first(t) <= hi)
    })
}

impl Inner {
    // Sirf tests: hook ho to chalao (flusher thread isi mein ruk sakta hai).
    #[cfg(test)]
    fn run_after_swap_hook(&self) {
        let hook = self
            .after_swap_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(h) = hook {
            h();
        }
    }

    // Abhi ka snapshot. Poisoned lock se bhi pointer le lete hain: isme sirf Arc swap hota hai, kuch adhoora nahi rehta.
    fn snapshot(&self) -> Arc<LsmState> {
        Arc::clone(&self.state.read().unwrap_or_else(PoisonError::into_inner))
    }

    // State ka read-modify-write ek hi write-lock ke andar. Alag `snapshot()` phir `set_state()` karne se
    // do threads (writer ka rotate, flusher, compaction) ek dusre ka badlav mita sakte the.
    fn update_state<F: FnOnce(&LsmState) -> LsmState>(&self, f: F) {
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        let new_state = f(&guard);
        *guard = Arc::new(new_state);
    }

    fn alloc_id(&self) -> u64 {
        self.next_file_id.fetch_add(1, Ordering::SeqCst)
    }

    fn lock_write(&self) -> Result<MutexGuard<'_, WriteState>> {
        self.write.lock().map_err(|_| poisoned("WAL"))
    }

    // Background mein pehle fail hua kaam ho to usi ka error do.
    fn check_error(&self) -> Result<()> {
        let guard = self.bg_error.lock().unwrap_or_else(PoisonError::into_inner);
        match &*guard {
            Some(msg) => Err(StorageError::Io(io::Error::other(format!(
                "background flush fail ho chuka hai, writes band: {msg}"
            )))),
            None => Ok(()),
        }
    }

    // Pehla background error yaad rakho aur sab waiters ko jagao.
    fn set_error(&self, err: &StorageError) {
        tracing::error!(error = %err, "background kaam fail hua, ab writes band (fail-stop)");
        let mut guard = self.bg_error.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_none() {
            *guard = Some(err.to_string());
        }
        drop(guard);
        self.space_cv.notify_all();
    }

    // Waiters ko jagao ki flush ho gaya. `write` lock lete hain taaki waiter ke "check karo, phir wait" ke
    // beech notification na chhoote.
    fn notify_space(&self) {
        let _g = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        self.space_cv.notify_all();
    }

    fn notify_compactors(&self) {
        let mut pending = self
            .compact_pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *pending = true;
        self.compact_cv.notify_all();
    }

    // Manifest mein edit likho (zaroorat ho to wahin rewrite bhi hota hai).
    fn append_manifest(&self, edit: &VersionEdit) -> Result<()> {
        let rewrote = self
            .manifest
            .lock()
            .map_err(|_| poisoned("manifest"))?
            .append(edit)?;
        if rewrote {
            Metrics::inc(&self.ctx.metrics.manifest_rewrites);
        }
        Ok(())
    }

    fn notify_flusher(&self) {
        let _g = self
            .flush_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.flush_cv.notify_all();
    }

    // Space_cv par thodi der ruko (guard wapas milta hai).
    fn wait_space<'a>(
        &self,
        guard: MutexGuard<'a, WriteState>,
    ) -> Result<MutexGuard<'a, WriteState>> {
        let (guard, _) = self
            .space_cv
            .wait_timeout(guard, WAIT_SLICE)
            .map_err(|_| poisoned("WAL"))?;
        Ok(guard)
    }

    fn add_stall(&self, started: Instant) {
        let micros = started.elapsed().as_micros() as u64;
        Metrics::add(&self.ctx.metrics.stall_micros, micros);
    }

    // L0 bhar raha ho to is write ko thoda rok do, taaki compaction ko pakadne ka mauka mile. Lock ke BAHAR, taaki
    // flush/checkpoint na rukein. Stop trigger wala intezaar `write` ke andar hota hai.
    fn slow_down_if_needed(&self) {
        let (slowdown, stop) = self.options.stall_limits();
        let l0 = self.snapshot().levels[0].len();
        if l0 >= slowdown && l0 < stop {
            let started = Instant::now();
            std::thread::sleep(Duration::from_micros(self.options.l0_slowdown_micros));
            Metrics::inc(&self.ctx.metrics.write_slowdowns);
            self.add_stall(started);
        }
    }

    // Ek record likho aur (EveryWrite mein) durable hone tak ruko.
    fn write(&self, record: &WalRecord, durability: Durability) -> Result<()> {
        let seq = self.append(record, durability)?;
        // Sirf Strict write fsync ka intezaar karti hai; Async ko background syncer pakka karega.
        if durability == Durability::Strict && self.options.sync_mode == SyncMode::EveryWrite {
            self.wait_durable(seq)?;
        }
        Ok(())
    }

    // Append hissa: backpressure -> WAL -> MemTable -> (bhar gaya to) rotate. EveryWrite mein fsync ka intezaar NAHI:
    // lautaya hua `seq` `wait_durable` ko do (commit pipeline isi se kai commits ek fsync mein daalta hai).
    fn append(&self, record: &WalRecord, durability: Durability) -> Result<u64> {
        self.slow_down_if_needed();
        let mut ws = self.lock_write()?;
        // Flush ya compaction bahut peeche ho to yahin ruko, warna memory / L0 badhte jaayenge.
        let (_, stop) = self.options.stall_limits();
        let mut stalled: Option<Instant> = None;
        let mut counted_stop = false;
        loop {
            self.check_error()?;
            let state = self.snapshot();
            let l0_full = state.levels[0].len() >= stop;
            if !l0_full && state.immutables.len() < self.options.max_immutables.max(1) {
                break;
            }
            if l0_full && !counted_stop {
                counted_stop = true;
                Metrics::inc(&self.ctx.metrics.write_stops);
                // Compactor so raha ho to turant jagao.
                self.notify_compactors();
            }
            stalled.get_or_insert_with(Instant::now);
            ws = self.wait_space(ws)?;
        }
        if let Some(started) = stalled {
            self.add_stall(started);
        }
        // WAL fail hua to `?` yahin lauta dega aur MemTable chhua bhi nahi jaayega.
        // EveryWrite mein sync yahan nahi: lock chhodne ke baad group commit mein (kai writers ek sync baantte hain).
        let group_commit = self.options.sync_mode == SyncMode::EveryWrite;
        let seq = ws.next_seq + 1;
        // Async write ne buffer seema paar kar di: lock chhodne ke baad khud sync karwana hai.
        let mut buffer_full = false;
        if group_commit {
            // Sirf encode + buffer mein; file mein likhna aur sync leader ka kaam hai. Pehle ka koi sticky error ho
            // to yahin (MemTable chhue bina) Err.
            let bytes = encode_record(record)?;
            let mut g = self.lock_group();
            if let Some(msg) = &g.err {
                return Err(sync_failed(msg));
            }
            g.pending.extend_from_slice(&bytes);
            g.appended = seq;
            if durability == Durability::Async {
                // Pehli bina-fsync Async write: syncer so raha ho to jagao, uski deadline yahin se shuru.
                if g.async_since.is_none() {
                    g.async_since = Some(Instant::now());
                    self.group_cv.notify_all();
                }
                buffer_full = g.pending.len() >= ASYNC_BUFFER_LIMIT;
            }
            drop(g);
            ws.group_bytes += bytes.len() as u64;
        } else {
            ws.wal.append(record)?;
        }
        ws.next_seq = seq;
        // Level ke hisaab se ginti (metrics).
        Metrics::inc(match durability {
            Durability::Strict => &self.ctx.metrics.strict_writes,
            Durability::Async => &self.ctx.metrics.async_writes,
        });
        ws.first_write.get_or_insert_with(Instant::now);
        // Hum `write` lock pakde hain, isliye jo MemTable abhi active hai wahi rotation tak active rahega.
        let state = self.snapshot();
        apply_record(&state.memtable, record);
        let full = state.memtable.approx_size() >= self.options.memtable_size_limit;
        let wal_limit = self.options.max_wal_bytes;
        let wal_full = wal_limit > 0 && ws.wal_bytes() >= wal_limit;
        if full || wal_full {
            if !full {
                Metrics::inc(&self.ctx.metrics.checkpoint_rotations);
            }
            // Likhna to ho chuka (WAL + MemTable). Rotation fail ho to is write ko Err nahi dete (wo jhooth hota),
            // balki Db ko fail-stop karte hain: aage ke writes Err denge.
            if let Err(e) = self.rotate(&mut ws) {
                self.set_error(&e);
            }
        }
        // Lock chhodo (doosre writers likh sakein); durable hone ka intezaar caller ka kaam hai.
        drop(ws);
        // Backpressure: disk se tez Async writers RAM ko bina seema na bharein.
        if buffer_full {
            self.wait_durable(seq)?;
        }
        Ok(seq)
    }

    fn lock_group(&self) -> MutexGuard<'_, Group> {
        self.group.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // `seq` tak ke records disk par pakke hone tak ruko. Koi leader nahi chal raha to khud leader bano.
    fn wait_durable(&self, seq: u64) -> Result<()> {
        let mut g = self.lock_group();
        loop {
            if let Some(msg) = &g.err {
                return Err(sync_failed(msg));
            }
            if g.synced >= seq {
                return Ok(());
            }
            if g.syncing {
                // Follower: leader ke sync ka intezaar (timeout: notification chhoot bhi jaaye to khud dekh lo).
                g = self.wait_group(g);
            } else {
                g = self.lead(g);
            }
        }
    }

    fn wait_group<'a>(&self, g: MutexGuard<'a, Group>) -> MutexGuard<'a, Group> {
        self.group_cv
            .wait_timeout(g, WAIT_SLICE)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    // Leader ka kaam: abhi tak ka `pending` ek write_all + ek sync_all se disk par. I/O ke dauran group lock chhoda
    // hota hai, to doosre writers agle batch mein daalte rehte hain. Error sticky `g.err` mein jaata hai.
    fn lead<'a>(&'a self, mut g: MutexGuard<'a, Group>) -> MutexGuard<'a, Group> {
        g.syncing = true;
        // Is batch ki Async writes ab leader ke zimme; aage aane wali nayi `async_since` banayengi.
        let async_since = g.async_since.take();
        let batch = std::mem::take(&mut g.pending);
        let target = g.appended;
        let handle = Arc::clone(&g.handle);
        drop(g);
        let result = (|| -> io::Result<()> {
            // `&File` par Write: handle append mode mein khula hai, to ye hamesha file ke aakhir par likhta hai.
            (&*handle).write_all(&batch)?;
            handle.sync_all()
        })();
        let mut g = self.lock_group();
        g.syncing = false;
        g.sync_calls += 1;
        match result {
            Ok(()) => {
                g.synced = g.synced.max(target);
                // Sabse purani Async write ko disk tak pahunchne mein kitna laga.
                if let Some(since) = async_since {
                    let lag = since.elapsed().as_millis() as u64;
                    g.async_lag_max_ms = g.async_lag_max_ms.max(lag);
                }
            }
            Err(e) => {
                let err = StorageError::Io(e);
                g.err = Some(err.to_string());
                self.set_error(&err);
            }
        }
        self.group_cv.notify_all();
        g
    }

    // `wisedb-walsync` ka loop: koi Async write padi ho to use `async_sync_ms` ke andar fsync karwao. Strict writes ka
    // leader beech mein sync kar de to Async bhi saath chali jaati hain (WAL ek hi sequence hai), tab yahan kaam nahi.
    fn syncer_loop(&self) {
        let interval = Duration::from_millis(self.options.async_sync_ms);
        let mut g = self.lock_group();
        while !self.shutdown.load(Ordering::SeqCst) {
            // Disk error sticky hai: aage sync karne ka matlab nahi.
            if g.err.is_some() {
                return;
            }
            let Some(since) = g.async_since else {
                // Kuch pending nahi: pehli Async write ya shutdown ka signal (ya timeout) aane tak so jao.
                g = self.wait_group(g);
                continue;
            };
            let left = interval.saturating_sub(since.elapsed());
            if !left.is_zero() {
                // Window abhi baaki: is beech aur writes isi batch mein judti hain.
                g = self
                    .group_cv
                    .wait_timeout(g, left.min(WAIT_SLICE))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            } else if g.syncing {
                // Koi leader pehle se chal raha hai: uske khatam hone ka intezaar.
                g = self.wait_group(g);
            } else {
                g = self.lead(g);
            }
        }
    }

    // Abhi tak ke saare records disk par pakke karo (caller `write` lock pakde hai, to naye records nahi aa rahe).
    fn drain(&self, ws: &mut WriteState) -> Result<()> {
        if self.options.sync_mode != SyncMode::EveryWrite {
            return ws.wal.sync();
        }
        let mut g = self.lock_group();
        while g.syncing {
            g = self.wait_group(g);
        }
        if g.pending.is_empty() && g.synced >= g.appended && g.err.is_none() {
            return Ok(());
        }
        let g = self.lead(g);
        match &g.err {
            Some(msg) => Err(sync_failed(msg)),
            None => Ok(()),
        }
    }

    // Active MemTable ko freeze karo, naya MemTable + naya WAL shuru karo, aur flusher ko jagao.
    // Caller `write` lock pakde hona chahiye.
    fn rotate(&self, ws: &mut WriteState) -> Result<()> {
        // Purana WAL disk par pakka karo: uske baad koi "ched" nahi rehna chahiye jab naya WAL shuru ho.
        // (Group commit mein pending records bhi: unhe purane WAL mein hi jaana hai.)
        self.drain(ws)?;
        let new_id = self.alloc_id();
        let new_wal = Wal::open(&wal_path(&self.dir, new_id), self.options.sync_mode)?;
        sync_dir(&self.dir)?;
        // Purana Wal yahin drop hota hai (file handle band), Windows par baad mein delete ho sake.
        let old_id = std::mem::replace(&mut ws.wal_id, new_id);
        let new_handle = Arc::new(new_wal.clone_file()?);
        drop(std::mem::replace(&mut ws.wal, new_wal));
        // Naya WAL khaali hai.
        ws.first_write = None;
        ws.group_bytes = 0;
        // Group commit: purana WAL upar sync ho chuka, to ab tak ke saare records durable; handle naye WAL ka.
        {
            let mut g = self.lock_group();
            g.handle = new_handle;
        }
        self.group_cv.notify_all();

        self.update_state(|current| {
            let mut immutables = Vec::with_capacity(current.immutables.len() + 1);
            immutables.push(Arc::new(ImmMem {
                mem: Arc::clone(&current.memtable),
                wal_id: old_id,
            }));
            immutables.extend(current.immutables.iter().cloned());
            LsmState {
                memtable: Arc::new(MemTable::new()),
                memtable_wal: new_id,
                immutables,
                ..current.clone()
            }
        });
        self.notify_flusher();
        Ok(())
    }

    // Sabse purana frozen MemTable SSTable mein flush karo. `true` agar kuch flush hua.
    // Sirf flusher thread isko chalata hai, isliye "sabse purana" hamesha wahi rehta hai.
    fn flush_oldest(&self) -> Result<bool> {
        let snapshot = self.snapshot();
        let Some(imm) = snapshot.immutables.last().cloned() else {
            return Ok(false);
        };
        let started = Instant::now();

        // 1. SSTable likho (tmp -> fsync -> rename) aur kholo.
        let id = self.alloc_id();
        let path = sst_path(&self.dir, id);
        write_memtable_with(&imm.mem, &path, self.options.sstable)?;
        let table = open_table(&self.dir, id, &self.ctx)?;
        let (entries, bytes) = (table.table.entry_count(), table.table.file_size());
        Metrics::add(&self.ctx.metrics.flush_bytes_written, bytes);

        // 2. Manifest: table jodo + wo WAL bekaar karo jinka data ab SSTable mein hai. `min_log` = bache hue
        //    sabse purane MemTable ka WAL. (Snapshot purana ho sakta hai, par tab bhi ye sirf kam-ya-barabar
        //    hota hai, isliye surakshit hai.)
        let min_log = snapshot
            .immutables
            .iter()
            .rev()
            .nth(1)
            .map_or(snapshot.memtable_wal, |next| next.wal_id);
        self.append_manifest(&VersionEdit {
            add_tables: vec![(id, 0)],
            remove_tables: Vec::new(),
            min_log: Some(min_log),
            next_file_id: Some(self.next_file_id.load(Ordering::SeqCst)),
            compact_pointers: Vec::new(),
        })?;

        // Counter state swap se PEHLE: `Db::flush()` ka waiter "immutables khaali" dekh kar laut jaata hai, aur wo state
        // swap ke baad hi khaali dikhta hai. Counter swap ke baad badhta to flush() ke turant baad `metrics().flushes`
        // purani (0) value dikha sakta tha (CI mein dikha bhi: metrics_count_operations). Manifest append commit-point hai.
        Metrics::inc(&self.ctx.metrics.flushes);

        // 3. State swap: naya table jodo aur immutable hatao, ek saath (readers ko beech ka haal nahi dikhta).
        self.update_state(|current| {
            let immutables = current
                .immutables
                .iter()
                .filter(|i| !Arc::ptr_eq(i, &imm))
                .cloned()
                .collect();
            let mut levels = current.levels.clone();
            // Naya flush L0 mein sabse aage (newest).
            levels[0].insert(0, table);
            LsmState {
                immutables,
                levels,
                ..current.clone()
            }
        });

        // Test hook: swap ho chuka, ab waiter chhoot sakte hain; flusher yahan ruka rehta hai (sirf tests mein).
        #[cfg(test)]
        self.run_after_swap_hook();

        // 4. Purana WAL hatao. Fail hua to bhi theek: manifest ke hisaab se wo bekaar hai, startup par hat jaayega.
        let _ = fs::remove_file(wal_path(&self.dir, imm.wal_id));
        self.notify_space();
        tracing::info!(
            table_id = id,
            entries,
            bytes,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "memtable SSTable mein flush hua"
        );
        Ok(true)
    }

    // Time-based checkpoint: MemTable ka data `max_wal_age_secs` se purana ho to kam hone par bhi freeze karo.
    // Sirf flusher bulata hai; wo kabhi jagah ka intezaar nahi karta (jagah wahi banata hai).
    fn checkpoint_if_due(&self) -> Result<()> {
        if self.options.max_wal_age_secs == 0 {
            return Ok(());
        }
        let age = Duration::from_secs(self.options.max_wal_age_secs);
        let mut ws = self.lock_write()?;
        let due = ws.first_write.is_some_and(|t| t.elapsed() >= age);
        let room = self.snapshot().immutables.len() < self.options.max_immutables.max(1);
        // Fail-stop ke baad naya WAL banana bekaar hai.
        if !due || !room || self.check_error().is_err() {
            return Ok(());
        }
        self.rotate(&mut ws)?;
        Metrics::inc(&self.ctx.metrics.checkpoint_rotations);
        Ok(())
    }

    // Flusher thread ka loop: sirf flush (aur checkpoint). Compaction `compactor_loop` mein, taaki wo flush na roke.
    fn flusher_loop(&self) {
        loop {
            // Jitne frozen MemTables hain sab flush karo.
            loop {
                if self.shutdown.load(Ordering::SeqCst) {
                    return;
                }
                let flushed = self.checkpoint_if_due().and_then(|()| self.flush_oldest());
                match flushed {
                    // Naya L0 table: compaction threads ko batao.
                    Ok(true) => self.notify_compactors(),
                    Ok(false) => break,
                    Err(e) => {
                        // Fail-stop: error yaad rakho (writes ab Err denge) aur thread ruk jaaye.
                        // Data surakshit hai: WAL abhi bhi maujood hai.
                        self.set_error(&e);
                        return;
                    }
                }
            }
            // Kaam khatam: signal ka intezaar. Check lock ke andar hota hai, isliye signal chhootta nahi.
            let guard = self
                .flush_lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self.shutdown.load(Ordering::SeqCst) {
                return;
            }
            if !self.snapshot().immutables.is_empty() {
                continue;
            }
            let _ = self.flush_cv.wait_timeout(guard, FLUSH_IDLE);
        }
    }

    // `wisedb-compact-N` ka loop: jab tak picker kaam de, karo; phir signal ka intezaar.
    fn compactor_loop(&self) {
        while !self.shutdown.load(Ordering::SeqCst) {
            match self.compact(false, false) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => {
                    self.set_error(&e);
                    return;
                }
            }
            let mut pending = self
                .compact_pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // Flag lock ke andar dekha jaata hai, isliye upar ke check aur yahan ke beech ka signal nahi chhootta.
            if !*pending && !self.shutdown.load(Ordering::SeqCst) {
                pending = self
                    .compact_cv
                    .wait_timeout(pending, COMPACT_IDLE)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            *pending = false;
        }
    }

    // Key ki sabse nayi entry: MemTable -> immutables -> L0.
    fn get_entry(&self, key: &[u8]) -> Result<Option<Entry>> {
        let state = self.snapshot();
        if let Some(entry) = state.memtable.get(key) {
            return Ok(Some(entry));
        }
        for imm in &state.immutables {
            if let Some(entry) = imm.mem.get(key) {
                return Ok(Some(entry));
            }
        }
        // Error ko aage nahi nikalte (neeche ki purani table se jawab dena galat hota).
        for table in &state.levels[0] {
            if let Some(entry) = table.table.get(key)? {
                return Ok(Some(entry));
            }
        }
        // L1 se neeche, upar se: har level mein binary search se wo ek table jiski range mein key ho sakti hai.
        for level in &state.levels[1..] {
            if let Some(t) = level.get(first_reaching(level, key)) {
                if table_first(t) <= key {
                    if let Some(entry) = t.table.get(key)? {
                        return Ok(Some(entry));
                    }
                }
            }
        }
        Ok(None)
    }

    // Picker se job lo aur use merge karo. `force` = L0 ko trigger ke bina bhi L1 mein; `full` = saari levels ki saari
    // tables dobara likho (GC ke liye: filter naye watermark se purane versions tab hi hata sakta hai jab table
    // compaction mein shamil ho). `true` agar kuch compact hua.
    //
    // Tombstones aur dabe hue purane versions tabhi **gayab** hote hain jab output ke neeche kisi level mein us key ka
    // data na ho (bottommost): warna wahan ki purani value "zinda" ho jaati.
    fn compact(&self, force: bool, full: bool) -> Result<bool> {
        let mut pointers = self.compaction.lock().map_err(|_| poisoned("compaction"))?;
        let snapshot = self.snapshot();
        let filter = self
            .filter
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let picker = Arc::clone(&self.picker.read().unwrap_or_else(PoisonError::into_inner));
        // Filter laga ho to range failao: boundary ki logical key ke saare versions saath aayein.
        let expand = |lo: &[u8], hi: &[u8]| match &filter {
            Some(f) => f.expand_range(lo, hi),
            None => (lo.to_vec(), hi.to_vec()),
        };
        let job = picker.pick(&PickInput {
            levels: snapshot.levels.iter().map(|l| table_metas(l)).collect(),
            force,
            full,
            expand: &expand,
            pointers: &pointers,
        });
        let Some(job) = job else {
            return Ok(false);
        };
        let inputs = job_inputs(&snapshot, &job, &expand)?;
        let output_level = job.output_level as usize;
        // Sabse upar wali level jisse kuch liya gaya.
        let source_level = inputs.iter().position(|l| !l.is_empty()).unwrap_or(0);
        let removed: Vec<u64> = inputs.iter().flatten().map(|t| t.id).collect();
        let input_bytes: u64 = inputs.iter().flatten().map(|t| t.table.file_size()).sum();
        // Agli baar isi level ki agli file: aaj ki aakhri key yaad rakho.
        let pointer = (source_level > 0 && !full)
            .then(|| inputs[source_level].iter().map(|t| table_last(t)).max())
            .flatten()
            .map(|key| (source_level as u32, key.to_vec()));
        // Output ke neeche ki levels (bottommost check), aur unme pehli wali "grandparent".
        let lower = &snapshot.levels[output_level + 1..];
        // Trivial move: agli level mein overlap hi nahi, to file dobara likhe bina manifest mein level badal do. Sabse
        // neeche jaate waqt nahi (tab rewrite se tombstones aur purane versions hatte hain).
        let moved = !full
            && source_level > 0
            && source_level + 1 == output_level
            && inputs[output_level].is_empty()
            && lower.iter().any(|l| !l.is_empty())
            && self.grandparent_overlap(&inputs[source_level], lower) <= self.grandparent_limit();
        let started = Instant::now();

        let mut outputs: Vec<Arc<TableHandle>> = Vec::new();
        if moved {
            outputs.extend(inputs[source_level].iter().cloned());
        } else {
            // Sources nayi se purani: L0 ki har table alag (newest pehle), phir har level ek lazy iterator.
            let mut sources: Vec<Box<dyn Iterator<Item = EntryResult>>> = Vec::new();
            for t in &inputs[0] {
                sources.push(Box::new(SsTable::iter_owned(&t.table)));
            }
            for level in inputs[1..].iter().filter(|l| !l.is_empty()) {
                // Ek level ki files key order mein hain: ek ke baad ek, zaroorat par hi kholo.
                let tables = level.clone();
                sources.push(Box::new(
                    tables
                        .into_iter()
                        .flat_map(|t| SsTable::iter_owned(&t.table)),
                ));
            }
            // Merge karke naye tables likho. Error aaye to adhoori outputs hata do; inputs ko chhua nahi gaya.
            let written =
                self.write_compaction_outputs(sources, filter.as_deref(), lower, &mut outputs);
            if !matches!(written, Ok(true)) {
                for t in &outputs {
                    let _ = fs::remove_file(sst_path(&self.dir, t.id));
                }
                // `Ok(false)` = Db band ho raha hai, kaam beech mein chhoda (inputs waise hi hain).
                return written;
            }
        }

        // Manifest: ek atomic edit "ye hatao, ye jodo". Iske baad hi state badalti hai.
        self.append_manifest(&VersionEdit {
            add_tables: outputs.iter().map(|t| (t.id, job.output_level)).collect(),
            remove_tables: removed.clone(),
            min_log: None,
            next_file_id: Some(self.next_file_id.load(Ordering::SeqCst)),
            compact_pointers: pointer.clone().into_iter().collect(),
        })?;
        if let Some((level, key)) = pointer {
            pointers.insert(level, key);
        }

        // Counter state swap se pehle (flush jaisi hi wajah): jo `compact()` ke baad ya state dekh kar intezaar kare use
        // purana count na dikhe. Manifest edit commit-point hai.
        if moved {
            Metrics::inc(&self.ctx.metrics.trivial_moves);
        } else {
            Metrics::inc(&self.ctx.metrics.compactions);
            let written_bytes = outputs.iter().map(|t| t.table.file_size()).sum();
            Metrics::add(&self.ctx.metrics.compaction_bytes_written, written_bytes);
        }

        // State swap. Is beech flusher ne naye L0 tables jode ho sakte hain (wo humare inputs se nayi hain):
        // sirf apne inputs hatao, baaki rakho.
        self.update_state(|current| {
            let mut levels: Levels = current
                .levels
                .iter()
                .map(|level| {
                    level
                        .iter()
                        .filter(|t| !removed.contains(&t.id))
                        .cloned()
                        .collect()
                })
                .collect();
            levels[output_level].extend(outputs.iter().cloned());
            levels[output_level].sort_by(|a, b| table_first(a).cmp(table_first(b)));
            LsmState {
                levels,
                ..current.clone()
            }
        });

        // Purani files hatao. Chal rahe readers ke paas `Arc` hai, wo apni file padh lete hain; file ka delete
        // fail ho to bhi theek: manifest mein nahi hai, startup par orphan ki tarah hat jaayegi.
        // L0 kam hua: stop trigger par ruke writers ko jagao.
        self.notify_space();
        let removed_count = removed.len();
        if !moved {
            // Trivial move ki file wahi rehti hai.
            for id in removed {
                let _ = fs::remove_file(sst_path(&self.dir, id));
            }
        }
        tracing::info!(
            source_level,
            output_level,
            inputs = removed_count,
            input_bytes,
            outputs = outputs.len(),
            moved,
            full,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "compaction poora hua"
        );
        Ok(true)
    }

    fn grandparent_limit(&self) -> u64 {
        (self.options.target_file_size as u64).saturating_mul(GRANDPARENT_LIMIT_FILES)
    }

    // `tables` ki range do level neeche (lower[0]) ke kitne bytes ko dhakti hai.
    fn grandparent_overlap(
        &self,
        tables: &[Arc<TableHandle>],
        lower: &[Vec<Arc<TableHandle>>],
    ) -> u64 {
        let Some(grand) = lower.first() else {
            return 0;
        };
        tables
            .iter()
            .flat_map(|t| {
                grand[first_reaching(grand, table_first(t))..]
                    .iter()
                    .take_while(|g| table_first(g) <= table_last(t))
            })
            .map(|g| g.table.file_size())
            .sum()
    }

    // Rate limiter se `bytes` ke I/O ki ijazat lo aur ginti rakho.
    fn charge_compaction(&self, bytes: u64) {
        Metrics::add(&self.ctx.metrics.compaction_bytes, bytes);
        let waited = self.limiter.acquire(bytes, &self.shutdown);
        Metrics::add(
            &self.ctx.metrics.compaction_throttle_micros,
            waited.as_micros() as u64,
        );
    }

    // Merge ka nateeja ~target_file_size ki files mein likho. `lower` = output level ke neeche ki levels: tombstone
    // aur merge operand ka faisla isi par tikta hai.
    // `Ok(false)` = shutdown ki wajah se beech mein chhoda.
    fn write_compaction_outputs(
        &self,
        sources: Vec<Box<dyn Iterator<Item = EntryResult>>>,
        filter: Option<&dyn CompactionFilter>,
        lower: &[Vec<Arc<TableHandle>>],
        outputs: &mut Vec<Arc<TableHandle>>,
    ) -> Result<bool> {
        // Limiter se chhote tukdon mein ijazat, har entry par lock nahi.
        let chunk = self.limiter.chunk();
        let mut unpaid = 0u64;
        let mut session: Option<Box<dyn CompactionSession>> = filter.map(|f| f.begin());
        let mut out = OutputWriter::new(self, filter, lower.first());
        // Neeche kuch hai hi nahi to har key bottommost: per-key check ki zaroorat nahi.
        let nothing_below = lower.iter().all(|l| l.is_empty());
        // Session se nikli, likhne ko tayyar entries (har chakkar mein khaali ho jaati hai).
        let mut ready: Vec<(Bytes, Entry)> = Vec::new();
        for item in MergeIterator::new(sources) {
            let (key, entry) = item?;
            if self.shutdown.load(Ordering::SeqCst) {
                return Ok(false);
            }
            let size = key.len() as u64
                + match &entry {
                    Entry::Put(value) => value.len() as u64,
                    Entry::Delete => 0,
                };
            // Padhne ka hisaab (hataayi gayi entries bhi disk se padhi gayi).
            unpaid = unpaid.saturating_add(size);
            if unpaid >= chunk {
                self.charge_compaction(std::mem::take(&mut unpaid));
            }
            // Kya neeche ki kisi level mein is logical key (saare versions) ka data ho sakta hai?
            let bottommost = nothing_below || {
                let (lo, hi) = match filter {
                    Some(f) => f.expand_range(&key, &key),
                    None => (key.to_vec(), key.to_vec()),
                };
                !any_overlap(lower, &lo, &hi)
            };
            // Upar ki layer (MVCC) ka niyam: purane versions hatao, merge operands ko fold karo (entry badal sakti hai).
            match session.as_mut() {
                Some(session) => session.process_leveled(&key, entry, bottommost, &mut ready)?,
                // Tombstone: shadow karne ko neeche kuch na bacha ho tabhi hatao.
                None if bottommost && matches!(entry, Entry::Delete) => {}
                None => ready.push((key, entry)),
            }
            unpaid = unpaid.saturating_add(out.write(&mut ready, outputs)?);
        }
        // Session ne koi entry roki ho (merge ka base nahi mila) to use nikaalo.
        if let Some(session) = session.as_mut() {
            session.finish(&mut ready)?;
        }
        unpaid = unpaid.saturating_add(out.write(&mut ready, outputs)?);
        self.charge_compaction(unpaid);
        self.finish_output(out.builder, outputs)?;
        Ok(true)
    }

    // Builder ko nayi file mein likho (khaali ho to kuch nahi) aur `outputs` mein jodo.
    fn finish_output(
        &self,
        builder: SsTableBuilder,
        outputs: &mut Vec<Arc<TableHandle>>,
    ) -> Result<()> {
        if builder.entry_count() == 0 {
            return Ok(());
        }
        let id = self.alloc_id();
        let path = sst_path(&self.dir, id);
        builder.finish(&path)?;
        // Kholne se pehle list mein dalna padega taaki open fail par bhi file hat sake: isliye pehle handle.
        match open_table(&self.dir, id, &self.ctx) {
            Ok(handle) => {
                outputs.push(handle);
                Ok(())
            }
            Err(e) => {
                let _ = fs::remove_file(path);
                Err(e)
            }
        }
    }
}

// Compaction ki output files: `target_file_size` ya grandparent overlap limit par nayi file, par ek logical key ke
// versions do files mein kabhi nahi bantte.
struct OutputWriter<'a> {
    inner: &'a Inner,
    filter: Option<&'a dyn CompactionFilter>,
    builder: SsTableBuilder,
    // Builder mein daali aakhri key.
    last: Option<Bytes>,
    // Output level ke neeche wali level ki tables; `next` tak gin li gayi.
    grand: &'a [Arc<TableHandle>],
    next: usize,
    // Abhi ki file ne grandparent ke kitne bytes dhake.
    overlapped: u64,
}

impl<'a> OutputWriter<'a> {
    fn new(
        inner: &'a Inner,
        filter: Option<&'a dyn CompactionFilter>,
        grand: Option<&'a Vec<Arc<TableHandle>>>,
    ) -> Self {
        Self {
            inner,
            filter,
            builder: SsTableBuilder::with_options(inner.options.sstable),
            last: None,
            grand: grand.map_or(&[][..], |g| &g[..]),
            next: 0,
            overlapped: 0,
        }
    }

    // `ready` ki entries builder mein daalo. Likhe gaye key+value bytes lautata hai.
    fn write(
        &mut self,
        ready: &mut Vec<(Bytes, Entry)>,
        outputs: &mut Vec<Arc<TableHandle>>,
    ) -> Result<u64> {
        let mut written = 0u64;
        for (key, entry) in ready.drain(..) {
            // Is key se peeche reh gayi grandparent files ab is output file ke overlap mein gino.
            while let Some(g) = self.grand.get(self.next) {
                if table_last(g) >= &key[..] {
                    break;
                }
                if self.last.is_some() {
                    self.overlapped += g.table.file_size();
                }
                self.next += 1;
            }
            let full = self.builder.estimated_size() >= self.inner.options.target_file_size
                || self.overlapped > self.inner.grandparent_limit();
            if full
                && self
                    .last
                    .as_ref()
                    .is_some_and(|l| !self.same_group(l, &key))
            {
                let next = SsTableBuilder::with_options(self.inner.options.sstable);
                let done = std::mem::replace(&mut self.builder, next);
                self.inner.finish_output(done, outputs)?;
                self.last = None;
                self.overlapped = 0;
            }
            self.builder.add(&key, &entry)?;
            // Likhne ka hisaab.
            written += key.len() as u64
                + match &entry {
                    Entry::Put(value) => value.len() as u64,
                    Entry::Delete => 0,
                };
            self.last = Some(key);
        }
        Ok(written)
    }

    // `key` (> `last`) usi logical key ka hai? (Bina filter ke har key alag.)
    fn same_group(&self, last: &[u8], key: &[u8]) -> bool {
        self.filter
            .is_some_and(|f| key <= &f.expand_range(last, last).1[..])
    }
}

// Picker ko dikhane ke liye tables ki jaankari.
fn table_metas(tables: &[Arc<TableHandle>]) -> Vec<TableMeta<'_>> {
    tables
        .iter()
        .map(|t| TableMeta {
            id: t.id,
            first: table_first(t),
            last: table_last(t),
            bytes: t.table.file_size(),
        })
        .collect()
}

// Picker ke faisle ko snapshot ke handles mein badlo (level-wise, level ka apna order), aur wo shartein jaancho jinke
// bina data galat ho jaata (dekho compaction.rs): galat job par Err, data chhue bina.
fn job_inputs(state: &LsmState, job: &CompactionJob, expand: &ExpandRange<'_>) -> Result<Levels> {
    let bad =
        |why: &str| StorageError::Corruption(format!("compaction picker ka job galat: {why}"));
    let output = job.output_level as usize;
    if output == 0 || output >= state.levels.len() {
        return Err(bad("output level seema se bahar"));
    }
    let chosen = |t: &&Arc<TableHandle>| job.inputs.contains(&t.id);
    let inputs: Levels = state
        .levels
        .iter()
        .enumerate()
        .map(|(n, level)| {
            // Output se neeche ki tables chuni hi nahi ja sakti (ginti mismatch se pakda jaata hai).
            let level = if n <= output { &level[..] } else { &[] };
            level.iter().filter(chosen).cloned().collect()
        })
        .collect();
    if inputs.iter().map(Vec::len).sum::<usize>() != job.inputs.len() || job.inputs.is_empty() {
        return Err(bad("anjaan, dohraya gaya ya output se neeche ka table id"));
    }
    // L0 newest pehle hai: chune hue tables uska aakhri (sabse purana) hissa hone chahiye.
    let oldest = &state.levels[0][state.levels[0].len() - inputs[0].len()..];
    if !oldest.iter().zip(&inputs[0]).all(|(a, b)| a.id == b.id) {
        return Err(bad("L0 ke sabse purane tables nahi chune"));
    }
    // Upar se neeche: ab tak chune data ki range ko chhoone wali koi table is level mein bahar nahi rehni chahiye.
    let (mut lo, mut hi): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    for (n, level) in state.levels.iter().enumerate().take(output + 1) {
        for t in &inputs[n] {
            lo = Some(lo.map_or(table_first(t), |k| k.min(table_first(t))));
            hi = Some(hi.map_or(table_last(t), |k| k.max(table_last(t))));
        }
        // L0 upar "sabse purana hissa" wali shart se dhaka hai.
        if let (true, Some(lo), Some(hi)) = (n > 0, lo, hi) {
            let (lo, hi) = expand(lo, hi);
            let left_out = |t: &Arc<TableHandle>| {
                !job.inputs.contains(&t.id) && table_last(t) >= &lo[..] && table_first(t) <= &hi[..]
            };
            if level.iter().any(left_out) {
                return Err(bad("overlap karti table chhoot gayi"));
            }
        }
    }
    Ok(inputs)
}

/// LSM key-value engine: crash-safe, background flush aur compaction ke saath.
pub struct Db {
    inner: Arc<Inner>,
    // Flusher aur compaction threads; drop par join hote hain.
    workers: Vec<JoinHandle<()>>,
}

// Background thread. Panic hua to bhi error record karo, warna backpressure mein ruke writers hamesha wait karte.
fn spawn_worker(inner: &Arc<Inner>, name: String, run: fn(&Inner)) -> io::Result<JoinHandle<()>> {
    let worker = Arc::clone(inner);
    let label = name.clone();
    std::thread::Builder::new().name(name).spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&worker)));
        if outcome.is_err() {
            worker.set_error(&StorageError::Corruption(format!(
                "{label} thread panic ho gaya"
            )));
        }
    })
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db")
            .field("dir", &self.inner.dir)
            .finish_non_exhaustive()
    }
}

impl Db {
    /// `dir` mein database kholta hai, har write par fsync ke saath (sabse surakshit mode).
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_options(dir, DbOptions::default())
    }

    /// `dir` mein database kholta hai, `sync_mode` ke saath (baaki settings default).
    pub fn open_with(dir: impl AsRef<Path>, sync_mode: SyncMode) -> Result<Self> {
        Self::open_with_options(
            dir,
            DbOptions {
                sync_mode,
                ..DbOptions::default()
            },
        )
    }

    /// `dir` mein database kholta hai, apni settings ke saath.
    ///
    /// Startup ke kadam: directory lock; manifest replay; live SSTables kholna; bekaar/adhoori files hatana;
    /// bache hue WAL replay karke L0 SSTable mein flush karna; naya WAL shuru karna; flusher aur compaction
    /// threads chalana.
    pub fn open_with_options(dir: impl AsRef<Path>, options: DbOptions) -> Result<Self> {
        // Galat settings par shuru mein hi saaf error (config se aayi values bhi yahin check hoti hain).
        options.validate()?;
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;
        let lock = acquire_lock(&dir)?;
        let (mut manifest, mstate) = Manifest::open(&dir)?;
        manifest.set_limit(options.max_manifest_bytes);
        // Saari tables ke beech ek hi block cache.
        let cache = (options.block_cache_bytes > 0)
            .then(|| Arc::new(BlockCache::new(options.block_cache_bytes)));
        let ctx = TableCtx {
            cache,
            metrics: Arc::new(Metrics::default()),
        };

        // Directory mein padi files gino: ids aur adhoori (.tmp) files.
        let mut sst_ids = BTreeSet::new();
        let mut wal_ids = BTreeSet::new();
        for entry in fs::read_dir(&dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.ends_with(".tmp") {
                // Crash mein adhoori likhi file: hamesha bekaar.
                let _ = fs::remove_file(dir.join(&name));
            } else if let Some(id) = parse_id(&name, ".sst") {
                sst_ids.insert(id);
            } else if let Some(id) = parse_id(&name, ".wal") {
                wal_ids.insert(id);
            }
        }
        // Id kabhi dobara use nahi hona chahiye: manifest ka number aur dikhti files, dono se aage.
        let max_seen = sst_ids
            .iter()
            .chain(wal_ids.iter())
            .copied()
            .max()
            .unwrap_or(0);
        let next_file_id = AtomicU64::new(mstate.next_file_id.max(max_seen + 1).max(1));

        // Manifest ke live tables kholo (newest = sabse bada id, pehle). Koi gayab/kharab ho to open fail:
        // chupchaap data chhod dena galat hoga.
        let deepest = mstate.tables.values().copied().max().unwrap_or(0);
        if deepest > MAX_LEVEL {
            return Err(StorageError::Corruption(format!(
                "manifest mein level {deepest} hai (seema {MAX_LEVEL})"
            )));
        }
        // `max_levels` ghata kar kholne par bhi gehra data padha jaata hai.
        let mut levels: Levels = vec![Vec::new(); options.max_levels.max(deepest as usize + 1)];
        for (&id, &level) in mstate.tables.iter().rev() {
            levels[level as usize].push(open_table(&dir, id, &ctx)?);
        }
        // L1 se neeche har level key order mein, aur overlap nahi hona chahiye (warna lookup galat jawab dega).
        for (n, level) in levels.iter_mut().enumerate().skip(1) {
            level.sort_by(|a, b| table_first(a).cmp(table_first(b)));
            if level.iter().any(|t| t.table.first_key().is_none()) {
                return Err(StorageError::Corruption(format!(
                    "L{n} mein khaali table hai"
                )));
            }
            if level
                .windows(2)
                .any(|w| table_last(&w[0]) >= table_first(&w[1]))
            {
                return Err(StorageError::Corruption(format!(
                    "L{n} tables overlap kar rahi hain"
                )));
            }
        }
        // Manifest mein na hone wali SSTable orphan hai (flush ke beech crash). Uska data WAL mein abhi bhi hai.
        for id in sst_ids.difference(&mstate.tables.keys().copied().collect()) {
            let _ = fs::remove_file(sst_path(&dir, *id));
        }

        // WAL replay: `min_log` se chhote bekaar hain, baaki ko usi order mein MemTable mein chalao.
        let recovered = MemTable::new();
        let mut replayed_wals = Vec::new();
        for &id in &wal_ids {
            let path = wal_path(&dir, id);
            if id < mstate.min_log {
                let _ = fs::remove_file(path);
                continue;
            }
            for record in &replay_prefix(&path)?.records {
                apply_record(&recovered, record);
            }
            replayed_wals.push(id);
        }

        let replayed_count = replayed_wals.len();
        let new_wal_id = next_file_id.fetch_add(1, Ordering::SeqCst);
        if !replayed_wals.is_empty() {
            // Recovered data ko seedha L0 SSTable bana do (LevelDB ki tarah), taaki purane WAL hat sakein
            // aur aadha-adhoora tukda kabhi naye WAL ke saath na mile.
            let mut edit = VersionEdit {
                min_log: Some(new_wal_id),
                ..VersionEdit::default()
            };
            if !recovered.is_empty() {
                let id = next_file_id.fetch_add(1, Ordering::SeqCst);
                write_memtable_with(&recovered, &sst_path(&dir, id), options.sstable)?;
                levels[0].insert(0, open_table(&dir, id, &ctx)?);
                edit.add_tables.push((id, 0));
            }
            edit.next_file_id = Some(next_file_id.load(Ordering::SeqCst));
            manifest.append(&edit)?;
            for id in replayed_wals {
                let _ = fs::remove_file(wal_path(&dir, id));
            }
        }

        let wal = Wal::open(&wal_path(&dir, new_wal_id), options.sync_mode)?;
        sync_dir(&dir)?;
        tracing::info!(
            dir = %dir.display(),
            l0_tables = levels[0].len(),
            tables = levels.iter().map(Vec::len).sum::<usize>(),
            recovered_wals = replayed_count,
            "wisedb khula"
        );

        let inner = Arc::new(Inner {
            dir,
            options,
            state: RwLock::new(Arc::new(LsmState {
                memtable: Arc::new(MemTable::new()),
                memtable_wal: new_wal_id,
                immutables: Vec::new(),
                levels,
            })),
            group: Mutex::new(Group {
                pending: Vec::new(),
                appended: 0,
                synced: 0,
                syncing: false,
                sync_calls: 0,
                handle: Arc::new(wal.clone_file()?),
                err: None,
                async_since: None,
                async_lag_max_ms: 0,
            }),
            group_cv: Condvar::new(),
            write: Mutex::new(WriteState {
                wal,
                wal_id: new_wal_id,
                next_seq: 0,
                first_write: None,
                group_bytes: 0,
            }),
            space_cv: Condvar::new(),
            flush_lock: Mutex::new(()),
            flush_cv: Condvar::new(),
            manifest: Mutex::new(manifest),
            ctx,
            compaction: Mutex::new(mstate.compact_pointers),
            compact_pending: Mutex::new(false),
            compact_cv: Condvar::new(),
            picker: RwLock::new(Arc::new(LeveledPicker {
                l0_trigger: options.l0_compaction_trigger.max(1),
                l1_bytes: options.l1_bytes,
                multiplier: options.level_multiplier,
                max_levels: options.max_levels,
            })),
            limiter: RateLimiter::new(options.compaction_rate_bytes),
            filter: RwLock::new(None),
            next_file_id,
            shutdown: AtomicBool::new(false),
            bg_error: Mutex::new(None),
            _lock: lock,
            #[cfg(test)]
            after_swap_hook: Mutex::new(None),
        });
        // `Db` pehle: beech mein koi spawn fail ho to Drop baaki threads band kar de.
        let mut db = Self {
            inner,
            workers: Vec::new(),
        };
        db.workers.push(spawn_worker(
            &db.inner,
            "wisedb-flush".into(),
            Inner::flusher_loop,
        )?);
        // Background fsync sirf group-commit mode mein chahiye (baaki modes ka apna sync niyam hai).
        if options.sync_mode == SyncMode::EveryWrite {
            db.workers.push(spawn_worker(
                &db.inner,
                "wisedb-walsync".into(),
                Inner::syncer_loop,
            )?);
        }
        for n in 1..=options.compaction_threads {
            db.workers.push(spawn_worker(
                &db.inner,
                format!("wisedb-compact-{n}"),
                Inner::compactor_loop,
            )?);
        }
        Ok(db)
    }

    /// Cache, memtables aur SSTable metadata ke RAM bytes (snapshot par; koi I/O nahi).
    pub fn memory_usage(&self) -> StorageMemory {
        let state = self.inner.snapshot();
        let mem = |m: &MemTable| m.approx_size() + m.len() * MEM_ENTRY_OVERHEAD;
        StorageMemory {
            block_cache: self.inner.ctx.cache.as_ref().map_or(0, |c| c.size_bytes()),
            memtables: mem(&state.memtable)
                + state.immutables.iter().map(|i| mem(&i.mem)).sum::<usize>(),
            table_meta: state
                .levels
                .iter()
                .flatten()
                .map(|t| t.table.meta_bytes())
                .sum(),
        }
    }

    /// Block cache ki abhi ki capacity (bytes); cache band ho to 0.
    pub fn block_cache_capacity(&self) -> usize {
        self.inner.ctx.cache.as_ref().map_or(0, |c| c.capacity())
    }

    /// Block cache ki capacity badlo (memory dabav mein ghatao, baad mein wapas). Cache band ho to kuch nahi.
    pub fn set_block_cache_capacity(&self, bytes: usize) {
        if let Some(c) = &self.inner.ctx.cache {
            c.set_capacity(bytes);
        }
    }

    /// WAL ko abhi disk par pakka karta hai (`SyncMode::OsDecides` / `EveryN` mein haath se durability ke liye).
    pub fn sync(&self) -> Result<()> {
        let mut ws = self.inner.lock_write()?;
        self.inner.drain(&mut ws)
    }

    /// `write_batch` jaisa, par `SyncMode::EveryWrite` mein fsync ka intezaar kiye bina lautta hai. Lautaya hua ticket
    /// [`Db::wait_durable`] ko do. Tab tak data MemTable mein (padha ja sakta hai) hai par disk par pakka NAHI: caller use
    /// ack na kare. Khaali batch par ticket `0` (hamesha durable).
    pub fn write_batch_deferred(&self, batch: WriteBatch) -> Result<u64> {
        self.write_batch_deferred_with(batch, Durability::Strict)
    }

    /// `write_batch_deferred`, durability level ke saath. `Async` ticket ka `wait_durable` zaroori nahi: background
    /// thread use `async_sync_ms` ke andar fsync karta hai.
    pub fn write_batch_deferred_with(
        &self,
        batch: WriteBatch,
        durability: Durability,
    ) -> Result<u64> {
        // Khaali batch: kuch likhna nahi, to intezaar bhi nahi.
        if batch.is_empty() {
            return Ok(0);
        }
        Metrics::inc(&self.inner.ctx.metrics.batches);
        Metrics::add(&self.inner.ctx.metrics.batch_ops, batch.len() as u64);
        self.inner.append(&WalRecord::Batch(batch), durability)
    }

    /// `write_batch` jaisa, apne durability level ke saath: `Strict` fsync tak rukta hai, `Async` turant lautta hai.
    pub fn write_batch_with(&self, batch: WriteBatch, durability: Durability) -> Result<()> {
        // Khaali batch par WAL mein record likhna bekaar hai.
        if batch.is_empty() {
            return Ok(());
        }
        Metrics::inc(&self.inner.ctx.metrics.batches);
        Metrics::add(&self.inner.ctx.metrics.batch_ops, batch.len() as u64);
        self.inner.write(&WalRecord::Batch(batch), durability)
    }

    /// `ticket` tak ke saare records disk par pakke hone tak ruko (zaroorat ho to khud fsync leader bano; ek fsync tab
    /// tak ke saare pending records le jaata hai). `EveryWrite` ke alawa modes mein turant lautta hai.
    pub fn wait_durable(&self, ticket: u64) -> Result<()> {
        // EveryN / OsDecides mein ack ka wada fsync par nahi tika.
        if self.inner.options.sync_mode != SyncMode::EveryWrite {
            return Ok(());
        }
        self.inner.wait_durable(ticket)
    }

    /// Is ticket tak ke records durable hain. `EveryWrite` ke alawa modes mein `u64::MAX` (intezaar ki cheez nahi).
    pub fn durable_ticket(&self) -> u64 {
        if self.inner.options.sync_mode != SyncMode::EveryWrite {
            return u64::MAX;
        }
        self.inner.lock_group().synced
    }

    /// Active MemTable ko freeze karke SSTable mein flush karta hai aur flush hone tak ruka rehta hai.
    ///
    /// Zaroori nahi (WAL pehle se data bacha raha hai), par recovery chhoti karne ya band karne se pehle kaam aata hai.
    pub fn flush(&self) -> Result<()> {
        let inner = &self.inner;
        let mut ws = inner.lock_write()?;
        inner.check_error()?;
        // Khaali MemTable ka SSTable nahi banta.
        if !inner.snapshot().memtable.is_empty() {
            inner.rotate(&mut ws)?;
        }
        // Saare frozen MemTables flush hone tak ruko.
        loop {
            inner.check_error()?;
            if inner.snapshot().immutables.is_empty() {
                return Ok(());
            }
            ws = inner.wait_space(ws)?;
        }
    }

    // Sirf tests: compaction picker badlo (jaise compaction "rokne" ke liye).
    #[cfg(test)]
    pub(crate) fn set_picker(&self, picker: Arc<dyn CompactionPicker>) {
        *self
            .inner
            .picker
            .write()
            .unwrap_or_else(PoisonError::into_inner) = picker;
    }

    // Sirf tests: score wali ek compaction abhi isi thread par. `false` = koi level bhari nahi.
    #[cfg(test)]
    pub(crate) fn compact_step(&self) -> Result<bool> {
        self.inner.compact(false, false)
    }

    // Sirf tests: manifest ka agla rewrite `point` par "crash" kare.
    #[cfg(test)]
    pub(crate) fn crash_next_manifest_rewrite(&self, point: crate::manifest::CrashPoint) {
        self.inner
            .manifest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .crash_next_rewrite(point);
    }

    // Sirf tests: flusher state swap ke baad `hook` chalayega (use rok kar race ko deterministic banate hain).
    #[cfg(test)]
    pub(crate) fn set_after_swap_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self
            .inner
            .after_swap_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(hook);
    }

    /// Counters ki tasveer: kitne puts/gets/flushes/compactions hue, Bloom aur block cache ne kitna bachaya.
    pub fn metrics(&self) -> MetricsSnapshot {
        let mut snapshot = self.inner.ctx.metrics.snapshot();
        if let Some(cache) = &self.inner.ctx.cache {
            snapshot.block_cache_hits = cache.hits();
            snapshot.block_cache_misses = cache.misses();
            snapshot.block_cache_evictions = cache.evictions();
            snapshot.block_cache_insert_retries = cache.insert_retries();
        }
        let g = self.inner.lock_group();
        snapshot.group_syncs = g.sync_calls;
        // Abhi ka lag: sabse purani bina-fsync Async write ki umar.
        snapshot.async_lag_ms = g
            .async_since
            .map_or(0, |since| since.elapsed().as_millis() as u64);
        snapshot.async_lag_max_ms = g.async_lag_max_ms;
        snapshot
    }

    /// Abhi ki haalat ka saar.
    pub fn stats(&self) -> DbStats {
        let state = self.inner.snapshot();
        DbStats {
            memtable_bytes: state.memtable.approx_size(),
            immutable_memtables: state.immutables.len(),
            l0_table_ids: state.levels[0].iter().map(|t| t.id).collect(),
            l1_table_ids: state.levels[1].iter().map(|t| t.id).collect(),
            level_table_ids: state
                .levels
                .iter()
                .map(|l| l.iter().map(|t| t.id).collect())
                .collect(),
            level_bytes: state
                .levels
                .iter()
                .map(|l| l.iter().map(|t| t.table.file_size()).sum())
                .collect(),
            group_syncs: self.inner.lock_group().sync_calls,
        }
    }

    /// Poora compaction: **saari** levels ki saari tables merge karke sabse gehri bhari level (kam se kam L1) mein dobara
    /// likhta hai (L0 khaali ho tab bhi).
    ///
    /// Compaction filter (jaise MVCC GC) naye watermark se jo purane versions ab hata sakta hai, unhe hatane ka
    /// tareeka. Mehnga hai (poora data dobara likhta hai), isliye kabhi-kabhi ke liye.
    pub fn compact_all(&self) -> Result<()> {
        self.inner.check_error()?;
        self.inner.compact(true, true).map(|_| ())
    }

    /// Compaction ke dauran entries chhantne ka niyam lagata hai (jaise MVCC ka purane versions hatana).
    pub fn set_compaction_filter(&self, filter: Arc<dyn CompactionFilter>) {
        *self
            .inner
            .filter
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(filter);
    }

    /// L0 ki saari tables ko abhi L1 mein compact karta hai (trigger ka intezaar nahi) aur khatam hone tak ruka rehta hai.
    /// L1 lakshya se bada ho jaaye to aage ki levels background thread sambhalta hai.
    ///
    /// Pehle `flush` nahi hota: sirf disk par pahunch chuka data compact hota hai.
    pub fn compact(&self) -> Result<()> {
        self.inner.check_error()?;
        self.inner.compact(true, false)?;
        // L1 bhar gaya ho to background ko turant jagao.
        self.inner.notify_compactors();
        Ok(())
    }
}

impl Drop for Db {
    // Background threads ko roko aur unka intezaar karo: uske baad file handles band hain (Windows par zaroori).
    // Bache frozen MemTables flush nahi hote, par unka data WAL mein hai aur agle open par wapas aa jaata hai.
    // Chalti compaction beech mein chhod di jaati hai (uski adhoori files hata di jaati hain).
    fn drop(&mut self) {
        self.inner.shutdown.store(true, Ordering::SeqCst);
        self.inner.notify_flusher();
        self.inner.notify_compactors();
        // Syncer ko bhi jagao (lock ke andar notify, warna "check ke baad, wait se pehle" wala signal kho sakta).
        {
            let _g = self.inner.lock_group();
            self.inner.group_cv.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
        // Saaf band hote waqt bache hue Async records disk par: sirf crash mein hi wo kho sakte hain.
        let g = self.inner.lock_group();
        if !g.pending.is_empty() && g.err.is_none() {
            drop(self.inner.lead(g));
        }
    }
}

impl Engine for Db {
    fn put(&self, key: Key, value: Value) -> Result<()> {
        Metrics::inc(&self.inner.ctx.metrics.puts);
        self.inner
            .write(&WalRecord::Put { key, value }, Durability::Strict)
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>> {
        let metrics = &self.inner.ctx.metrics;
        Metrics::inc(&metrics.gets);
        // Tombstone (Delete) ka matlab "nahi mila", aur neeche dekhna bhi nahi.
        let found = match self.inner.get_entry(key)? {
            Some(Entry::Put(value)) => Some(value),
            Some(Entry::Delete) | None => None,
        };
        if found.is_some() {
            Metrics::inc(&metrics.get_hits);
        }
        Ok(found)
    }

    fn delete(&self, key: Key) -> Result<()> {
        Metrics::inc(&self.inner.ctx.metrics.deletes);
        self.inner
            .write(&WalRecord::Delete { key }, Durability::Strict)
    }

    fn scan(&self, start: &[u8], end: &[u8]) -> Result<ScanIter<'_>> {
        // Lazy k-way merge: har layer ek sorted source hai, nayi se purani order mein
        // (active MemTable, immutables, L0 tables, phir L1, L2 ...). Same key par nayi layer jeet-ti hai.
        // Sources `Arc` rakhte hain, isliye iterator `Db` ko borrow nahi karta aur flush/swap se nahi tootta.
        // Note: MemTable cursor live hai, to scan chalte waqt hui nayi writes dikh sakti hain
        // (snapshot isolation nahi; wo Week 2 ke MVCC mein aayega).
        Metrics::inc(&self.inner.ctx.metrics.scans);
        let state = self.inner.snapshot();
        let mut sources: Vec<Box<dyn Iterator<Item = EntryResult>>> = Vec::new();
        sources.push(Box::new(
            MemTableCursor::new(Arc::clone(&state.memtable), start, end).map(Ok),
        ));
        for imm in &state.immutables {
            sources.push(Box::new(
                MemTableCursor::new(Arc::clone(&imm.mem), start, end).map(Ok),
            ));
        }
        for handle in &state.levels[0] {
            sources.push(Box::new(SsTable::range_owned(&handle.table, start, end)));
        }
        // L1 se neeche har level ka ek "level iterator": sirf [start, end) wali files, aur file tabhi kholo jab pichhli
        // khatam ho (ek level mein ek key kai files mein nahi hoti).
        for level in &state.levels[1..] {
            let tables: Vec<Arc<TableHandle>> = level[first_reaching(level, start)..]
                .iter()
                .take_while(|t| table_first(t) < end)
                .cloned()
                .collect();
            if tables.is_empty() {
                continue;
            }
            let (start, end) = (start.to_vec(), end.to_vec());
            sources.push(Box::new(
                tables
                    .into_iter()
                    .flat_map(move |t| SsTable::range_owned(&t.table, &start, &end)),
            ));
        }
        // Tombstones yahin hatate hain; error aage pass hota hai.
        let live = MergeIterator::new(sources).filter_map(|item| match item {
            Ok((key, Entry::Put(value))) => Some(Ok((key, value))),
            Ok((_, Entry::Delete)) => None,
            Err(e) => Some(Err(e)),
        });
        Ok(Box::new(live))
    }

    fn write_batch(&self, batch: WriteBatch) -> Result<()> {
        // Khaali batch par WAL mein record likhna bekaar hai.
        if batch.is_empty() {
            return Ok(());
        }
        Metrics::inc(&self.inner.ctx.metrics.batches);
        Metrics::add(&self.inner.ctx.metrics.batch_ops, batch.len() as u64);
        self.inner
            .write(&WalRecord::Batch(batch), Durability::Strict)
    }
}
