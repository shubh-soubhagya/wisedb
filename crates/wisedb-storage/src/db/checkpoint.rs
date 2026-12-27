//! Checkpoint: chalte Db ki ek pakki tasveer alag folder mein, aur aisi tasveer ko chalte Db mein laana (Day 68).
//!
//! # Banana (do hisse)
//! 1. [`Db::begin_checkpoint`] (**cut**, tez): `write` lock ke andar saare active MemTables freeze, phir `LsmState` ka clone
//!    aur uski SSTables pin. WAL ke kram mein ye ek hi pal hai, har family ke liye: is se pehle ka har batch andar, baad
//!    ka koi nahi. Flush khatam hone ka intezaar **nahi** karte: us dauran nayi writes ek family mein ghus sakti thi.
//! 2. [`CheckpointCut::write_to`] (dheema, bina kisi Db lock ke): SSTables ke hard link (na ban paaye to copy), frozen
//!    MemTables seedhe L0 SSTable, aur aakhir mein naya manifest. Folder ek aam database hai: `Db::open` se khulta hai.
//!
//! Link ban jaane tak compaction in files ko nahi hata sakti ([`FilePins`]); uske baad link khud data ko zinda rakhta hai.
//!
//! # Laana (install)
//! Folder badalna (rename) Windows par khule files ke saath nahi chalta, aur do rename ke beech crash aadha database
//! chhodta. Isliye: nayi SSTables **naye ids** se live folder mein aati hain ([`Db::prepare_install`]), phir
//! [`Db::commit_install`] manifest ko ek jhatke mein badalta hai (`CURRENT` ka rename = commit point).
//! Crash usse pehle ho to nayi files orphan hain, baad mein ho to purani: startup dono ko pehle se hata deta hai.
//! Purane readers ke paas apna `Arc<LsmState>` hai, wo purana data hi poora padhte hain.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{
    load_families, poisoned, push_sources, sst_path, wal_path, Db, FamilyCtl, ImmMem, Inner,
    LsmState, TableCtx, WriteState,
};
use crate::engine::Value;
use crate::error::{Result, StorageError};
use crate::family::DEFAULT_FAMILY;
use crate::filter::CompactionFilter;
use crate::fsutil::sync_dir;
use crate::manifest::{FamilyEdit, Manifest, ManifestState, TableFamily, VersionEdit};
use crate::memtable::Entry;
use crate::merge::{EntryResult, MergeIterator};
use crate::metrics::Metrics;
use crate::mvcc::{decode_value, encode_key, Ts};
use crate::sstable::{write_memtable_classified, SsTableOptions};
use crate::wal::Wal;

/// Bahar se aaye manifest mein isse bada file id / age nahi maante: hamari id ginti wahin se aage chalti hai, aur
/// `u64::MAX` ke paas ka number use overflow kara deta.
const MAX_FOREIGN_ID: u64 = 1 << 48;

/// Jin SSTables ko koi checkpoint abhi link kar raha hai. Unka delete aakhri pin chhootne tak talta hai.
#[derive(Debug)]
pub(super) struct FilePins {
    dir: PathBuf,
    state: Mutex<PinState>,
}

#[derive(Debug, Default)]
struct PinState {
    // file id -> kitne checkpoints ke paas
    held: HashMap<u64, usize>,
    // delete maanga ja chuka, pin chhootte hi hatao
    dead: BTreeSet<u64>,
}

impl FilePins {
    pub(super) fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, PinState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `true` = file pinned hai: delete yaad rakh liya, caller na hataye.
    pub(super) fn defer(&self, id: u64) -> bool {
        let mut state = self.lock();
        let held = state.held.contains_key(&id);
        if held {
            state.dead.insert(id);
        }
        held
    }

    fn unpin(&self, ids: &[u64]) {
        let mut state = self.lock();
        for id in ids {
            let Some(count) = state.held.get_mut(id) else {
                continue;
            };
            *count -= 1;
            if *count == 0 {
                state.held.remove(id);
                if state.dead.remove(id) {
                    let _ = fs::remove_file(sst_path(&self.dir, *id));
                }
            }
        }
    }
}

/// Checkpoint ki ek file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointFile {
    /// Folder ke andar ka naam (`000012.sst`, `CURRENT`, ...).
    pub name: String,
    /// Bytes.
    pub size: u64,
}

