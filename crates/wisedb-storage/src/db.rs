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
//! # Column families (Day 49-50)
//! Har family (family.rs) ka apna MemTable, immutables, levels aur compaction; **WAL sabka ek**, to kai families wala
//! batch ek hi record hai (atomic). Ek family freeze hoti hai to naya WAL shuru hota hai; purana WAL tabhi hatta hai jab
//! **saari** families ka us tak ka data SSTable mein ho (`min_log` = sab ka minimum). Manifest har family ka apna log
//! number bhi rakhta hai, taaki replay us family mein flush ho chuka data dobara na daale (warna compaction se fold /
//! saaf hua data purane records se bigad jaata).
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

mod checkpoint;
#[cfg(test)]
mod nowal_tests;

pub use checkpoint::{
    Checkpoint, CheckpointCut, CheckpointFile, PreparedInstall, StagedCheckpoint,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::batch::{BatchOp, WriteBatch};
use crate::cache::BlockCache;
use crate::compaction::{
    drop_job, runs_of, tombstone_job, CompactionJob, CompactionPicker, ExpandRange, ExpiryRule,
    JobKind, LeveledPicker, PickInput, SizeTieredPicker, TableMeta, TimeWindowPicker,
};
use crate::engine::{Engine, Key, ScanIter, Value};
use crate::error::{Result, StorageError};
use crate::family::{
    leveled_base_bytes, prefix_end, CompactionStrategy, FamilyStats, Routes, DEFAULT_FAMILY,
};
use crate::filter::{CompactionFilter, CompactionSession, EntryClass};
use crate::fsutil::sync_dir;
use crate::manifest::{FamilyDef, FamilyEdit, Manifest, ManifestState, TableFamily, VersionEdit};
use crate::memtable::{Entry, MemTable, MemTableCursor};
use crate::merge::{EntryResult, MergeIterator};
use crate::metrics::{Metrics, MetricsSnapshot};
use crate::rate_limiter::RateLimiter;
use crate::sstable::{
    write_memtable_classified, write_memtable_with, SsTableBuilder, SsTableOptions,
};
use crate::sstable_reader::SsTable;
use crate::timers::{Lap, Spot};
use crate::wal::{encode_record, replay_prefix, Durability, SyncMode, Wal, WalRecord};
use bytes::Bytes;

/// Directory lock file ka naam.
const LOCK_FILE: &str = "LOCK";
/// Ye file batati hai ki folder kabhi `wal_disabled` ke saath khula tha (dekho [`Db::needs_external_log`]).
const NO_WAL_MARKER: &str = "NOWAL";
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
/// Kai families hon to saare active MemTables milkar itne `memtable_size_limit` se bade na hon (warna har family apni
/// limit tak RAM le leti).
const TOTAL_MEMTABLE_FACTOR: usize = 4;
/// Size-tiered / time-window mein files nahi "runs" jamti hain (wo normal hai), isliye L0 brake itne guna door.
const UNIVERSAL_STALL_FACTOR: usize = 3;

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
    /// Async fsync `async_sync_ms` se itne milliseconds se zyada late ho (disk atki ho) to naye `Async` writers khud
    /// durable hone tak rukte hain (backpressure). Isse crash mein ja sakne wale saare acked writes ek dusre ke
    /// `async_sync_ms + async_max_late_ms` ke andar ke hote hain, fsync kitna bhi dheema ho. Default 100; 0 = band.
    pub async_max_late_ms: u64,
    /// Group commit delay (Postgres ke `commit_delay` jaisa): `Strict` leader fsync se itne microseconds pehle rukta hai
    /// taaki aur commits usi fsync mein aa jaayein. Sirf tab jab kam se kam `commit_siblings` records fsync ke baaki
    /// hon. Default 200; 0 = band (decision 0062). Sirf `SyncMode::EveryWrite` mein. Ms-wale fsync par naapa gaya hai;
    /// bahut tez disk (fsync < 1 ms) par 0 rakh kar tulna karo.
    pub commit_delay_us: u64,
    /// `commit_delay_us` tabhi lagta hai jab itne ya zyada records fsync ke intezaar mein hon. Default 4.
    pub commit_siblings: u64,
    /// Is Db ka apna WAL band (Day 69): writes sirf MemTable mein jaate hain, aur [`Db::sync`] = [`Db::flush`].
    /// Crash (ya bina flush band karne) par aakhri flush ke baad ka **sab** data jaata hai, isliye sirf tab jab upar koi
    /// durable log ho jisse use dobara chalaya ja sake (cluster mein Raft log). Har flush saari families ko ek saath
    /// manifest ke ek edit mein daalta hai, to bacha data hamesha writes ka ek poora prefix hota hai. Config file se set
    /// nahi hota (decision 0068). Default `false`.
    #[serde(skip)]
    pub wal_disabled: bool,
    /// Kul levels, L0 samet (7 = L0..L6). Default 7. Pehle se isse gehra data ho to wo waise hi padha jaata hai.
    pub max_levels: usize,
    /// L1 ka lakshya size (bytes); isse bada ho to compaction data L2 mein bhejti hai. Default 64 MiB.
    pub l1_bytes: u64,
    /// L2 se har level pichhle se itne guna bada. Default 10.
    pub level_multiplier: u64,
    /// Time-window family ka default window (seconds), jab table ne apna na bataya ho. Default 86400 (ek din).
    pub twcs_window_secs: u64,
    /// Kisi SSTable mein tombstone + expired entries itne percent se zyada hon to use score ka intezaar kiye bina
    /// compact karo. Default 20; 0 = band (poori-expired file ka drop phir bhi chalta hai).
    pub tombstone_ratio_percent: u32,
    /// Upar wala trigger sirf itne seconds se purani file par. Default 600.
    pub tombstone_min_age_secs: u64,
}

impl DbOptions {
    // Stall ki asli seemayein (slowdown, stop): compaction `len > trigger` par hi chalti hai, to brake usse pehle
    // nahi lagna chahiye (stop <= trigger hota to writes hamesha ke liye atak jaate).
    // Group commit (fsync baantna) sirf `EveryWrite` + WAL chalu ho tab.
    fn group_commit(&self) -> bool {
        self.sync_mode == SyncMode::EveryWrite && !self.wal_disabled
    }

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
            async_max_late_ms: 100,
            commit_delay_us: 200,
            commit_siblings: 4,
            wal_disabled: false,
            max_levels: 7,
            l1_bytes: 64 * 1024 * 1024,
            level_multiplier: 10,
            twcs_window_secs: 86_400,
            tombstone_ratio_percent: 20,
            tombstone_min_age_secs: 600,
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

// Ek family ka frozen MemTable aur wo WAL jinme uska data hai.
#[derive(Debug)]
struct ImmMem {
    mem: Arc<MemTable>,
    family: u32,
    // Sabse purana WAL jisme is MemTable ka data hai (usse aage ke WAL abhi chahiye).
    first_wal: u64,
    // Freeze ke waqt shuru hua naya WAL: flush ka order.
    end_wal: u64,
}

// Ek khuli SSTable, uski file id, aur data ki umar.
#[derive(Debug)]
struct TableHandle {
    id: u64,
    table: Arc<SsTable>,
    // Data kitna naya (bada = naya). Universal families mein same age = ek sorted run.
    age: u64,
    // Disk par kab aaya (unix seconds): time window isi se.
    time: u64,
    // Ye file kab bani / kholi gayi (tombstone compaction ki umar). Manifest mein nahi.
    created: u64,
}

// Family ki wo cheezein jo state swap ke aar-paar wahi rehti hain.
#[derive(Debug, Default)]
struct FamilyCtl {
    // Is family ki ek waqt par ek hi compaction. Andar round-robin pointers: level -> pichhli compaction ki aakhri key.
    compaction: Mutex<BTreeMap<u32, Vec<u8>>>,
    flush_bytes: AtomicU64,
    compaction_bytes: AtomicU64,
    compactions: AtomicU64,
}

// Ek column family ki abhi ki haalat.
#[derive(Clone, Debug)]
struct FamilyState {
    strategy: CompactionStrategy,
    // Active MemTable: writes yahin jaate hain.
    memtable: Arc<MemTable>,
    // Frozen MemTables, newest pehle.
    immutables: Vec<Arc<ImmMem>>,
    // `levels[0]` = L0 SSTables, newest pehle. `levels[n]` (n >= 1, sirf leveled): keys ke hisaab se sorted aur **ek
    // dusre se overlap nahi karte**, isliye ek key ke liye har level mein zyada se zyada ek table.
    levels: Levels,
    ctl: Arc<FamilyCtl>,
}

impl FamilyState {
    fn new(strategy: CompactionStrategy, levels: usize) -> Self {
        Self {
            strategy,
            memtable: Arc::new(MemTable::new()),
            immutables: Vec::new(),
            levels: vec![Vec::new(); levels],
            ctl: Arc::default(),
        }
    }

    // Kuch bhi data hai?
    fn is_empty(&self) -> bool {
        self.memtable.is_empty()
            && self.immutables.is_empty()
            && self.levels.iter().all(Vec::is_empty)
    }
}

// Db ka ek "snapshot": reader isko clone karke (sasta, sirf Arcs) bina lock ke padhta hai.
// Badlav hamesha poora naya `LsmState` banakar ek jhatke mein swap hota hai.
#[derive(Clone, Debug)]
struct LsmState {
    // Family id -> haalat. Default (0) hamesha hota hai.
    families: BTreeMap<u32, Arc<FamilyState>>,
    // Key prefix -> family.
    routes: Arc<Routes>,
}

impl LsmState {
    // `id` ki family; routes sirf maujooda families ki taraf ishaara karte hain, warna default.
    fn family(&self, id: u32) -> &FamilyState {
        self.families
            .get(&id)
            .unwrap_or_else(|| &self.families[&DEFAULT_FAMILY])
    }

    // Ek family ki haalat badal kar naya state.
    fn with_family(&self, id: u32, change: impl FnOnce(&mut FamilyState)) -> Self {
        let mut next = self.clone();
        if let Some(family) = next.families.get_mut(&id) {
            // Copy-on-write: purane snapshot wale readers ko kuch nahi badalta.
            change(Arc::make_mut(family));
        }
        next
    }

    // Record kin families ko likhta hai.
    fn touched(&self, record: &WalRecord) -> Vec<u32> {
        // Koi route nahi: sirf default (har key dekhne ki zaroorat nahi).
        if self.routes.is_empty() {
            return vec![DEFAULT_FAMILY];
        }
        let mut ids = Vec::new();
        for_each_op(record, |key, _| {
            let id = self.routes.route(key);
            if !ids.contains(&id) {
                ids.push(id);
            }
        });
        ids
    }

    // Saari live tables.
    fn tables(&self) -> impl Iterator<Item = &Arc<TableHandle>> {
        self.families
            .values()
            .flat_map(|f| f.levels.iter().flatten())
    }

    fn immutable_count(&self) -> usize {
        self.families.values().map(|f| f.immutables.len()).sum()
    }
}

// Background compaction ka chuna hua kaam: (family, job, us family ka compaction lock).
type Candidate<'a> = (u32, CompactionJob, MutexGuard<'a, BTreeMap<u32, Vec<u8>>>);