/// Disk par bana hua checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    /// Kis folder mein.
    pub dir: PathBuf,
    /// Saari files (naam ke kram mein).
    pub files: Vec<CheckpointFile>,
    /// Kitni SSTables link hui (baaki copy hui ya MemTable se bani).
    pub linked: usize,
}

impl Checkpoint {
    /// Saari files ke kul bytes.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// Db ki ek pal ki tasveer, abhi disk par likhi nahi. Drop hone par uski files ka pin chhoot jaata hai.
///
/// Db ko zinda nahi rakhti (sirf apni tables aur MemTables ko): Db beech mein band ho sakta hai.
pub struct CheckpointCut {
    dir: PathBuf,
    state: Arc<LsmState>,
    // Freeze hue par flush na hue MemTables, purane se naye, har ek ka tay file id.
    mems: Vec<(u64, Arc<ImmMem>)>,
    // Manifest se: families ki paribhasha aur compaction pointers.
    manifest: ManifestState,
    next_file_id: u64,
    time: u64,
    sstable: SsTableOptions,
    filter: Option<Arc<dyn CompactionFilter>>,
    pinned: Vec<u64>,
    pins: Arc<FilePins>,
    #[cfg(test)]
    pub(crate) crash: Option<CheckpointCrash>,
}

impl std::fmt::Debug for CheckpointCut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckpointCut")
            .field("tables", &self.pinned.len())
            .field("memtables", &self.mems.len())
            .finish_non_exhaustive()
    }
}

impl Drop for CheckpointCut {
    fn drop(&mut self) {
        self.pins.unpin(&self.pinned);
    }
}

/// Sirf tests: `write_to` yahan ruk kar `Err` de.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckpointCrash {
    /// Tables link hui, MemTables aur manifest baaki.
    AfterLinks,
    /// Saari SSTables bani, manifest nahi.
    BeforeManifest,
    /// Folder poora, par `checkpoint` ka aakhri rename baaki.
    BeforeRename,
}

/// Sirf tests: install yahan ruk kar `Err` de, bina kuch saaf kiye (jaise process wahin mara).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstallCrash {
    /// Nayi SSTables live folder mein, baaki kuch nahi.
    FilesMoved,
    /// Naya WAL ban chuka, manifest purana.
    WalReady,
    /// Manifest naya, purani files ab bhi padi hain.
    Committed,
}

// Hard link; doosri volume ya link na maanne wali filesystem par poori copy. `true` = link bana.
fn link_or_copy(from: &Path, to: &Path) -> io::Result<bool> {
    if fs::hard_link(from, to).is_ok() {
        return Ok(true);
    }
    // Copy adhoori reh sakti hai (link ki tarah atomic nahi), isliye fsync zaroori.
    fs::copy(from, to)?;
    fs::OpenOptions::new().write(true).open(to)?.sync_all()?;
    Ok(false)
}

impl CheckpointCut {
    /// Tasveer ko `dir` mein likho (folder khaali ya na bana ho). Memory: ek MemTable jitni, database kitna bhi bada ho.
    ///
    /// Beech mein fail ho to folder adhoora reh jaata hai: caller use hata de. (Poora-ya-kuch-nahi chahiye to
    /// [`Db::checkpoint`].)
    pub fn write_to(&self, dir: &Path) -> Result<Checkpoint> {
        fs::create_dir_all(dir)?;
        if fs::read_dir(dir)?.next().is_some() {
            return Err(StorageError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("checkpoint folder {} khaali nahi", dir.display()),
            )));
        }
        let mut edit = VersionEdit {
            next_file_id: Some(self.next_file_id),
            // WAL koi saath nahi jaata.
            min_log: Some(self.next_file_id),
            compact_pointers: self
                .manifest
                .compact_pointers
                .iter()
                .map(|(&level, key)| (level, key.clone()))
                .collect(),
            families: FamilyEdit {
                defs: self.manifest.families.values().cloned().collect(),
                pointers: self
                    .manifest
                    .family_pointers
                    .iter()
                    .map(|(&(f, level), key)| (f, level, key.clone()))
                    .collect(),
                ..FamilyEdit::default()
            },
            ..VersionEdit::default()
        };
        let mut linked = 0;
        for (&family, state) in &self.state.families {
            for (level, table) in state
                .levels
                .iter()
                .enumerate()
                .flat_map(|(n, l)| l.iter().map(move |t| (n as u32, t)))
            {
                if link_or_copy(&sst_path(&self.dir, table.id), &sst_path(dir, table.id))? {
                    linked += 1;
                }
                edit.add_tables.push((table.id, level));
                if family != DEFAULT_FAMILY {
                    let meta = TableFamily {
                        family,
                        age: table.age,
                        time: table.time,
                    };
                    edit.families.tables.push((table.id, meta));
                }
            }
        }
        #[cfg(test)]
        self.crash_if(CheckpointCrash::AfterLinks)?;
        for (id, imm) in &self.mems {
            write_memtable_classified(
                &imm.mem,
                &sst_path(dir, *id),
                self.sstable,
                self.filter.as_deref(),
            )?;
            edit.add_tables.push((*id, 0));
            if imm.family != DEFAULT_FAMILY {
                let meta = TableFamily {
                    family: imm.family,
                    age: *id,
                    time: self.time,
                };
                edit.families.tables.push((*id, meta));
            }
        }
        sync_dir(dir)?;
        #[cfg(test)]
        self.crash_if(CheckpointCrash::BeforeManifest)?;
        // Manifest sabse aakhir mein: jo files wo ginata hai wo sab pehle se pakki hain.
        let (mut manifest, _) = Manifest::open(dir)?;
        manifest.append(&edit)?;
        drop(manifest);
        sync_dir(dir)?;
        let mut files = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            files.push(CheckpointFile {
                name: entry.file_name().to_string_lossy().into_owned(),
                size: entry.metadata()?.len(),
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Checkpoint {
            dir: dir.to_path_buf(),
            files,
            linked,
        })
    }

    #[cfg(test)]
    fn crash_if(&self, point: CheckpointCrash) -> Result<()> {
        if self.crash == Some(point) {
            return Err(io::Error::other(format!("test crash: {point:?}")).into());
        }
        Ok(())
    }
}

/// Checkpoint ka khula, jaancha hua folder (bina background threads ke, sirf padhne ke liye). Install isi se hota hai.
pub struct StagedCheckpoint {
    dir: PathBuf,
    manifest: ManifestState,
    state: LsmState,
}

impl std::fmt::Debug for StagedCheckpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StagedCheckpoint")
            .field("dir", &self.dir)
            .field("tables", &self.manifest.tables.len())
            .finish_non_exhaustive()
    }
}

impl StagedCheckpoint {
    /// `dir` ka manifest aur saari tables ka dhaancha jaancho: har ginayi file maujood, footer / index sahi, levels
    /// overlap nahi karte, ids seema mein. Poore data ke crc ke liye [`StagedCheckpoint::verify`].
    pub fn open(dir: &Path) -> Result<Self> {
        // Checkpoint hamesha manifest ke saath aata hai; na ho to `Manifest::open` khaali database bana deta.
        if !dir.join("MANIFEST").exists() {
            return Err(StorageError::Corruption(format!(
                "{} checkpoint nahi hai (MANIFEST nahi mila)",
                dir.display()
            )));
        }
        let (_, manifest) = Manifest::open(dir)?;
        let biggest = manifest
            .tables
            .keys()
            .copied()
            .chain(manifest.table_families.values().map(|t| t.age))
            .chain([manifest.next_file_id])
            .max()
            .unwrap_or(0);
        if biggest > MAX_FOREIGN_ID {
            return Err(StorageError::Corruption(format!(
                "checkpoint ke manifest mein file id {biggest} (seema {MAX_FOREIGN_ID})"
            )));
        }
        let ctx = TableCtx {
            cache: None,
            metrics: Arc::new(Metrics::default()),
        };
        let (families, routes) = load_families(dir, &manifest, &ctx, 1)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            manifest,
            state: LsmState {
                families: families
                    .into_iter()
                    .map(|(id, f)| (id, Arc::new(f)))
                    .collect(),
                routes: Arc::new(routes),
            },
        })
    }

    /// Har SSTable ke har block ka crc jaancho (poora data padhta hai).
    pub fn verify(&self) -> Result<()> {
        self.state.tables().try_for_each(|t| t.table.verify())
    }

    /// Manifest jin SSTable files ko ginata hai unke naam.
    pub fn table_names(&self) -> Vec<String> {
        self.manifest
            .tables
            .keys()
            .map(|id| format!("{id:06}.sst"))
            .collect()
    }

    /// MVCC `key` ki sabse nayi value (delete / na ho to `None`). Install se pehle marker jaanchne ke liye.
    pub fn get_latest(&self, key: &[u8]) -> Result<Option<Value>> {
        latest(&self.state, key)
    }
}