// Har level ki tables.
type Levels = Vec<Vec<Arc<TableHandle>>>;

// Ek family ke active (bina freeze wale) data ki jaankari.
#[derive(Clone, Copy, Debug)]
struct Active {
    // Sabse purana WAL jisme ye data hai.
    first_wal: u64,
    // Pehle write ka waqt (time checkpoint).
    since: Instant,
}

// Sirf writer ke paas rehne wali cheezein (ek waqt par ek writer).
#[derive(Debug)]
struct WriteState {
    wal: Wal,
    wal_id: u64,
    // Is write ka sequence number (group commit mein "kahan tak durable" batane ke liye).
    next_seq: u64,
    // Sirf wo families jinka active MemTable khaali nahi.
    active: BTreeMap<u32, Active>,
    // Purane WAL jo abhi hate nahi: id -> bytes.
    sealed: BTreeMap<u64, u64>,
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
    // Chal rahe fsync wale batch ki sabse purani Async write ka waqt: wo bhi abhi durable nahi.
    inflight_since: Option<Instant>,
    // Ab tak ka sabse bada "Async append -> fsync poora" antar, milliseconds.
    async_lag_max_ms: u64,
}

impl Group {
    // Sabse purani Async write jo abhi disk par pakki nahi (chal rahe batch ki pehle, warna pending wali).
    fn oldest_unsynced(&self) -> Option<Instant> {
        self.inflight_since.or(self.async_since)
    }
}

// Saare threads (writers, readers, flusher) ki saanjhi cheezein.
struct Inner {
    dir: PathBuf,
    options: DbOptions,
    // Snapshot ka pointer. Lock sirf pointer padhne/badalne ke liye, padhai ke dauran nahi.
    state: RwLock<Arc<LsmState>>,
    // Writers ka lock: WAL append + MemTable apply + rotation ek saath, taaki WAL order = apply order.
    write: Mutex<WriteState>,
    // Kitne writers apna record WAL mein daal kar `write` lock chhod chuke par MemTable mein abhi daal rahe hain (0061).
    // Sirf `write` lock ke andar badhta hai; `settle` iske 0 hone ka intezaar karta hai.
    inserting: AtomicUsize,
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
    // "Naya L0 table aaya" ka signal compaction threads ko (flag taaki signal na chhoote).
    compact_pending: Mutex<bool>,
    compact_cv: Condvar,
    // Sirf tests: har family ke liye picker ki jagah ye (`None` = strategy wala picker).
    picker: RwLock<Option<Arc<dyn CompactionPicker>>>,
    // Sirf tests: nakli ghadi (unix seconds, 0 = asli).
    #[cfg(test)]
    clock: AtomicU64,
    // Compaction I/O ki limit.
    limiter: RateLimiter,
    // Upar ki layer (MVCC) ka compaction niyam, agar laga ho.
    filter: RwLock<Option<Arc<dyn CompactionFilter>>>,
    // WAL aur SSTable dono ke liye ek hi id ginti.
    next_file_id: AtomicU64,
    // Db band ho raha hai.
    shutdown: AtomicBool,
    // Day 68: poora data badla ja raha hai (checkpoint install): chalti compaction apna kaam chhod de.
    installing: AtomicBool,
    // Day 68: flusher apne ek kaam ke dauran pakde rehta hai; install ise lekar flush ko beech mein aane se rokta hai.
    flush_gate: Mutex<()>,
    // Day 68: checkpoint jin SSTables ko abhi link kar raha hai (unka delete talta hai).
    pins: Arc<checkpoint::FilePins>,
    // Background kaam fail hua to pehla error yahan; uske baad writes band (fail-stop).
    bg_error: Mutex<Option<String>>,
    // Directory ka exclusive lock (drop par chhootta hai).
    _lock: File,
    // Sirf tests: group flush ko pehli SSTable ke baad "crash" karao.
    #[cfg(test)]
    crash_flush: AtomicBool,
    // Sirf tests: flush ke state swap ke TURANT baad flusher ko yahan rok kar race ko deterministic banane ke liye.
    #[cfg(test)]
    after_swap_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    // Sirf tests: leader ke fsync se theek pehle chalta hai (atki hui disk banane ke liye).
    #[cfg(test)]
    before_sync_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    // Sirf tests: `write` lock chhodne ke baad, MemTable insert se theek pehle.
    #[cfg(test)]
    before_insert_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    // Sirf tests: checkpoint install ko is kadam par "crash" karao.
    #[cfg(test)]
    install_crash: Mutex<Option<checkpoint::InstallCrash>>,
}

// Jab tak zinda, ginti mein ek zyada (panic par bhi wapas).
struct CountGuard<'a>(&'a AtomicUsize);