// `state` mein MVCC `key` ka sabse naya version. Sirf seedhi values ke liye (merge wali keys nahi).
fn latest(state: &LsmState, key: &[u8]) -> Result<Option<Value>> {
    let start = encode_key(key, Ts(u64::MAX));
    let mut end = encode_key(key, Ts(0));
    end.push(0);
    let mut sources: Vec<Box<dyn Iterator<Item = EntryResult>>> = Vec::new();
    for id in state.routes.families_in(&start, &end) {
        push_sources(&mut sources, state.family(id), &start, &end);
    }
    for item in MergeIterator::new(sources) {
        if let (_, Entry::Put(stored)) = item? {
            return Ok(decode_value(&stored)?.map(|(value, _)| value));
        }
    }
    Ok(None)
}

/// Live folder mein aa chuki (par abhi kisi ko na dikhne wali) nayi SSTables. Commit na ho to drop par hat jaati hain.
pub struct PreparedInstall {
    dir: PathBuf,
    manifest: ManifestState,
    state: LsmState,
    // Kya drop par files hataani hain.
    owned: bool,
}

impl std::fmt::Debug for PreparedInstall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedInstall")
            .field("tables", &self.manifest.tables.len())
            .finish_non_exhaustive()
    }
}

impl PreparedInstall {
    /// Aane wale data mein MVCC `key` ki sabse nayi value.
    pub fn get_latest(&self, key: &[u8]) -> Result<Option<Value>> {
        latest(&self.state, key)
    }
}

impl Drop for PreparedInstall {
    fn drop(&mut self) {
        if self.owned {
            for id in self.manifest.tables.keys() {
                let _ = fs::remove_file(sst_path(&self.dir, *id));
            }
        }
    }
}

// `installing` flag ko har raaste par wapas neeche karta hai.
struct Installing<'a>(&'a AtomicBool);

impl Drop for Installing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Db {
    /// Abhi ki tasveer lo: is pal tak ke saare writes (har family ke), baad ka koi nahi. Data ki copy nahi hoti; disk ka
    /// kaam [`CheckpointCut::write_to`] mein, bina writes roke.
    pub fn begin_checkpoint(&self) -> Result<CheckpointCut> {
        let inner = &self.inner;
        let mut ws = inner.lock_write()?;
        inner.check_error()?;
        let ids: Vec<u32> = ws.active.keys().copied().collect();
        // Sab families ek saath freeze: WAL ke kram mein yahi cut hai.
        inner.rotate(&mut ws, &ids)?;
        let manifest = {
            let guard = inner.manifest.lock().map_err(|_| poisoned("manifest"))?;
            guard.state().clone()
        };
        // Pins ka lock tasveer ke aar-paar: compaction pehle state badalti hai, phir file hataati hai. To file ya to is
        // tasveer mein nahi, ya uske delete se pehle pin ho chuki.
        let (state, pinned) = {
            let mut pins = inner.pins.lock();
            let state = inner.snapshot();
            let pinned: Vec<u64> = state.tables().map(|t| t.id).collect();
            for id in &pinned {
                *pins.held.entry(*id).or_insert(0) += 1;
            }
            (state, pinned)
        };
        let mut frozen: Vec<Arc<ImmMem>> = state
            .families
            .values()
            .flat_map(|f| f.immutables.iter().cloned())
            .collect();
        // Purane se naye: L0 mein bada id = naya data.
        frozen.sort_by_key(|i| (i.end_wal, i.family));
        let mems = frozen.into_iter().map(|i| (inner.alloc_id(), i)).collect();
        drop(ws);
        Ok(CheckpointCut {
            dir: inner.dir.clone(),
            state,
            mems,
            manifest,
            next_file_id: inner.next_file_id.load(Ordering::SeqCst),
            time: inner.now_secs(),
            sstable: inner.options.sstable,
            filter: inner
                .filter
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            pinned,
            pins: Arc::clone(&inner.pins),
            #[cfg(test)]
            crash: None,
        })
    }

    /// Chalte Db ka poora checkpoint `dir` mein (folder pehle se na ho). `dir` ya to poora banta hai ya banta hi nahi:
    /// kaam `<dir>.partial` mein hota hai, aakhir mein rename. Writes is dauran chalti rehti hain.
    pub fn checkpoint(&self, dir: impl AsRef<Path>) -> Result<Checkpoint> {
        self.checkpoint_from(&self.begin_checkpoint()?, dir.as_ref())
    }

    pub(crate) fn checkpoint_from(&self, cut: &CheckpointCut, dir: &Path) -> Result<Checkpoint> {
        if dir.exists() {
            return Err(StorageError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} pehle se hai", dir.display()),
            )));
        }
        let mut partial = dir.as_os_str().to_owned();
        partial.push(".partial");
        let partial = PathBuf::from(partial);
        // Pichhle crash ka adhoora folder.
        if partial.exists() {
            fs::remove_dir_all(&partial)?;
        }
        let mut done = cut.write_to(&partial)?;
        #[cfg(test)]
        cut.crash_if(CheckpointCrash::BeforeRename)?;
        fs::rename(&partial, dir)?;
        if let Some(parent) = dir.parent() {
            sync_dir(parent)?;
        }
        done.dir = dir.to_path_buf();
        Ok(done)
    }

    /// Checkpoint ki SSTables ko naye ids ke saath apne folder mein lao aur kholo. Abhi kisi reader ko kuch nahi dikhta;
    /// [`Db::commit_install`] tak purana data hi chalta hai. `staged` ka folder iske baad kisi kaam ka nahi.
    pub fn prepare_install(&self, staged: StagedCheckpoint) -> Result<PreparedInstall> {
        let inner = &self.inner;
        inner.check_error()?;
        let from = staged.dir.clone();
        let source = staged.manifest.clone();
        // Rename se pehle hamare apne handles band.
        drop(staged);
        // Hamare naye ids checkpoint ki har id aur age se bade hon, taaki aage ke flush hamesha "naye" ginein jaayein.
        inner
            .next_file_id
            .fetch_max(source.next_file_id, Ordering::SeqCst);
        let mut ready = PreparedInstall {
            dir: inner.dir.clone(),
            manifest: ManifestState {
                compact_pointers: source.compact_pointers.clone(),
                families: source.families.clone(),
                family_pointers: source.family_pointers.clone(),
                ..ManifestState::default()
            },
            state: LsmState {
                families: BTreeMap::new(),
                routes: Arc::default(),
            },
            owned: true,
        };
        // Badhte id ke kram mein: naye ids mein bhi wahi purana-naya kram.
        for (&old, &level) in &source.tables {
            let id = inner.alloc_id();
            // Pehle naam darj, phir file: beech mein fail ho to Drop use hata de.
            ready.manifest.tables.insert(id, level);
            if let Some(meta) = source.table_families.get(&old) {
                ready.manifest.table_families.insert(id, *meta);
            }
            let (src, dst) = (sst_path(&from, old), sst_path(&inner.dir, id));
            if fs::rename(&src, &dst).is_err() {
                link_or_copy(&src, &dst)?;
            }
        }
        sync_dir(&inner.dir)?;
        #[cfg(test)]
        if inner.install_crash_at(InstallCrash::FilesMoved) {
            ready.owned = false;
            return Err(io::Error::other("test crash: FilesMoved").into());
        }
        let (families, routes) = load_families(
            &inner.dir,
            &ready.manifest,
            &inner.ctx,
            inner.options.max_levels,
        )?;
        ready.state = LsmState {
            families: families
                .into_iter()
                .map(|(id, f)| (id, Arc::new(f)))
                .collect(),
            routes: Arc::new(routes),
        };
        Ok(ready)
    }

    /// Poora database `ready` wale data se badlo, ek jhatke mein. `Err` par: commit se pehle ki gadbad ho to purana data
    /// waisa hi chalta rehta hai; baad ki ho to Db fail-stop hai aur agla open poora purana ya poora naya data dega.
    ///
    /// Purani writes is Db par bekaar ho jaati hain, aur chalte iterators apna purana data poora padhte hain. Upar ki
    /// layers (transactions, caches) ko sambhalna caller ka kaam hai.
    pub fn commit_install(&self, ready: PreparedInstall) -> Result<()> {
        let inner = &self.inner;
        inner.installing.store(true, Ordering::SeqCst);
        let flag = Installing(&inner.installing);
        loop {
            // Har family ka compaction lock: koi compaction purani tables ka nateeja naye manifest mein na likhe.
            let ctls: Vec<(u32, Arc<FamilyCtl>)> = inner
                .snapshot()
                .families
                .iter()
                .map(|(&id, f)| (id, Arc::clone(&f.ctl)))
                .collect();
            let _compactions = ctls
                .iter()
                .map(|(_, c)| c.compaction.lock().map_err(|_| poisoned("compaction")))
                .collect::<Result<Vec<_>>>()?;
            // Chalta flush poora ho le, naya shuru na ho.
            let _flush = inner
                .flush_gate
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut ws = inner.lock_write()?;
            // Is beech nayi family bani ho to uska lock hamare paas nahi: dobara.
            if !inner
                .snapshot()
                .families
                .keys()
                .eq(ctls.iter().map(|(id, _)| id))
            {
                continue;
            }
            inner.swap_in(&mut ws, ready)?;
            break;
        }
        drop(flag);
        inner.notify_space();
        inner.notify_compactors();
        Ok(())
    }

    /// Sirf tests: agla install `point` par ruk jaaye.
    #[cfg(test)]
    pub(crate) fn crash_next_install(&self, point: InstallCrash) {
        *self
            .inner
            .install_crash
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(point);
    }
}