impl<'a> CountGuard<'a> {
    fn enter(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for CountGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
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

// Record ke har op par `f(key, value)`; `None` value = delete. Usi order mein, taaki aakhri op jeete.
fn for_each_op(record: &WalRecord, mut f: impl FnMut(&Bytes, Option<&Bytes>)) {
    match record {
        WalRecord::Put { key, value } => f(key, Some(value)),
        WalRecord::Delete { key } => f(key, None),
        WalRecord::Batch(batch) => {
            for op in batch.iter() {
                match op {
                    BatchOp::Put { key, value } => f(key, Some(value)),
                    BatchOp::Delete { key } => f(key, None),
                }
            }
        }
    }
}

// Ek op MemTable par. Live write aur replay dono yahi use karte hain, isliye "jo likha wahi replay hua".
fn apply_op(memtable: &MemTable, key: &Bytes, value: Option<&Bytes>) {
    match value {
        Some(value) => memtable.put(key.clone(), value.clone()),
        None => memtable.delete(key.clone()),
    }
}

// Record ke saare ops apni-apni family ke MemTable mein; size pehle hi gina ja chuka hai (`MemTable::reserve`).
fn insert_record(state: &LsmState, record: &WalRecord) {
    for_each_op(record, |key, value| {
        let entry = value.map_or(Entry::Delete, |v| Entry::Put(v.clone()));
        let family = state.family(state.routes.route(key));
        family.memtable.insert_counted(key.clone(), entry);
    });
}

// Unix seconds (time window ke liye). Ghadi 1970 se pehle ho to 0.
fn wall_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// Universal family ka L0: naya run pehle, run ke andar key order.
fn sort_runs(tables: &mut [Arc<TableHandle>]) {
    tables.sort_by(|a, b| {
        b.age
            .cmp(&a.age)
            .then_with(|| table_first(a).cmp(table_first(b)))
    });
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
fn open_table(
    dir: &Path,
    id: u64,
    ctx: &TableCtx,
    age: u64,
    time: u64,
    created: u64,
) -> Result<Arc<TableHandle>> {
    let path = sst_path(dir, id);
    if !path.exists() {
        return Err(StorageError::Corruption(format!(
            "manifest ke hisaab se {} honi chahiye, par nahi mili",
            path.display()
        )));
    }
    Ok(Arc::new(TableHandle {
        id,
        age,
        time,
        created,
        table: Arc::new(
            match &ctx.cache {
                Some(cache) => SsTable::open_cached(&path, Arc::clone(cache), id)?,
                None => SsTable::open(&path)?,
            }
            .with_metrics(Arc::clone(&ctx.metrics)),
        ),
    }))
}

// Manifest ki state se har family ki tables kholo aur jaancho (startup, aur checkpoint install dono yahi use karte hain).
fn load_families(
    dir: &Path,
    mstate: &ManifestState,
    ctx: &TableCtx,
    max_levels: usize,
) -> Result<(BTreeMap<u32, FamilyState>, Routes)> {
    // Manifest ke live tables kholo (newest = sabse bada id, pehle). Koi gayab/kharab ho to open fail:
    // chupchaap data chhod dena galat hoga.
    let deepest = mstate.tables.values().copied().max().unwrap_or(0);
    if deepest > MAX_LEVEL {
        return Err(StorageError::Corruption(format!(
            "manifest mein level {deepest} hai (seema {MAX_LEVEL})"
        )));
    }
    // `max_levels` ghata kar kholne par bhi gehra data padha jaata hai.
    let depth = max_levels.max(deepest as usize + 1);
    let mut families = BTreeMap::new();
    families.insert(
        DEFAULT_FAMILY,
        FamilyState::new(CompactionStrategy::Leveled, depth),
    );
    let mut routes = Vec::new();
    for def in mstate.families.values() {
        if def.id == DEFAULT_FAMILY {
            return Err(StorageError::Corruption(
                "manifest mein default family ki paribhasha".into(),
            ));
        }
        routes.extend(def.prefixes.iter().map(|p| (p.clone(), def.id)));
        families.insert(def.id, FamilyState::new(def.strategy, depth));
    }
    let routes = Routes::new(routes);
    for (&id, &level) in mstate.tables.iter().rev() {
        let meta = mstate.table_families.get(&id).copied();
        let n = meta.map_or(DEFAULT_FAMILY, |m| m.family);
        let family = families.get_mut(&n).ok_or_else(|| {
            StorageError::Corruption(format!("table {id} anjaani family {n} ki hai"))
        })?;
        if level > 0 && !family.strategy.is_leveled() {
            return Err(StorageError::Corruption(format!(
                "family {n} leveled nahi, par table {id} level {level} par hai"
            )));
        }
        let (age, time) = meta.map_or((id, 0), |m| (m.age, m.time));
        let table = open_table(dir, id, ctx, age, time, wall_secs())?;
        family.levels[level as usize].push(table);
    }
    // L1 se neeche har level key order mein, aur overlap nahi hona chahiye (warna lookup galat jawab dega).
    for family in families.values_mut() {
        if !family.strategy.is_leveled() {
            sort_runs(&mut family.levels[0]);
        }
        for (n, level) in family.levels.iter_mut().enumerate().skip(1) {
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
    }
    // Compaction pointers apni apni family mein.
    for (n, family) in &mut families {
        let pointers = if *n == DEFAULT_FAMILY {
            mstate.compact_pointers.clone()
        } else {
            mstate
                .family_pointers
                .range((*n, 0)..=(*n, u32::MAX))
                .map(|(&(_, level), key)| (level, key.clone()))
                .collect()
        };
        family.ctl = Arc::new(FamilyCtl {
            compaction: Mutex::new(pointers),
            ..FamilyCtl::default()
        });
    }
    Ok((families, routes))
}

fn level_ids(family: &FamilyState) -> Vec<Vec<u64>> {
    family
        .levels
        .iter()
        .map(|l| l.iter().map(|t| t.id).collect())
        .collect()
}

fn level_bytes(family: &FamilyState) -> Vec<u64> {
    family
        .levels
        .iter()
        .map(|l| l.iter().map(|t| t.table.file_size()).sum())
        .collect()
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
    // Sirf tests: fsync se pehle wala hook (group lock chhoota hua hai).
    #[cfg(test)]
    fn run_before_sync_hook(&self) {
        let hook = self
            .before_sync_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(h) = hook {
            h();
        }
    }

    // Sirf tests: WAL mein pahunch chuka, MemTable mein abhi nahi.
    #[cfg(test)]
    fn run_before_insert_hook(&self) {
        let hook = self
            .before_insert_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(h) = hook {
            h();
        }
    }

    // Lock ke bahar chal rahe saare MemTable inserts poore hone do. Caller `write` lock pakde hai, to naye shuru nahi
    // ho sakte; aur insert karne wala koi lock nahi maangta, to ye hamesha khatam hota hai (aam taur par microseconds).
    //
    // MemTable freeze karne ya "is prefix mein data hai?" dekhne se pehle zaroori: warna record frozen (shayad flush ho
    // chuke) MemTable mein girta aur uska WAL mit jaata, yaani data gum.
    fn settle(&self, _ws: &MutexGuard<'_, WriteState>) {
        while self.inserting.load(Ordering::SeqCst) != 0 {
            std::thread::yield_now();
        }
    }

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

    // SSTable file hatao. Fail ho to bhi theek: manifest mein nahi hai, startup par orphan ki tarah hat jaayegi. Kisi
    // checkpoint ne pakdi ho to delete uske chhodne par hota hai.
    fn remove_sst(&self, id: u64) {
        if !self.pins.defer(id) {
            let _ = fs::remove_file(sst_path(&self.dir, id));
        }
    }

    // Family ka compaction state; family (install ke baad) rahi hi na ho to `None`.
    fn ctl_of(&self, id: u32) -> Option<Arc<FamilyCtl>> {
        self.snapshot()
            .families
            .get(&id)
            .map(|f| Arc::clone(&f.ctl))
    }

    // Lock milne ke baad: kya `ctl` ab bhi is family ka hai? Checkpoint install saari families badal deta hai, tab
    // purana lock naye data ki raksha nahi karta.
    fn ctl_current(&self, id: u32, ctl: &Arc<FamilyCtl>) -> bool {
        self.ctl_of(id).is_some_and(|now| Arc::ptr_eq(&now, ctl))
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

    // Abhi ka waqt (unix seconds).
    fn now_secs(&self) -> u64 {
        #[cfg(test)]
        {
            let fake = self.clock.load(Ordering::SeqCst);
            if fake != 0 {
                return fake;
            }
        }
        wall_secs()
    }

    // Family ka picker (tests ka override ho to wahi).
    fn picker(&self, strategy: CompactionStrategy) -> Arc<dyn CompactionPicker> {
        if let Some(p) = self
            .picker
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            return Arc::clone(p);
        }
        let o = &self.options;
        // Itne se zyada runs hon to size-tiered bucket ke bina bhi merge (stall stop se pehle).
        let max_runs = o.stall_limits().0.saturating_mul(2);
        match strategy {
            CompactionStrategy::Leveled => Arc::new(LeveledPicker {
                l0_trigger: o.l0_compaction_trigger.max(1),
                l1_bytes: o.l1_bytes,
                multiplier: o.level_multiplier,
                max_levels: o.max_levels,
            }),
            CompactionStrategy::SizeTiered => Arc::new(SizeTieredPicker { max_runs }),
            CompactionStrategy::TimeWindow { window_secs } => Arc::new(TimeWindowPicker {
                window_secs,
                max_runs,
            }),
        }
    }

    // Family kitni peeche hai: (ginti, slowdown seema, stop seema). Leveled mein L0 files; size-tiered mein runs;
    // time-window mein har window ke ek run se **zyada** wale runs (band windows ka jamna normal hai).
    fn backlog(&self, family: &FamilyState) -> (usize, usize, usize) {
        let (slowdown, stop) = self.options.stall_limits();
        let l0 = &family.levels[0];
        let factor = UNIVERSAL_STALL_FACTOR;
        match family.strategy {
            CompactionStrategy::Leveled => (l0.len(), slowdown, stop),
            // Files kam hain to runs ginne ki zaroorat hi nahi.
            _ if l0.len() < slowdown.saturating_mul(factor) => (
                0,
                slowdown.saturating_mul(factor),
                stop.saturating_mul(factor),
            ),
            strategy => {
                let metas = table_metas(l0);
                let runs = runs_of(&metas);
                let count = match strategy {
                    CompactionStrategy::TimeWindow { window_secs } => {
                        let picker = TimeWindowPicker {
                            window_secs,
                            max_runs: 0,
                        };
                        runs.len() - picker.windows(&runs).len()
                    }
                    _ => runs.len(),
                };
                (
                    count,
                    slowdown.saturating_mul(factor),
                    stop.saturating_mul(factor),
                )
            }
        }
    }

    // Jis family mein ye write ja rahi hai wo peeche ho to is write ko thoda rok do, taaki compaction ko pakadne ka
    // mauka mile. Lock ke BAHAR, taaki flush/checkpoint na rukein. Stop trigger wala intezaar `write` ke andar hota hai.
    fn slow_down_if_needed(&self, record: &WalRecord) {
        let state = self.snapshot();
        let slow = state.touched(record).into_iter().any(|id| {
            let (count, slowdown, stop) = self.backlog(state.family(id));
            count >= slowdown && count < stop
        });
        if slow {
            let started = Instant::now();
            std::thread::sleep(Duration::from_micros(self.options.l0_slowdown_micros));
            Metrics::inc(&self.ctx.metrics.write_slowdowns);
            self.add_stall(started);
        }
    }

    // Is write ke baad kaun si families freeze hon. Doosra hissa: kya koi MemTable size se bhara (warna checkpoint).
    fn freeze_plan(&self, ws: &WriteState, state: &LsmState, touched: &[u32]) -> (Vec<u32>, bool) {
        let limit = self.options.memtable_size_limit;
        let mut freeze: Vec<u32> = touched
            .iter()
            .copied()
            .filter(|&id| state.family(id).memtable.approx_size() >= limit)
            .collect();
        let full = !freeze.is_empty();
        let wal_limit = self.options.max_wal_bytes;
        let current = ws.wal_bytes();
        if wal_limit > 0 && current >= wal_limit {
            // Size checkpoint: sab freeze, taaki WAL chhota rahe.
            freeze = ws.active.keys().copied().collect();
        } else if wal_limit > 0 && current + ws.sealed.values().sum::<u64>() >= wal_limit {
            // Kam likhne wali family purane WAL pakde baithi hai: usi ko freeze karo taaki wo hat sakein.
            let oldest = ws.active.values().map(|a| a.first_wal).min();
            for (&id, a) in &ws.active {
                if a.first_wal < ws.wal_id && Some(a.first_wal) == oldest && !freeze.contains(&id) {
                    freeze.push(id);
                }
            }
        }
        // Saari families milkar RAM ki seema se bahar: sabse bada MemTable freeze.
        if state.families.len() > 1 {
            let size = |id: &u32| state.family(*id).memtable.approx_size();
            let total: usize = ws.active.keys().map(size).sum();
            if total >= limit.saturating_mul(TOTAL_MEMTABLE_FACTOR) {
                let biggest = ws.active.keys().max_by_key(|id| size(id)).copied();
                freeze.extend(biggest.filter(|id| !freeze.contains(id)));
            }
        }
        (freeze, full)
    }

    // Ek record likho aur (EveryWrite mein) durable hone tak ruko.
    fn write(&self, record: &WalRecord, durability: Durability) -> Result<()> {
        let seq = self.append(record, durability, false)?;
        // Sirf Strict write fsync ka intezaar karti hai; Async ko background syncer pakka karega.
        if durability == Durability::Strict && self.options.group_commit() {
            self.wait_durable(seq)?;
        }
        Ok(())
    }

    // Append hissa: backpressure -> WAL -> MemTable -> (bhar gaya to) rotate. EveryWrite mein fsync ka intezaar NAHI:
    // lautaya hua `seq` `wait_durable` ko do (commit pipeline isi se kai commits ek fsync mein daalta hai).
    //
    // `versions`: is record ki har key sirf isi record mein aa sakti hai (MVCC: key + commit ts). Tab MemTable insert
    // `write` lock ke bahar chalta hai, kai writers ek saath. Aam keys par nahi: ek hi key ke do writes ka MemTable order
    // WAL order se ulta ho jaata aur restart ke baad doosri value dikhti.
    fn append(&self, record: &WalRecord, durability: Durability, versions: bool) -> Result<u64> {
        let mut lap = Lap::start();
        self.slow_down_if_needed(record);
        lap.hit(Spot::SlowCheck);
        let group_commit = self.options.group_commit();
        // Encode + crc `write` lock se PEHLE: is record ke bytes kisi aur par nahi tike, to doosre writers kyun rukein.
        let bytes = if group_commit {
            encode_record(record)?
        } else {
            Vec::new()
        };
        lap.hit(Spot::Encode);
        let mut ws = self.lock_write()?;
        lap.hit(Spot::WsWait);
        // Flush ya compaction bahut peeche ho to yahin ruko, warna memory / L0 badhte jaayenge.
        let mut stalled: Option<Instant> = None;
        let mut counted_stop = false;
        // `write` lock ab record ke aakhir tak pakda hai (`wait_space` ke alawa), isliye loop se nikli state ka active
        // MemTable aur routes rotation tak wahi rehte hain.
        let (state, touched) = loop {
            self.check_error()?;
            let state = self.snapshot();
            // Sirf wo families maayne rakhti hain jinme ye write ja rahi hai.
            let (mut l0_full, mut imm_full) = (false, false);
            let touched = state.touched(record);
            for &id in &touched {
                let family = state.family(id);
                let (count, _, stop) = self.backlog(family);
                l0_full |= count >= stop;
                imm_full |= family.immutables.len() >= self.options.max_immutables.max(1);
            }
            if !l0_full && !imm_full {
                break (state, touched);
            }
            if l0_full && !counted_stop {
                counted_stop = true;
                Metrics::inc(&self.ctx.metrics.write_stops);
                // Compactor so raha ho to turant jagao.
                self.notify_compactors();
            }
            stalled.get_or_insert_with(Instant::now);
            lap.hit(Spot::StallCheck);
            ws = self.wait_space(ws)?;
            lap.hit(Spot::StallWait);
        };
        if let Some(started) = stalled {
            self.add_stall(started);
        }
        // WAL fail hua to `?` yahin lauta dega aur MemTable chhua bhi nahi jaayega.
        // EveryWrite mein sync yahan nahi: lock chhodne ke baad group commit mein (kai writers ek sync baantte hain).
        let seq = ws.next_seq + 1;
        // Async write ko khud sync karwana hai (buffer bhar gaya, ya fsync bahut late hai): lock chhodne ke baad.
        let mut must_wait = false;
        lap.hit(Spot::StallCheck);
        if group_commit {
            // Sirf buffer mein copy; file mein likhna aur sync leader ka kaam hai. Pehle ka koi sticky error ho
            // to yahin (MemTable chhue bina) Err.
            let mut g = self.lock_group();
            lap.hit(Spot::GroupWait);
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
                let buffer_full = g.pending.len() >= ASYNC_BUFFER_LIMIT;
                // Sabse purani bina-fsync write apni deadline se bahut aage: is write ka ack uske peeche mat jodo,
                // warna disk atke rehne tak loss window badhti hi rehti.
                let late = self.options.async_max_late_ms;
                let limit = Duration::from_millis(self.options.async_sync_ms.saturating_add(late));
                let too_late =
                    late > 0 && g.oldest_unsynced().is_some_and(|t| t.elapsed() >= limit);
                if too_late {
                    Metrics::inc(&self.ctx.metrics.async_backpressure);
                }
                must_wait = buffer_full || too_late;
            }
            drop(g);
            lap.hit(Spot::GroupHold);
            ws.group_bytes += bytes.len() as u64;
        } else if !self.options.wal_disabled {
            ws.wal.append(record)?;
        }
        ws.next_seq = seq;
        // Level ke hisaab se ginti (metrics).
        Metrics::inc(match durability {
            Durability::Strict => &self.ctx.metrics.strict_writes,
            Durability::Async => &self.ctx.metrics.async_writes,
        });
        let wal_id = ws.wal_id;
        for &id in &touched {
            ws.active.entry(id).or_insert_with(|| Active {
                first_wal: wal_id,
                since: Instant::now(),
            });
        }
        // Size pehle gino: freeze ka faisla is record samet ho, chahe insert lock ke bahar ho.
        for_each_op(record, |key, value| {
            let family = state.family(state.routes.route(key));
            family
                .memtable
                .reserve(key.len() + value.map_or(0, Bytes::len));
        });
        let (freeze, full) = self.freeze_plan(&ws, &state, &touched);
        lap.hit(Spot::FreezePlan);
        if versions && freeze.is_empty() {
            // Ginti lock ke ANDAR badhao: iske baad jo bhi lock le kar `settle` kare use ye insert dikhega. Caller ko
            // `seq` insert ke baad hi milta hai, isliye txn layer ka `applied` prefix adhoora record kabhi nahi dikhata.
            let inserting = CountGuard::enter(&self.inserting);
            drop(ws);
            lap.hit(Spot::WsUnlock);
            #[cfg(test)]
            self.run_before_insert_hook();
            insert_record(&state, record);
            drop(inserting);
            lap.hit(Spot::MemInsert);
            if must_wait {
                self.wait_durable(seq)?;
            }
            return Ok(seq);
        }
        insert_record(&state, record);
        lap.hit(Spot::MemInsert);
        if !freeze.is_empty() {
            if !full {
                Metrics::inc(&self.ctx.metrics.checkpoint_rotations);
            }
            // Likhna to ho chuka (WAL + MemTable). Rotation fail ho to is write ko Err nahi dete (wo jhooth hota),
            // balki Db ko fail-stop karte hain: aage ke writes Err denge.
            if let Err(e) = self.rotate(&mut ws, &freeze) {
                self.set_error(&e);
            }
            // `rotate` apna waqt khud ginta hai.
            lap.skip();
        }
        // Lock chhodo (doosre writers likh sakein); durable hone ka intezaar caller ka kaam hai.
        drop(ws);
        lap.hit(Spot::WsUnlock);
        // Backpressure: disk se tez Async writers RAM (ya loss window) ko bina seema na badhayein.
        if must_wait {
            self.wait_durable(seq)?;
        }
        Ok(seq)
    }

    fn lock_group(&self) -> MutexGuard<'_, Group> {
        self.group.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // `seq` tak ke records disk par pakke hone tak ruko. Koi leader nahi chal raha to khud leader bano.
    fn wait_durable(&self, seq: u64) -> Result<()> {
        let mut lap = Lap::start();
        let mut g = self.lock_group();
        lap.hit(Spot::GroupWait);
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
                lap.hit(Spot::FollowWait);
            } else {
                g = self.delay_commit(g);
                g = self.lead(g);
                lap.skip();
            }
        }
    }

    // Commit delay (decision 0062): bheed ho to leader fsync se pehle thoda rukta hai, taaki aur writers isi batch mein
    // aa jaayein. Akela writer (`appended - synced` chhota) kabhi nahi rukta. `syncing = true` rakhte hain taaki
    // doosra koi leader na bane; `lead` use waise bhi `true` karta hai.
    fn delay_commit<'a>(&'a self, mut g: MutexGuard<'a, Group>) -> MutexGuard<'a, Group> {
        let delay = self.options.commit_delay_us;
        if delay == 0 || g.appended - g.synced < self.options.commit_siblings {
            return g;
        }
        g.syncing = true;
        drop(g);
        // `sleep` nahi: Windows par uska tick ~0.5 ms+ hai, humein microseconds chahiye.
        let until = Instant::now() + Duration::from_micros(delay);
        while Instant::now() < until {
            std::thread::yield_now();
        }
        self.lock_group()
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
        g.inflight_since = async_since;
        let batch = std::mem::take(&mut g.pending);
        let target = g.appended;
        let handle = Arc::clone(&g.handle);
        drop(g);
        #[cfg(test)]
        self.run_before_sync_hook();
        #[cfg(feature = "write-timers")]
        let (age, begun) = (async_since.map(|t| t.elapsed()), Instant::now());
        #[cfg(feature = "write-timers")]
        let wrote = std::cell::Cell::new(begun);
        let mut lap = Lap::start();
        let result = (|| -> io::Result<()> {
            // `&File` par Write: handle append mode mein khula hai, to ye hamesha file ke aakhir par likhta hai.
            (&*handle).write_all(&batch)?;
            lap.hit(Spot::LeadWrite);
            #[cfg(feature = "write-timers")]
            wrote.set(Instant::now());
            handle.sync_all()
        })();
        lap.hit(Spot::LeadSync);
        #[cfg(feature = "write-timers")]
        let synced_at = Instant::now();
        let mut g = self.lock_group();
        #[cfg(feature = "write-timers")]
        crate::timers::record_cycle(crate::timers::SyncCycle {
            background: std::thread::current().name() == Some("wisedb-walsync"),
            age_us: age.map_or(0, |a| a.as_micros() as u64),
            write_us: (wrote.get() - begun).as_micros() as u64,
            fsync_us: (synced_at - wrote.get()).as_micros() as u64,
            relock_us: synced_at.elapsed().as_micros() as u64,
            bytes: batch.len() as u64,
        });
        g.syncing = false;
        g.inflight_since = None;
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
        lap.hit(Spot::LeadPublish);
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
        // WAL band: disk par pakka karne ko kuch nahi (durability sirf flush se).
        if self.options.wal_disabled {
            return Ok(());
        }
        if self.options.sync_mode != SyncMode::EveryWrite {
            return ws.wal.sync();
        }
        let mut lap = Lap::start();
        let mut g = self.lock_group();
        while g.syncing {
            g = self.wait_group(g);
        }
        lap.hit(Spot::FollowWait);
        if g.pending.is_empty() && g.synced >= g.appended && g.err.is_none() {
            return Ok(());
        }
        let g = self.lead(g);
        match &g.err {
            Some(msg) => Err(sync_failed(msg)),
            None => Ok(()),
        }
    }

    // `ids` families ke active MemTables freeze karo, naya WAL shuru karo, aur flusher ko jagao. Baaki families ka
    // MemTable waisa hi (uska data purane WAL mein pakda rehta hai). Caller `write` lock pakde hona chahiye.
    fn rotate(&self, ws: &mut MutexGuard<'_, WriteState>, ids: &[u32]) -> Result<()> {
        if !ids.iter().any(|id| ws.active.contains_key(id)) {
            return Ok(());
        }
        // WAL ke bina har cut mein saari families: ek family akeli flush hoti to crash ke baad kisi batch (data + Raft
        // marker) ka aadha hissa bachta, aur koi WAL nahi jo baaki laaye.
        let all: Vec<u32>;
        let ids = if self.options.wal_disabled {
            all = ws.active.keys().copied().collect();
            &all[..]
        } else {
            ids
        };
        // Purana WAL disk par pakka karo: uske baad koi "ched" nahi rehna chahiye jab naya WAL shuru ho.
        // (Group commit mein pending records bhi: unhe purane WAL mein hi jaana hai.)
        self.drain(ws)?;
        // Jo MemTable freeze hoga usme ab koi naya insert na gire.
        self.settle(ws);
        let mut lap = Lap::start();
        let new_id = self.alloc_id();
        let new_wal = Wal::open(&wal_path(&self.dir, new_id), self.options.sync_mode)?;
        sync_dir(&self.dir)?;
        let bytes = ws.wal_bytes();
        // Purana Wal yahin drop hota hai (file handle band), Windows par baad mein delete ho sake.
        let old_id = std::mem::replace(&mut ws.wal_id, new_id);
        ws.sealed.insert(old_id, bytes);
        let new_handle = Arc::new(new_wal.clone_file()?);
        drop(std::mem::replace(&mut ws.wal, new_wal));
        // Naya WAL khaali hai.
        ws.group_bytes = 0;
        // Group commit: purana WAL upar sync ho chuka, to ab tak ke saare records durable; handle naye WAL ka.
        {
            let mut g = self.lock_group();
            g.handle = new_handle;
        }
        self.group_cv.notify_all();

        let frozen: Vec<(u32, Active)> = ids
            .iter()
            .filter_map(|&id| ws.active.remove(&id).map(|a| (id, a)))
            .collect();
        // Saari chuni hui families ek hi swap mein.
        self.update_state(|current| {
            let mut next = current.clone();
            for &(id, active) in &frozen {
                next = next.with_family(id, |family| {
                    let mem = std::mem::replace(&mut family.memtable, Arc::new(MemTable::new()));
                    family.immutables.insert(
                        0,
                        Arc::new(ImmMem {
                            mem,
                            family: id,
                            first_wal: active.first_wal,
                            end_wal: new_id,
                        }),
                    );
                });
            }
            next
        });
        self.notify_flusher();
        lap.hit(Spot::Rotate);
        Ok(())
    }

    // Sabse purana frozen MemTable (kisi bhi family ka) SSTable mein flush karo. `true` agar kuch flush hua.
    // Sirf flusher thread isko chalata hai, isliye chuna hua MemTable beech mein koi aur nahi uthata.
    //
    // WAL band ho to ek rotation ke **saare** MemTables (har family ke) saath: sab SSTables pehle, phir manifest ka ek hi
    // edit. Crash kahin bhi ho, ya to poora cut bachta hai ya uska kuch nahi.
    fn flush_oldest(&self) -> Result<bool> {
        let snapshot = self.snapshot();
        let Some(oldest_imm) = snapshot
            .families
            .values()
            .filter_map(|f| f.immutables.last())
            .min_by_key(|i| (i.end_wal, i.family))
            .cloned()
        else {
            return Ok(false);
        };
        let group: Vec<Arc<ImmMem>> = if self.options.wal_disabled {
            snapshot
                .families
                .values()
                .flat_map(|f| f.immutables.iter())
                .filter(|i| i.end_wal == oldest_imm.end_wal)
                .cloned()
                .collect()
        } else {
            vec![oldest_imm]
        };
        let in_group = |imm: &Arc<ImmMem>| group.iter().any(|g| Arc::ptr_eq(g, imm));
        let started = Instant::now();

        // 1. SSTables likho (tmp -> fsync -> rename) aur kholo.
        let filter = self
            .filter
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let time = self.now_secs();
        let mut tables = Vec::with_capacity(group.len());
        for imm in &group {
            // Test hook: cut ki kuch tables ban chuki, manifest abhi nahi (jaise process yahin mara).
            #[cfg(test)]
            if !tables.is_empty() && self.crash_flush.load(Ordering::SeqCst) {
                return Err(io::Error::other("test crash: flush ke beech").into());
            }
            let id = self.alloc_id();
            let path = sst_path(&self.dir, id);
            write_memtable_classified(&imm.mem, &path, self.options.sstable, filter.as_deref())?;
            let table = open_table(&self.dir, id, &self.ctx, id, time, time)?;
            let bytes = table.table.file_size();
            Metrics::add(&self.ctx.metrics.flush_bytes_written, bytes);
            Metrics::add(&snapshot.family(imm.family).ctl.flush_bytes, bytes);
            tables.push((imm.family, id, table));
        }

        // 2. Manifest: tables jodo + wo WAL bekaar karo jinka data ab SSTables mein hai. `min_log` = **saari** families
        //    ke bache hue data ka sabse purana WAL. Baad ke writes isse naye WAL mein hi jaate hain.
        let (min_log, family_logs, many) = {
            let ws = self.lock_write()?;
            let state = self.snapshot();
            let oldest = |family: u32, f: &FamilyState| {
                f.immutables
                    .iter()
                    .filter(|i| !in_group(i))
                    .map(|i| i.first_wal)
                    .chain(ws.active.get(&family).map(|a| a.first_wal))
                    .min()
            };
            let min_log = state
                .families
                .iter()
                .filter_map(|(&n, f)| oldest(n, f))
                .min()
                .unwrap_or(ws.wal_id);
            let family_logs: Vec<(u32, u64)> = tables
                .iter()
                .map(|&(n, _, _)| (n, oldest(n, state.family(n)).unwrap_or(ws.wal_id)))
                .collect();
            (min_log, family_logs, state.families.len() > 1)
        };
        let mut families = FamilyEdit::default();
        // Sirf default family ho to `min_log` hi kaafi hai (manifest purane format mein hi rahta hai).
        if many {
            families.logs.extend(family_logs);
        }
        for &(family, id, _) in &tables {
            if family != DEFAULT_FAMILY {
                let meta = TableFamily {
                    family,
                    age: id,
                    time,
                };
                families.tables.push((id, meta));
            }
        }
        self.append_manifest(&VersionEdit {
            add_tables: tables.iter().map(|&(_, id, _)| (id, 0)).collect(),
            remove_tables: Vec::new(),
            min_log: Some(min_log),
            next_file_id: Some(self.next_file_id.load(Ordering::SeqCst)),
            compact_pointers: Vec::new(),
            families,
        })?;

        // Counter state swap se PEHLE: `Db::flush()` ka waiter "immutables khaali" dekh kar laut jaata hai, aur wo state
        // swap ke baad hi khaali dikhta hai. Counter swap ke baad badhta to flush() ke turant baad `metrics().flushes`
        // purani (0) value dikha sakta tha (CI mein dikha bhi: metrics_count_operations). Manifest append commit-point hai.
        Metrics::add(&self.ctx.metrics.flushes, tables.len() as u64);

        // 3. State swap: naye tables jodo aur immutables hatao, ek saath (readers ko beech ka haal nahi dikhta).
        let mut flushed = Vec::with_capacity(tables.len());
        self.update_state(|current| {
            let mut next = current.clone();
            for (n, id, table) in &tables {
                flushed.push((*n, *id, table.table.entry_count(), table.table.file_size()));
                next = next.with_family(*n, |family| {
                    family.immutables.retain(|i| !in_group(i));
                    // Naya flush L0 mein sabse aage (newest).
                    family.levels[0].insert(0, Arc::clone(table));
                });
            }
            next
        });

        // Test hook: swap ho chuka, ab waiter chhoot sakte hain; flusher yahan ruka rehta hai (sirf tests mein).
        #[cfg(test)]
        self.run_after_swap_hook();

        // 4. Bekaar WAL hatao. Fail hua to bhi theek: manifest ke hisaab se wo bekaar hain, startup par hat jaayenge.
        let dead: Vec<u64> = {
            let mut ws = self.lock_write()?;
            let live = ws.sealed.split_off(&min_log);
            std::mem::replace(&mut ws.sealed, live)
                .into_keys()
                .collect()
        };
        for wal in dead {
            let _ = fs::remove_file(wal_path(&self.dir, wal));
        }
        self.notify_space();
        for (family, table_id, entries, bytes) in flushed {
            tracing::info!(
                table_id,
                family,
                entries,
                bytes,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "memtable SSTable mein flush hua"
            );
        }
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
        // Fail-stop ke baad naya WAL banana bekaar hai.
        if self.check_error().is_err() {
            return Ok(());
        }
        let state = self.snapshot();
        let due: Vec<u32> = ws
            .active
            .iter()
            .filter(|(&id, a)| {
                a.since.elapsed() >= age
                    && state.family(id).immutables.len() < self.options.max_immutables.max(1)
            })
            .map(|(&id, _)| id)
            .collect();
        if due.is_empty() {
            return Ok(());
        }
        self.rotate(&mut ws, &due)?;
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
                let flushed = {
                    let _gate = self
                        .flush_gate
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    self.checkpoint_if_due().and_then(|()| self.flush_oldest())
                };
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
            if self.snapshot().immutable_count() > 0 {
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

    // Key ki sabse nayi entry: uski family ke MemTable -> immutables -> L0 -> L1...
    fn get_entry(&self, key: &[u8]) -> Result<Option<Entry>> {
        let state = self.snapshot();
        // Ek key sirf ek family mein ho sakti hai.
        let family = state.family(state.routes.route(key));
        if let Some(entry) = family.memtable.get(key) {
            return Ok(Some(entry));
        }
        for imm in &family.immutables {
            if let Some(entry) = imm.mem.get(key) {
                return Ok(Some(entry));
            }
        }
        // Error ko aage nahi nikalte (neeche ki purani table se jawab dena galat hota).
        for table in &family.levels[0] {
            if let Some(entry) = table.table.get(key)? {
                return Ok(Some(entry));
            }
        }
        // L1 se neeche, upar se: har level mein binary search se wo ek table jiski range mein key ho sakti hai.
        for level in &family.levels[1..] {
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

    // Picker ko family dikhao aur job lo (`full` = kai jobs ho sakte hain). `pointers` = family ka compaction lock.
    fn pick(
        &self,
        family: &FamilyState,
        filter: Option<&dyn CompactionFilter>,
        pointers: &BTreeMap<u32, Vec<u8>>,
        force: bool,
        full: bool,
    ) -> Vec<CompactionJob> {
        // Filter laga ho to range failao: boundary ki logical key ke saare versions saath aayein.
        let expand = |lo: &[u8], hi: &[u8]| match filter {
            Some(f) => f.expand_range(lo, hi),
            None => (lo.to_vec(), hi.to_vec()),
        };
        let input = PickInput {
            levels: family.levels.iter().map(|l| table_metas(l)).collect(),
            force,
            full,
            expand: &expand,
            pointers,
            now: self.now_secs(),
        };
        let picker = self.picker(family.strategy);
        if full {
            return picker.pick_full(&input);
        }
        // `Db::compact` sirf L0 -> L1 ka wada hai.
        if force {
            return picker.pick(&input).into_iter().collect();
        }
        let rule = ExpiryRule {
            ratio_percent: self.options.tombstone_ratio_percent,
            min_age_secs: self.options.tombstone_min_age_secs,
            horizon: filter.map_or(0, |f| f.expiry_horizon()),
        };
        // Poori dead files pehle (muft), phir aam kaam, khaali ho to tombstone wali file.
        drop_job(&input, rule)
            .or_else(|| picker.pick(&input))
            .or_else(|| tombstone_job(&input, family.strategy, rule))
            .into_iter()
            .collect()
    }

    // Poori dead files hatao: kuch padhna / likhna nahi, bas manifest aur state. Caller family ka lock pakde hai.
    fn drop_files(&self, id: u32, job: &CompactionJob) -> Result<bool> {
        let snapshot = self.snapshot();
        let dead: Vec<Arc<TableHandle>> = snapshot
            .family(id)
            .levels
            .iter()
            .flatten()
            .filter(|t| job.inputs.contains(&t.id))
            .cloned()
            .collect();
        let removed: Vec<u64> = dead.iter().map(|t| t.id).collect();
        self.append_manifest(&VersionEdit {
            add_tables: Vec::new(),
            remove_tables: removed.clone(),
            min_log: None,
            next_file_id: Some(self.next_file_id.load(Ordering::SeqCst)),
            compact_pointers: Vec::new(),
            families: FamilyEdit::default(),
        })?;
        // Counters state swap se pehle (flush jaisi wajah).
        let expired: u64 = dead.iter().map(|t| t.table.properties().expiring).sum();
        Metrics::add(&self.ctx.metrics.expired_dropped, expired);
        Metrics::add(
            &self.ctx.metrics.expired_files_dropped,
            removed.len() as u64,
        );
        self.update_state(|current| {
            current.with_family(id, |family| {
                for level in &mut family.levels {
                    level.retain(|t| !removed.contains(&t.id));
                }
            })
        });
        self.notify_space();
        tracing::info!(
            family = id,
            files = removed.len(),
            expired,
            "expired SSTables hataayi"
        );
        for table in removed {
            self.remove_sst(table);
        }
        Ok(true)
    }

    // Compaction. `force` = L0 ko trigger ke bina bhi L1 mein; `full` = har family ki saari tables dobara likho (GC ke
    // liye: filter naye watermark se purane versions tab hi hata sakta hai jab table compaction mein shamil ho).
    // Dono false = background: saari families mein sabse zyada score wala **ek** job. `true` agar kuch compact hua.
    //
    // Har family ka apna lock hai, isliye `compaction_threads > 1` alag families ki compaction saath chala sakta hai.
    fn compact(&self, force: bool, full: bool) -> Result<bool> {
        let filter = self
            .filter
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let ids: Vec<u32> = self.snapshot().families.keys().copied().collect();
        if force || full {
            let mut done = false;
            for id in ids {
                let Some(ctl) = self.ctl_of(id) else {
                    continue;
                };
                let mut pointers = ctl.compaction.lock().map_err(|_| poisoned("compaction"))?;
                if !self.ctl_current(id, &ctl) {
                    continue;
                }
                // Lock ke BAAD ki tasveer: ab is family ki tables sirf flush badha sakta hai.
                let jobs = self.pick(
                    self.snapshot().family(id),
                    filter.as_deref(),
                    &pointers,
                    force,
                    full,
                );
                for job in jobs {
                    done |= self.run_job(id, &job, filter.as_deref(), &mut pointers, full)?;
                }
            }
            return Ok(done);
        }
        // Sabki score dekho; jo family pehle se compact ho rahi hai use chhodo.
        let ctls: Vec<(u32, Arc<FamilyCtl>)> = {
            let state = self.snapshot();
            ids.iter()
                .map(|&id| (id, Arc::clone(&state.family(id).ctl)))
                .collect()
        };
        let mut best: Option<Candidate<'_>> = None;
        for (id, ctl) in &ctls {
            let pointers = match ctl.compaction.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::WouldBlock) => continue,
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(poisoned("compaction")),
            };
            if !self.ctl_current(*id, ctl) {
                continue;
            }
            let job = self
                .pick(
                    self.snapshot().family(*id),
                    filter.as_deref(),
                    &pointers,
                    false,
                    false,
                )
                .pop();
            if let Some(job) = job {
                if best.as_ref().is_none_or(|(_, b, _)| job.score > b.score) {
                    best = Some((*id, job, pointers));
                }
            }
        }
        let Some((id, job, mut pointers)) = best else {
            return Ok(false);
        };
        self.run_job(id, &job, filter.as_deref(), &mut pointers, false)
    }

    // Family `id` ka ek job chalao. Caller us family ka compaction lock (`pointers`) pakde hai.
    //
    // Tombstones aur dabe hue purane versions tabhi **gayab** hote hain jab output ke neeche (leveled: neeche ki level;
    // universal: purane runs) us key ka data na ho (bottommost): warna wahan ki purani value "zinda" ho jaati.
    fn run_job(
        &self,
        id: u32,
        job: &CompactionJob,
        filter: Option<&dyn CompactionFilter>,
        pointers: &mut BTreeMap<u32, Vec<u8>>,
        full: bool,
    ) -> Result<bool> {
        if job.kind == JobKind::Drop {
            return self.drop_files(id, job);
        }
        let snapshot = self.snapshot();
        let family = snapshot.family(id);
        let leveled = family.strategy.is_leveled();
        let expand = |lo: &[u8], hi: &[u8]| match filter {
            Some(f) => f.expand_range(lo, hi),
            None => (lo.to_vec(), hi.to_vec()),
        };
        // `older` = universal mein chune runs se purane tables, har ek apni "level" (overlap kar sakte hain).
        let (inputs, older) = if leveled {
            (job_inputs(&family.levels, job, &expand)?, Vec::new())
        } else {
            run_inputs(&family.levels[0], job)?
        };
        let output_level = job.output_level as usize;
        // Sabse upar wali level jisse kuch liya gaya.
        let source_level = inputs.iter().position(|l| !l.is_empty()).unwrap_or(0);
        let removed: Vec<u64> = inputs.iter().flatten().map(|t| t.id).collect();
        let input_bytes: u64 = inputs.iter().flatten().map(|t| t.table.file_size()).sum();
        // Universal output apne sabse naye input jitna "naya" rehta hai, warna beech ke runs ka order bigad jaata.
        let age = (!leveled)
            .then(|| inputs.iter().flatten().map(|t| t.age).max())
            .flatten();
        let time = inputs.iter().flatten().map(|t| t.time).max().unwrap_or(0);
        // Agli baar isi level ki agli file: aaj ki aakhri key yaad rakho.
        let pointer = (source_level > 0 && !full && job.kind == JobKind::Merge)
            .then(|| inputs[source_level].iter().map(|t| table_last(t)).max())
            .flatten()
            .map(|key| (source_level as u32, key.to_vec()));
        // Output ke neeche ka data (bottommost check); leveled mein pehli wali "grandparent" bhi.
        let lower: &[Vec<Arc<TableHandle>>] = if leveled {
            &family.levels[output_level + 1..]
        } else {
            &older
        };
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
            let grand = if leveled { lower.first() } else { None };
            let mut out = OutputWriter::new(self, filter, grand, age, time);
            let written = self.write_compaction_outputs(sources, lower, &mut out, &mut outputs);
            if !matches!(written, Ok(true)) {
                for t in &outputs {
                    self.remove_sst(t.id);
                }
                // `Ok(false)` = Db band ho raha hai, kaam beech mein chhoda (inputs waise hi hain).
                return written;
            }
        }

        // Manifest: ek atomic edit "ye hatao, ye jodo". Iske baad hi state badalti hai.
        let mut families = FamilyEdit::default();
        let mut compact_pointers = Vec::new();
        if id == DEFAULT_FAMILY {
            compact_pointers.extend(pointer.clone());
        } else {
            families.tables = outputs
                .iter()
                .map(|t| {
                    let meta = TableFamily {
                        family: id,
                        age: t.age,
                        time: t.time,
                    };
                    (t.id, meta)
                })
                .collect();
            families
                .pointers
                .extend(pointer.clone().map(|(level, key)| (id, level, key)));
        }
        self.append_manifest(&VersionEdit {
            add_tables: outputs.iter().map(|t| (t.id, job.output_level)).collect(),
            remove_tables: removed.clone(),
            min_log: None,
            next_file_id: Some(self.next_file_id.load(Ordering::SeqCst)),
            compact_pointers,
            families,
        })?;
        if let Some((level, key)) = pointer {
            pointers.insert(level, key);
        }

        if job.kind == JobKind::Tombstone {
            Metrics::inc(&self.ctx.metrics.tombstone_compactions);
        }
        // Counter state swap se pehle (flush jaisi hi wajah): jo `compact()` ke baad ya state dekh kar intezaar kare use
        // purana count na dikhe. Manifest edit commit-point hai.
        if moved {
            Metrics::inc(&self.ctx.metrics.trivial_moves);
        } else {
            Metrics::inc(&self.ctx.metrics.compactions);
            let written_bytes = outputs.iter().map(|t| t.table.file_size()).sum();
            Metrics::add(&self.ctx.metrics.compaction_bytes_written, written_bytes);
            Metrics::inc(&family.ctl.compactions);
            Metrics::add(&family.ctl.compaction_bytes, written_bytes);
        }

        // State swap. Is beech flusher ne naye L0 tables jode ho sakte hain (wo humare inputs se nayi hain):
        // sirf apne inputs hatao, baaki rakho.
        self.update_state(|current| {
            current.with_family(id, |family| {
                for level in &mut family.levels {
                    level.retain(|t| !removed.contains(&t.id));
                }
                family.levels[output_level].extend(outputs.iter().cloned());
                if leveled {
                    family.levels[output_level].sort_by(|a, b| table_first(a).cmp(table_first(b)));
                } else {
                    sort_runs(&mut family.levels[0]);
                }
            })
        });

        // Purani files hatao. Chal rahe readers ke paas `Arc` hai, wo apni file padh lete hain; file ka delete
        // fail ho to bhi theek: manifest mein nahi hai, startup par orphan ki tarah hat jaayegi.
        // L0 kam hua: stop trigger par ruke writers ko jagao.
        self.notify_space();
        let removed_count = removed.len();
        if !moved {
            // Trivial move ki file wahi rehti hai.
            for id in removed {
                self.remove_sst(id);
            }
        }
        tracing::info!(
            family = id,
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

    // Family ke prefixes (manifest ki state se).
    fn family_prefixes(&self, id: u32) -> Result<Vec<Vec<u8>>> {
        Ok(self
            .manifest
            .lock()
            .map_err(|_| poisoned("manifest"))?
            .family_prefixes(id))
    }

    // Naye prefixes kisi route se na takrayein aur default family mein unka kuch na ho.
    fn prefixes_free(&self, state: &LsmState, prefixes: &[Vec<u8>]) -> Result<bool> {
        for prefix in prefixes {
            if state.routes.overlaps(prefix) || has_entries(state.family(DEFAULT_FAMILY), prefix)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Family ki paribhasha manifest mein, phir state mein. Caller `write` lock pakde hai.
    fn save_family(
        &self,
        id: u32,
        strategy: CompactionStrategy,
        prefixes: Vec<Vec<u8>>,
    ) -> Result<()> {
        let def = FamilyDef {
            id,
            strategy,
            prefixes,
        };
        self.append_manifest(&VersionEdit {
            families: FamilyEdit {
                defs: vec![def.clone()],
                ..FamilyEdit::default()
            },
            ..VersionEdit::default()
        })?;
        let routes = self
            .manifest
            .lock()
            .map_err(|_| poisoned("manifest"))?
            .routes();
        self.update_state(|current| {
            let mut next = current.clone();
            next.routes = Arc::new(Routes::new(routes));
            let depth = current.family(DEFAULT_FAMILY).levels.len();
            let family = next
                .families
                .entry(id)
                .or_insert_with(|| Arc::new(FamilyState::new(strategy, depth)));
            Arc::make_mut(family).strategy = strategy;
            next
        });
        tracing::info!(family = id, ?strategy, "column family");
        Ok(())
    }

    // Compaction ke intezaar mein pade bytes (andaaza).
    fn pending_bytes(&self, family: &FamilyState) -> u64 {
        let size = |l: &[Arc<TableHandle>]| l.iter().map(|t| t.table.file_size()).sum::<u64>();
        if !family.strategy.is_leveled() {
            let jobs = self.pick(family, None, &BTreeMap::new(), false, false);
            return family.levels[0]
                .iter()
                .filter(|t| jobs.iter().any(|j| j.inputs.contains(&t.id)))
                .map(|t| t.table.file_size())
                .sum();
        }
        let o = &self.options;
        let targets = LeveledPicker {
            l0_trigger: o.l0_compaction_trigger.max(1),
            l1_bytes: o.l1_bytes,
            multiplier: o.level_multiplier,
            max_levels: o.max_levels,
        };
        let l0 = if family.levels[0].len() > targets.l0_trigger {
            size(&family.levels[0])
        } else {
            0
        };
        // Aakhri level ka koi lakshya nahi.
        let last = o.max_levels.saturating_sub(1);
        l0 + (1..last.min(family.levels.len()))
            .map(|n| size(&family.levels[n]).saturating_sub(targets.target_bytes(n)))
            .sum::<u64>()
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
        lower: &[Vec<Arc<TableHandle>>],
        out: &mut OutputWriter<'_>,
        outputs: &mut Vec<Arc<TableHandle>>,
    ) -> Result<bool> {
        let filter = out.filter;
        // Limiter se chhote tukdon mein ijazat, har entry par lock nahi.
        let chunk = self.limiter.chunk();
        let mut unpaid = 0u64;
        let mut session: Option<Box<dyn CompactionSession>> = filter.map(|f| f.begin());
        // Neeche kuch hai hi nahi to har key bottommost: per-key check ki zaroorat nahi.
        let nothing_below = lower.iter().all(|l| l.is_empty());
        // Session se nikli, likhne ko tayyar entries (har chakkar mein khaali ho jaati hai).
        let mut ready: Vec<(Bytes, Entry)> = Vec::new();
        for item in MergeIterator::new(sources) {
            let (key, entry) = item?;
            // Band ho rahe hain, ya poora data badalne wala hai: ye mehnat bekaar jaayegi.
            if self.shutdown.load(Ordering::SeqCst) || self.installing.load(Ordering::SeqCst) {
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
            Metrics::add(&self.ctx.metrics.expired_dropped, session.expired_dropped());
        }
        unpaid = unpaid.saturating_add(out.write(&mut ready, outputs)?);
        self.charge_compaction(unpaid);
        let builder = std::mem::replace(
            &mut out.builder,
            SsTableBuilder::with_options(self.options.sstable),
        );
        self.finish_output(builder, out.age, out.time, outputs)?;
        Ok(true)
    }

    // Builder ko nayi file mein likho (khaali ho to kuch nahi) aur `outputs` mein jodo.
    fn finish_output(
        &self,
        builder: SsTableBuilder,
        age: Option<u64>,
        time: u64,
        outputs: &mut Vec<Arc<TableHandle>>,
    ) -> Result<()> {
        if builder.entry_count() == 0 {
            return Ok(());
        }
        let id = self.alloc_id();
        let path = sst_path(&self.dir, id);
        builder.finish(&path)?;
        // Kholne se pehle list mein dalna padega taaki open fail par bhi file hat sake: isliye pehle handle.
        let created = self.now_secs();
        match open_table(&self.dir, id, &self.ctx, age.unwrap_or(id), time, created) {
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
    // Output tables ki umar (`None` = file id) aur waqt.
    age: Option<u64>,
    time: u64,
}

impl<'a> OutputWriter<'a> {
    fn new(
        inner: &'a Inner,
        filter: Option<&'a dyn CompactionFilter>,
        grand: Option<&'a Vec<Arc<TableHandle>>>,
        age: Option<u64>,
        time: u64,
    ) -> Self {
        Self {
            inner,
            filter,
            builder: SsTableBuilder::with_options(inner.options.sstable),
            last: None,
            grand: grand.map_or(&[][..], |g| &g[..]),
            next: 0,
            overlapped: 0,
            age,
            time,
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
                self.inner
                    .finish_output(done, self.age, self.time, outputs)?;
                self.last = None;
                self.overlapped = 0;
            }
            let class = self
                .filter
                .map_or_else(|| EntryClass::of(&entry), |f| f.classify(&key, &entry));
            self.builder.add_classified(&key, &entry, class)?;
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
            age: t.age,
            time: t.time,
            entries: t.table.entry_count(),
            props: t.table.properties(),
            created: t.created,
        })
        .collect()
}

// Picker ke faisle ko snapshot ke handles mein badlo (level-wise, level ka apna order), aur wo shartein jaancho jinke
// bina data galat ho jaata (dekho compaction.rs): galat job par Err, data chhue bina.
fn job_inputs(levels: &Levels, job: &CompactionJob, expand: &ExpandRange<'_>) -> Result<Levels> {
    let bad =
        |why: &str| StorageError::Corruption(format!("compaction picker ka job galat: {why}"));
    let output = job.output_level as usize;
    if output == 0 || output >= levels.len() {
        return Err(bad("output level seema se bahar"));
    }
    let chosen = |t: &&Arc<TableHandle>| job.inputs.contains(&t.id);
    let inputs: Levels = levels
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
    let oldest = &levels[0][levels[0].len() - inputs[0].len()..];
    if !oldest.iter().zip(&inputs[0]).all(|(a, b)| a.id == b.id) {
        return Err(bad("L0 ke sabse purane tables nahi chune"));
    }
    // Upar se neeche: ab tak chune data ki range ko chhoone wali koi table is level mein bahar nahi rehni chahiye.
    let (mut lo, mut hi): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    for (n, level) in levels.iter().enumerate().take(output + 1) {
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

// Universal job jaancho: chune tables `l0` (naye pehle) ka **lagataar** hissa hon aur koi run adhoora na ho, warna
// purana data naye ke upar aa jaata. Lautata hai (inputs, unse purani har table alag "level").
fn run_inputs(l0: &[Arc<TableHandle>], job: &CompactionJob) -> Result<(Levels, Levels)> {
    let bad =
        |why: &str| StorageError::Corruption(format!("compaction picker ka job galat: {why}"));
    let chosen = |t: &Arc<TableHandle>| job.inputs.contains(&t.id);
    let start = l0
        .iter()
        .position(chosen)
        .ok_or_else(|| bad("khaali job"))?;
    let end = start + l0[start..].iter().take_while(|t| chosen(t)).count();
    if job.output_level != 0 || end - start != job.inputs.len() {
        return Err(bad("lagataar runs nahi"));
    }
    let splits = |at: usize| at > 0 && at < l0.len() && l0[at - 1].age == l0[at].age;
    if splits(start) || splits(end) {
        return Err(bad("run adhoora chuna"));
    }
    let older = l0[end..].iter().map(|t| vec![Arc::clone(t)]).collect();
    Ok((vec![l0[start..end].to_vec()], older))
}

// Default family mein `prefix` ki koi bhi entry (tombstone samet) hai? Route sirf khaali prefix par banta hai.
fn has_entries(family: &FamilyState, prefix: &[u8]) -> Result<bool> {
    let Some(end) = prefix_end(prefix) else {
        return Ok(true);
    };
    let mut sources: Vec<Box<dyn Iterator<Item = EntryResult>>> = Vec::new();
    push_sources(&mut sources, family, prefix, &end);
    Ok(MergeIterator::new(sources).next().transpose()?.is_some())
}

// Ek family ke `[start, end)` wale sorted sources, nayi se purani order mein (active MemTable, immutables, L0 tables,
// phir L1, L2 ...). Same key par nayi layer jeet-ti hai.
fn push_sources(
    sources: &mut Vec<Box<dyn Iterator<Item = EntryResult>>>,
    family: &FamilyState,
    start: &[u8],
    end: &[u8],
) {
    let inside = |t: &Arc<TableHandle>| table_first(t) < end && table_last(t) >= start;
    sources.push(Box::new(
        MemTableCursor::new(Arc::clone(&family.memtable), start, end).map(Ok),
    ));
    for imm in &family.immutables {
        sources.push(Box::new(
            MemTableCursor::new(Arc::clone(&imm.mem), start, end).map(Ok),
        ));
    }
    for handle in family.levels[0].iter().filter(|t| inside(t)) {
        sources.push(Box::new(SsTable::range_owned(&handle.table, start, end)));
    }
    // L1 se neeche har level ka ek "level iterator": sirf [start, end) wali files, aur file tabhi kholo jab pichhli
    // khatam ho (ek level mein ek key kai files mein nahi hoti).
    for level in &family.levels[1..] {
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

        let (mut families, routes) = load_families(&dir, &mstate, &ctx, options.max_levels)?;
        // Manifest mein na hone wali SSTable orphan hai (flush ke beech crash). Uska data WAL mein abhi bhi hai.
        for id in sst_ids.difference(&mstate.tables.keys().copied().collect()) {
            let _ = fs::remove_file(sst_path(&dir, *id));
        }

        // WAL replay: `min_log` se chhote bekaar hain, baaki ko usi order mein har op ki family ke MemTable mein.
        // Family apne log number se purana data SSTable mein rakh chuki hai, wo dobara nahi daalte.
        let mut recovered: BTreeMap<u32, MemTable> = BTreeMap::new();
        let mut replayed_wals = Vec::new();
        for &id in &wal_ids {
            let path = wal_path(&dir, id);
            if id < mstate.min_log {
                let _ = fs::remove_file(path);
                continue;
            }
            for record in &replay_prefix(&path)?.records {
                for_each_op(record, |key, value| {
                    let n = routes.route(key);
                    if id >= mstate.family_logs.get(&n).copied().unwrap_or(0) {
                        apply_op(recovered.entry(n).or_default(), key, value);
                    }
                });
            }
            replayed_wals.push(id);
        }

        let replayed_count = replayed_wals.len();
        let new_wal_id = next_file_id.fetch_add(1, Ordering::SeqCst);
        if !replayed_wals.is_empty() {
            // Recovered data ko seedha L0 SSTable bana do (LevelDB ki tarah), taaki purane WAL hat sakein
            // aur aadha-adhoora tukda kabhi naye WAL ke saath na mile. Saari families ek hi edit mein.
            let mut edit = VersionEdit {
                min_log: Some(new_wal_id),
                ..VersionEdit::default()
            };
            let time = wall_secs();
            for (n, mem) in &recovered {
                let Some(family) = families.get_mut(n) else {
                    continue;
                };
                let id = next_file_id.fetch_add(1, Ordering::SeqCst);
                write_memtable_with(mem, &sst_path(&dir, id), options.sstable)?;
                family.levels[0].insert(0, open_table(&dir, id, &ctx, id, time, time)?);
                edit.add_tables.push((id, 0));
                if *n != DEFAULT_FAMILY {
                    let meta = TableFamily {
                        family: *n,
                        age: id,
                        time,
                    };
                    edit.families.tables.push((id, meta));
                }
            }
            edit.next_file_id = Some(next_file_id.load(Ordering::SeqCst));
            manifest.append(&edit)?;
            for id in replayed_wals {
                let _ = fs::remove_file(wal_path(&dir, id));
            }
        }

        // Pehle marker pakka, tabhi koi write bina WAL ke jaaye.
        if options.wal_disabled {
            File::create(dir.join(NO_WAL_MARKER))?.sync_all()?;
        }
        let wal = Wal::open(&wal_path(&dir, new_wal_id), options.sync_mode)?;
        sync_dir(&dir)?;
        tracing::info!(
            dir = %dir.display(),
            families = families.len(),
            tables = families
                .values()
                .flat_map(|f| f.levels.iter())
                .map(Vec::len)
                .sum::<usize>(),
            recovered_wals = replayed_count,
            "wisedb khula"
        );

        let pins = Arc::new(checkpoint::FilePins::new(&dir));
        let inner = Arc::new(Inner {
            dir,
            options,
            state: RwLock::new(Arc::new(LsmState {
                families: families
                    .into_iter()
                    .map(|(id, f)| (id, Arc::new(f)))
                    .collect(),
                routes: Arc::new(routes),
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
                inflight_since: None,
                async_lag_max_ms: 0,
            }),
            group_cv: Condvar::new(),
            inserting: AtomicUsize::new(0),
            write: Mutex::new(WriteState {
                wal,
                wal_id: new_wal_id,
                next_seq: 0,
                active: BTreeMap::new(),
                sealed: BTreeMap::new(),
                group_bytes: 0,
            }),
            space_cv: Condvar::new(),
            flush_lock: Mutex::new(()),
            flush_cv: Condvar::new(),
            manifest: Mutex::new(manifest),
            ctx,
            compact_pending: Mutex::new(false),
            compact_cv: Condvar::new(),
            picker: RwLock::new(None),
            #[cfg(test)]
            clock: AtomicU64::new(0),
            limiter: RateLimiter::new(options.compaction_rate_bytes),
            filter: RwLock::new(None),
            next_file_id,
            shutdown: AtomicBool::new(false),
            installing: AtomicBool::new(false),
            flush_gate: Mutex::new(()),
            pins,
            bg_error: Mutex::new(None),
            _lock: lock,
            #[cfg(test)]
            crash_flush: AtomicBool::new(false),
            #[cfg(test)]
            after_swap_hook: Mutex::new(None),
            #[cfg(test)]
            before_sync_hook: Mutex::new(None),
            #[cfg(test)]
            before_insert_hook: Mutex::new(None),
            #[cfg(test)]
            install_crash: Mutex::new(None),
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
        if options.group_commit() {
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

    // MVCC layer ko scan ke counters ke liye.
    pub(crate) fn metrics_handle(&self) -> Arc<Metrics> {
        Arc::clone(&self.inner.ctx.metrics)
    }

    /// Cache, memtables aur SSTable metadata ke RAM bytes (snapshot par; koi I/O nahi).
    pub fn memory_usage(&self) -> StorageMemory {
        let state = self.inner.snapshot();
        let mem = |m: &MemTable| m.approx_size() + m.len() * MEM_ENTRY_OVERHEAD;
        StorageMemory {
            block_cache: self.inner.ctx.cache.as_ref().map_or(0, |c| c.size_bytes()),
            memtables: state
                .families
                .values()
                .map(|f| mem(&f.memtable) + f.immutables.iter().map(|i| mem(&i.mem)).sum::<usize>())
                .sum(),
            table_meta: state.tables().map(|t| t.table.meta_bytes()).sum(),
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

    /// Database ka folder (upar ki layers apni cache files iske andar alag folder mein rakhti hain).
    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    /// Kya `dir` kabhi `wal_disabled` ke saath khula tha. Tab uska sabse naya data sirf bahar wale log (Raft) mein ho
    /// sakta hai: us log ke bina ise kholna chup-chaap purana data dikhata. Marker apne aap nahi hatta.
    pub fn needs_external_log(dir: impl AsRef<Path>) -> bool {
        dir.as_ref().join(NO_WAL_MARKER).exists()
    }

    /// Kya is Db ka WAL band hai (`DbOptions::wal_disabled`).
    pub fn wal_disabled(&self) -> bool {
        self.inner.options.wal_disabled
    }

    /// Ab tak ke saare writes ko disk par pakka karta hai: WAL ka fsync (`SyncMode::OsDecides` / `EveryN` mein haath se
    /// durability ke liye), ya WAL band ho to [`Db::flush`] (mehnga: har call par SSTables banti hain).
    pub fn sync(&self) -> Result<()> {
        if self.inner.options.wal_disabled {
            return self.flush();
        }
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
        self.append_batch(batch, durability, false)
    }

    // `write_batch_deferred_with`, jab batch ki keys (key + commit ts) kisi aur batch mein nahi ho sakti: MemTable insert
    // doosre writers ke saath-saath chalta hai.
    pub(crate) fn write_versions_deferred(
        &self,
        batch: WriteBatch,
        durability: Durability,
    ) -> Result<u64> {
        self.append_batch(batch, durability, true)
    }

    fn append_batch(
        &self,
        batch: WriteBatch,
        durability: Durability,
        versions: bool,
    ) -> Result<u64> {
        // Khaali batch: kuch likhna nahi, to intezaar bhi nahi.
        if batch.is_empty() {
            return Ok(0);
        }
        Metrics::inc(&self.inner.ctx.metrics.batches);
        Metrics::add(&self.inner.ctx.metrics.batch_ops, batch.len() as u64);
        self.inner
            .append(&WalRecord::Batch(batch), durability, versions)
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
        // EveryN / OsDecides / WAL band mein ack ka wada fsync par nahi tika.
        if !self.inner.options.group_commit() {
            return Ok(());
        }
        self.inner.wait_durable(ticket)
    }

    /// Is ticket tak ke records durable hain. `EveryWrite` ke alawa modes mein `u64::MAX` (intezaar ki cheez nahi).
    pub fn durable_ticket(&self) -> u64 {
        if !self.inner.options.group_commit() {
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
        let ids: Vec<u32> = ws.active.keys().copied().collect();
        inner.rotate(&mut ws, &ids)?;
        // Saare frozen MemTables flush hone tak ruko.
        loop {
            inner.check_error()?;
            if inner.snapshot().immutable_count() == 0 {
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
            .unwrap_or_else(PoisonError::into_inner) = Some(picker);
    }

    // Sirf tests: nakli ghadi (unix seconds).
    #[cfg(test)]
    pub(crate) fn set_clock(&self, secs: u64) {
        self.inner.clock.store(secs, Ordering::SeqCst);
    }

    // Sirf tests: score wali ek compaction abhi isi thread par. `false` = koi level bhari nahi.
    #[cfg(test)]
    pub(crate) fn compact_step(&self) -> Result<bool> {
        let inner = &self.inner;
        let ids: Vec<u32> = inner.snapshot().families.keys().copied().collect();
        for id in ids {
            let ctl = Arc::clone(&inner.snapshot().family(id).ctl);
            // Background wali chal rahi ho to intezaar (warna "kuch nahi" jhootha jawab hota).
            let mut pointers = ctl.compaction.lock().map_err(|_| poisoned("compaction"))?;
            let filter = inner
                .filter
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let state = inner.snapshot();
            let job = inner
                .pick(state.family(id), filter.as_deref(), &pointers, false, false)
                .pop();
            if let Some(job) = job {
                return inner.run_job(id, &job, filter.as_deref(), &mut pointers, false);
            }
        }
        Ok(false)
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

    #[cfg(test)]
    pub(crate) fn has_sync_leader(&self) -> bool {
        self.inner.lock_group().syncing
    }

    // Sirf tests: har fsync se pehle `hook` chalega.
    #[cfg(test)]
    pub(crate) fn set_before_sync_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self
            .inner
            .before_sync_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(hook);
    }

    // Sirf tests: `hook` WAL append aur MemTable insert ke beech chalega (dono ke beech ki race banane ke liye).
    #[cfg(test)]
    pub(crate) fn set_before_insert_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self
            .inner
            .before_insert_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(hook);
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
        // Abhi ka lag: sabse purani bina-fsync Async write ki umar (chal rahe fsync wali bhi ginti mein).
        snapshot.async_lag_ms = g
            .oldest_unsynced()
            .map_or(0, |since| since.elapsed().as_millis() as u64);
        snapshot.async_lag_max_ms = g.async_lag_max_ms;
        snapshot
    }

    /// Abhi ki haalat ka saar. Level / table wale fields **default family** ke hain (baaki ke liye
    /// [`Db::family_stats`]); `immutable_memtables` sabka jod.
    pub fn stats(&self) -> DbStats {
        let state = self.inner.snapshot();
        let family = state.family(DEFAULT_FAMILY);
        DbStats {
            memtable_bytes: state
                .families
                .values()
                .map(|f| f.memtable.approx_size())
                .sum(),
            immutable_memtables: state.immutable_count(),
            l0_table_ids: family.levels[0].iter().map(|t| t.id).collect(),
            l1_table_ids: family.levels[1].iter().map(|t| t.id).collect(),
            level_table_ids: level_ids(family),
            level_bytes: level_bytes(family),
            group_syncs: self.inner.lock_group().sync_calls,
        }
    }

    /// Har column family ke numbers (id order mein; pehla hamesha default).
    pub fn family_stats(&self) -> Vec<FamilyStats> {
        let state = self.inner.snapshot();
        state
            .families
            .iter()
            .map(|(&id, f)| {
                let bytes = level_bytes(f);
                let base_bytes = if f.strategy.is_leveled() {
                    leveled_base_bytes(&bytes)
                } else {
                    runs_of(&table_metas(&f.levels[0]))
                        .last()
                        .map_or(0, |r| r.bytes)
                };
                FamilyStats {
                    id,
                    strategy: f.strategy,
                    level_table_ids: level_ids(f),
                    memtable_bytes: f.memtable.approx_size(),
                    immutable_memtables: f.immutables.len(),
                    flush_bytes_written: f.ctl.flush_bytes.load(Ordering::Relaxed),
                    compaction_bytes_written: f.ctl.compaction_bytes.load(Ordering::Relaxed),
                    compactions: f.ctl.compactions.load(Ordering::Relaxed),
                    pending_compaction_bytes: self.inner.pending_bytes(f),
                    level_bytes: bytes,
                    base_bytes,
                }
            })
            .collect()
    }

    /// `prefixes` se shuru hone wali keys ke liye nayi column family (apna MemTable, SSTables aur `strategy` wali
    /// compaction). Manifest mein pakki hone ke baad hi laut-ta hai.
    ///
    /// Family ki id lautata hai. `Ok(None)` = family nahi bani (kisi prefix mein pehle se data hai, ya wo kisi aur
    /// route se takraata hai); tab keys jahan thi wahin rehti hain, data par koi asar nahi. Prefix pehle se isi tarah
    /// bane hon to wahi family (khaali ho to strategy badal jaati hai).
    pub fn declare_family(
        &self,
        prefixes: &[Vec<u8>],
        strategy: CompactionStrategy,
    ) -> Result<Option<u32>> {
        let strategy = match strategy {
            CompactionStrategy::TimeWindow { window_secs: 0 } => CompactionStrategy::TimeWindow {
                window_secs: self.inner.options.twcs_window_secs,
            },
            other => other,
        };
        if prefixes.is_empty() || prefixes.iter().any(Vec::is_empty) {
            return Ok(None);
        }
        let inner = &self.inner;
        // `write` lock: jaanch aur route ke beech koi write na ghuse; `settle`: WAL mein ja chuki par MemTable mein abhi na
        // pahunchi write bhi `prefixes_free` ko dikhe.
        let ws = inner.lock_write()?;
        inner.settle(&ws);
        inner.check_error()?;
        let state = inner.snapshot();
        let existing = state.routes.route(&prefixes[0]);
        if existing != DEFAULT_FAMILY {
            // Sirf wahi prefix dobara (andar ka ya bahar ka prefix takraana hai).
            let members = inner.family_prefixes(existing)?;
            if !prefixes.iter().all(|p| members.contains(p)) {
                return Ok(None);
            }
            let family = state.family(existing);
            if family.strategy != strategy && family.is_empty() {
                inner.save_family(existing, strategy, prefixes.to_vec())?;
            }
            return Ok(Some(existing));
        }
        if !inner.prefixes_free(&state, prefixes)? {
            return Ok(None);
        }
        let id = state.families.keys().max().map_or(1, |&n| n + 1);
        inner.save_family(id, strategy, prefixes.to_vec())?;
        Ok(Some(id))
    }

    /// `member` prefix wali family mein aur prefixes jodo (jaise table ki CF mein uska naya index). `false` = `member`
    /// default family ka hai, ya naye prefix khaali nahi.
    pub fn extend_family(&self, member: &[u8], prefixes: &[Vec<u8>]) -> Result<bool> {
        let inner = &self.inner;
        let ws = inner.lock_write()?;
        // Adhoore inserts bhi dikhein (dekho `declare_family`).
        inner.settle(&ws);
        inner.check_error()?;
        let state = inner.snapshot();
        let id = state.routes.route(member);
        if id == DEFAULT_FAMILY {
            return Ok(false);
        }
        let new: Vec<Vec<u8>> = prefixes
            .iter()
            .filter(|p| state.routes.route(p) != id)
            .cloned()
            .collect();
        if new.is_empty() {
            return Ok(true);
        }
        if !inner.prefixes_free(&state, &new)? {
            return Ok(false);
        }
        let mut all = inner.family_prefixes(id)?;
        all.extend(new);
        inner.save_family(id, state.family(id).strategy, all)?;
        Ok(true)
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
        // Sirf wo families jinki keys is range mein ho sakti hain (unki keys alag hain, order ka farak nahi).
        for id in state.routes.families_in(start, end) {
            push_sources(&mut sources, state.family(id), start, end);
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