impl Inner {
    #[cfg(test)]
    fn install_crash_at(&self, point: InstallCrash) -> bool {
        *self
            .install_crash
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            == Some(point)
    }

    // Asli badlav. Caller ke paas saare compaction locks, flush gate aur `write` lock hain.
    fn swap_in(
        &self,
        ws: &mut MutexGuard<'_, WriteState>,
        mut ready: PreparedInstall,
    ) -> Result<()> {
        self.check_error()?;
        // Purane writers ko unka jawab mile, aur commit fail hua to purana WAL poora ho.
        self.drain(ws)?;
        // Jo record WAL mein ja chuka par MemTable mein abhi nahi pahuncha (0061), wo purane data mein hi poora ho.
        self.settle(ws);
        let new_id = self.alloc_id();
        let path = wal_path(&self.dir, new_id);
        let new_wal = Wal::open(&path, self.options.sync_mode)?;
        let handle: Arc<File> = Arc::new(new_wal.clone_file()?);
        sync_dir(&self.dir)?;
        #[cfg(test)]
        if self.install_crash_at(InstallCrash::WalReady) {
            ready.owned = false;
            return Err(io::Error::other("test crash: WalReady").into());
        }
        ready.manifest.min_log = new_id;
        ready.manifest.next_file_id = self.next_file_id.load(Ordering::SeqCst);
        let committed = self
            .manifest
            .lock()
            .map_err(|_| poisoned("manifest"))?
            .replace(ready.manifest.clone());
        match committed {
            Ok(true) => {}
            Ok(false) => {
                // Commit hua hi nahi: naya WAL aur (Drop se) nayi tables hatao, purana data chalta rahe.
                drop((handle, new_wal));
                let _ = fs::remove_file(&path);
                return Err(io::Error::other(
                    "naya manifest nahi likh paaye; purana data waisa hi hai",
                )
                .into());
            }
            Err(e) => {
                // Pata nahi disk par kaun sa manifest bachega: dono ki files chhodo, faisla agla open karega.
                ready.owned = false;
                self.set_error(&e);
                return Err(e);
            }
        }
        // ---- commit ho chuka: aage kuch bhi fail ho kar purane data par nahi laut sakta.
        ready.owned = false;
        let old_wal = std::mem::replace(&mut ws.wal_id, new_id);
        drop(std::mem::replace(&mut ws.wal, new_wal));
        ws.group_bytes = 0;
        ws.active.clear();
        let mut wals: Vec<u64> = std::mem::take(&mut ws.sealed).into_keys().collect();
        wals.push(old_wal);
        self.lock_group().handle = handle;
        self.group_cv.notify_all();
        let next = LsmState {
            families: std::mem::take(&mut ready.state.families),
            routes: Arc::clone(&ready.state.routes),
        };
        let old = self.snapshot();
        self.update_state(|_| next);
        #[cfg(test)]
        if self.install_crash_at(InstallCrash::Committed) {
            return Err(io::Error::other("test crash: Committed").into());
        }
        // Safai; jo reh jaaye wo agle open par hat-ti hai.
        for table in old.tables() {
            self.remove_sst(table.id);
        }
        for id in wals {
            let _ = fs::remove_file(wal_path(&self.dir, id));
        }
        tracing::info!(
            tables = ready.manifest.tables.len(),
            "checkpoint install hua: poora data badal gaya"
        );
        Ok(())
    }
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
