//! Raft snapshot = database ka checkpoint, files ke roop mein, tukdon mein (Day 68, decision 0060).
//!
//! # Bhejne wala (leader)
//! `get_current_snapshot` sirf ek **cut** leta hai (tez, apply ke saath serial, isliye marker aur data ek hi pal ke).
//! Files banana ([`Outgoing::materialize`]) aur bhejna replication task mein hota hai: na apply rukta hai na heartbeat.
//!
//! # Wire (`Transport::call` ke teen naye `kind`; purana `snapshot` = JSON format 0/1 ab bhi chalta hai)
//! 1. `snap_begin`: JSON [`Begin`] (version, vote, meta, files ki list). Jawab [`BeginReply`]: session, aur kaun si files
//!    pichhli tooti koshish se pehle hi poori hain.
//! 2. `snap_chunk`: `[1][session u64][file u32][offset u64][file_crc u32][crc u32][bytes]` (LE). `crc` = header + bytes ka;
//!    `file_crc` = file ke shuru se is tukde tak ka.
//! 3. `snap_end`: poore checkpoint ki jaanch, phir Raft ko install. Jawab wahi jo purane `snapshot` ka tha.
//!
//! # Lene wala
//! Files `<db>/snap/in-*` mein; har file poori hote hi disk se jaanchi jaati hai. Live data `snap_end` ke baad ek atomic
//! manifest badlav se badalta hai. Peer ki batayi har cheez (naam, size, ginti, offset) par shak: naam sirf hamari apni
//! banawat ke, isliye folder se bahar kuch nahi likha ja sakta. RAM: ek tukda.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use openraft::raft::SnapshotResponse;
use openraft::type_config::alias::{SnapshotMetaOf, SnapshotOf, VoteOf};
use serde::{Deserialize, Serialize};
use wisedb_exec::Executor;
use wisedb_storage::{CheckpointCut, PreparedInstall, SsTable, StagedCheckpoint};

use crate::sm::{read_applied, Applied, APPLIED};
use crate::types::TypeConfig;

/// `snap_*` messages ka format.
const STREAM_VERSION: u8 = 1;
/// Ek tukda isse bada nahi (bhejne wale ki setting bhi yahin tak).
pub(crate) const MAX_CHUNK: usize = 4 << 20;
/// Tukde ka header.
pub(crate) const CHUNK_HEADER: usize = 1 + 8 + 4 + 8 + 4 + 4;
/// Ek snapshot mein itni files tak.
const MAX_FILES: usize = 200_000;
/// `snap_begin` ka JSON itna bada tak (files ki list + membership).
const MAX_BEGIN: usize = 32 << 20;
/// Manifest poora RAM mein padha jaata hai, isliye uski seema.
const MAX_MANIFEST: u64 = 64 << 20;
/// Isse bada checkpoint purane (JSON wale) node ko nahi bheja jaata: JSON poora RAM mein banta hai aur kai guna phoolta hai.
const MAX_JSON_SOURCE: u64 = 64 << 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// openraft ke haath mein ghoomne wala snapshot. Data RAM mein nahi hota (siwaay purane JSON format ke).
pub enum SnapshotData {
    /// Sirf jaankari: `build_snapshot` ka nateeja, jiska openraft bas meta dekhta hai.
    MetaOnly,
    /// Purana format (0/1): poora data ek JSON mein. Purane leader se aata hai.
    Json(Vec<u8>),
    /// Bhejne layak checkpoint.
    Outgoing(Arc<Outgoing>),
    /// Aaya hua, jaancha hua, lagne ko taiyaar checkpoint.
    Staged(Box<StagedInstall>),
}

/// Jaanch paar kar chuka checkpoint: tables live folder mein hain par abhi kisi ko dikhti nahi.
pub struct StagedInstall {
    pub(crate) ready: PreparedInstall,
    pub(crate) ann: PathBuf,
    // Drop par staging folder hat jaata hai.
    _root: TempTree,
}

// Ek folder jo drop par (bachi files samet) hat jaata hai.
struct TempTree(PathBuf);

impl Drop for TempTree {
    fn drop(&mut self) {
        // Na hate to agle startup par saaf hoga.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bhejne wala checkpoint. Kai nodes ek saath isi ko padh sakte hain; aakhri Arc jaate hi files hat jaati hain.
pub struct Outgoing {
    meta: SnapshotMetaOf<TypeConfig>,
    // Marker ki cluster ghadi (JSON fallback ke liye).
    now: u64,
    tag: String,
    // Pehli baar bhejte waqt files banti hain; ban jaane par cut (aur uske pins) chhoot jaata hai.
    cut: Mutex<Option<CheckpointCut>>,
    files: OnceLock<Vec<SendFile>>,
    used: Mutex<Instant>,
    root: TempTree,
}

#[derive(Clone, Debug)]
pub(crate) struct SendFile {
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) path: PathBuf,
}

impl Outgoing {
    fn index(&self) -> u64 {
        self.meta.last_log_id.as_ref().map_or(0, |l| l.index)
    }

    /// Files disk par banao (pehli baar), aur unki list do. Blocking.
    pub(crate) fn materialize(&self) -> io::Result<&[SendFile]> {
        let mut cut = lock(&self.cut);
        if let Some(files) = self.files.get() {
            return Ok(files);
        }
        let Some(source) = cut.as_ref() else {
            return Err(io::Error::other("snapshot ka cut nahi hai"));
        };
        let db = self.root.0.join("db");
        let made = source.write_to(&db).map_err(|e| {
            // Adhoora folder agli koshish ko na roke.
            let _ = fs::remove_dir_all(&db);
            io::Error::other(e.to_string())
        })?;
        let mut files: Vec<SendFile> = made
            .files
            .into_iter()
            .map(|f| SendFile {
                path: db.join(&f.name),
                name: f.name,
                size: f.size,
            })
            .collect();
        if let Ok(entries) = fs::read_dir(self.root.0.join("ann")) {
            for e in entries.flatten() {
                files.push(SendFile {
                    name: format!("ann/{}", e.file_name().to_string_lossy()),
                    size: e.metadata()?.len(),
                    path: e.path(),
                });
            }
        }
        *cut = None;
        Ok(self.files.get_or_init(|| files))
    }

    pub(crate) fn meta(&self) -> &SnapshotMetaOf<TypeConfig> {
        &self.meta
    }

    fn touch(&self) {
        *lock(&self.used) = Instant::now();
    }

    /// Purane node ke liye wahi pal JSON (format 1) mein. Checkpoint ki copy ko database ki tarah khol kar.
    pub(crate) fn to_json(&self) -> Result<Vec<u8>, String> {
        let files = self.materialize().map_err(text)?;
        let bytes: u64 = files.iter().map(|f| f.size).sum();
        if bytes > MAX_JSON_SOURCE {
            return Err(format!(
                "peer purana hai (sirf JSON snapshot samajhta hai) aur database {bytes} bytes ka: pehle us node ko \
                 upgrade karo"
            ));
        }
        let copy = TempTree(self.root.0.join("json"));
        fs::create_dir_all(&copy.0).map_err(text)?;
        // Link nahi, copy: khula database manifest mein likhta hai.
        for f in files.iter().filter(|f| !f.name.contains('/')) {
            fs::copy(&f.path, copy.0.join(&f.name)).map_err(text)?;
        }
        let engine = wisedb_storage::MvccDb::open(&copy.0).map_err(text)?;
        let manager = wisedb_txn::TxnManager::open(Arc::new(engine)).map_err(text)?;
        crate::sm::json_snapshot(&wisedb_model::ModelDb::new(manager), self.now)
            .map(|(_, data)| data)
            .map_err(text)
    }
}

/// Snapshot bhejne / lene ki ginti (monitoring aur tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotStats {
    /// Kitne tukde bheje.
    pub chunks_sent: u64,
    /// Kitne tukde aaye (sahi crc wale).
    pub chunks_received: u64,
    /// Tooti koshish ke baad kitni files dobara nahi bhejni padi.
    pub files_reused: u64,
    /// Is node par kitne checkpoint lage.
    pub installed: u64,
    /// Kitni baar purane node ke liye JSON bheja.
    pub json_sent: u64,
    /// Kitni baar log purge talaa, kyunki koi node abhi catch up kar raha tha.
    pub purge_deferred: u64,
}

#[derive(Default)]
struct Counters {
    chunks_sent: AtomicU64,
    chunks_received: AtomicU64,
    files_reused: AtomicU64,
    installed: AtomicU64,
    json_sent: AtomicU64,
    purge_deferred: AtomicU64,
}

// Ek peer ko bhejne ka haal: jab tak wo log se barabari na kar le, leader log purge nahi karta. Sirf **nayi** pragati par:
// band node ya har baar wahin atakne wala peer (disk bhari) koshishon se hi log ko hamesha ke liye nahi rok sakta.
struct Transfer {
    // Kis checkpoint ka.
    tag: String,
    sending: bool,
    // Is checkpoint mein sabse aage kahan tak pahunche (bytes, saari koshishein mila kar).
    best: u64,
    // Aakhri nayi pragati.
    touched: Instant,
    matched: Option<u64>,
}

impl Transfer {
    fn new(o: &Outgoing, sending: bool) -> Self {
        Self {
            tag: o.tag.clone(),
            sending,
            best: 0,
            touched: Instant::now(),
            matched: None,
        }
    }
}

// (mera last applied, har peer ka matched index)
type Progress = (u64, BTreeMap<u64, Option<u64>>);

/// Ek node ke snapshots ka hisaab: bhejne wala checkpoint, aane wala session, aur log rokne ka faisla.
///
/// Executor nahi pakadta: bhejne wale task Raft band hone ke baad bhi thodi der jee sakte hain, aur tab database band
/// hona chahiye.
pub struct Snapshots {
    dir: PathBuf,
    // Is process ki pehchaan: isi `source` ki isi naam aur size ki SSTable = wahi file (ids dobara use nahi hote).
    source: u64,
    chunk: usize,
    // Itni der koi pragati nahi = chhoda hua transfer / session.
    idle: Duration,
    // Snapshot ke baad kitna log bachta hai (`NodeOptions::keep_after_snapshot`).
    keep: u64,
    next: AtomicU64,
    // Aakhri `build_snapshot` ka index: log isi ke `keep` peeche tak purge ho sakta hai.
    built: AtomicU64,
    current: Mutex<Option<Arc<Outgoing>>>,
    transfers: Mutex<HashMap<u64, Transfer>>,
    progress: OnceLock<Box<dyn Fn() -> Progress + Send + Sync>>,
    session: Mutex<Option<Session>>,
    counters: Counters,
}

impl Snapshots {
    /// `db_dir` ke andar `snap/` mein kaam. Pichhle process ke bache folder abhi saaf hote hain.
    pub fn new(db_dir: &Path, chunk: usize, idle: Duration, keep: u64) -> Arc<Self> {
        let dir = db_dir.join("snap");
        if let Ok(entries) = fs::read_dir(&dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("in-") || name.starts_with("out-") {
                    if let Err(e) = fs::remove_dir_all(e.path()) {
                        tracing::warn!(error = %e, name, "purana snapshot folder nahi hata");
                    }
                }
            }
        }
        Arc::new(Self {
            dir,
            source: RandomState::new().build_hasher().finish(),
            chunk: chunk.clamp(1, MAX_CHUNK),
            idle,
            keep,
            next: AtomicU64::new(1),
            built: AtomicU64::new(0),
            current: Mutex::new(None),
            transfers: Mutex::default(),
            progress: OnceLock::new(),
            session: Mutex::new(None),
            counters: Counters::default(),
        })
    }

    /// Raft ban jaane ke baad: peers ki pragati kahan se padhni hai.
    pub(crate) fn watch(&self, progress: impl Fn() -> Progress + Send + Sync + 'static) {
        let _ = self.progress.set(Box::new(progress));
    }

    /// Chhode hue checkpoint aur sessions ki background safai.
    pub(crate) fn spawn_reaper(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let every = (self.idle / 2).max(Duration::from_millis(20));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let Some(me) = weak.upgrade() else {
                    return;
                };
                // Folder hatana blocking kaam hai.
                let _ = tokio::task::spawn_blocking(move || me.reap()).await;
            }
        });
    }

    fn reap(&self) {
        let old = {
            let mut current = lock(&self.current);
            let idle = current
                .as_ref()
                .is_some_and(|o| lock(&o.used).elapsed() >= self.idle);
            if idle {
                current.take()
            } else {
                None
            }
        };
        drop(old); // lock ke bahar: files hatana
        let old = {
            let mut session = lock(&self.session);
            let idle = session
                .as_ref()
                .is_some_and(|s| s.touched.elapsed() >= self.idle);
            if idle {
                tracing::warn!("adhoora snapshot bahut der se ruka tha: hata diya");
                session.take()
            } else {
                None
            }
        };
        drop(old);
    }

    /// Ab tak ki ginti.
    pub fn stats(&self) -> SnapshotStats {
        let c = &self.counters;
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        SnapshotStats {
            chunks_sent: get(&c.chunks_sent),
            chunks_received: get(&c.chunks_received),
            files_reused: get(&c.files_reused),
            installed: get(&c.installed),
            json_sent: get(&c.json_sent),
            purge_deferred: get(&c.purge_deferred),
        }
    }

    pub(crate) fn note_installed(&self) {
        self.counters.installed.fetch_add(1, Ordering::Relaxed);
    }

    // ---- bhejna

    // Is process mein kabhi na dohraya jaane wala naam: purane folder ki der se hui safai naye ko na chhue.
    fn fresh_dir(&self, kind: &str) -> io::Result<(TempTree, u64)> {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let root = self.dir.join(format!("{kind}-{:016x}-{n}", self.source));
        fs::create_dir_all(&root)?;
        Ok((TempTree(root), n))
    }

    /// Log `index` tak ka snapshot bana maana gaya: leader ab uske peeche ka log purge kar sakta hai.
    pub(crate) fn note_built(&self, index: u64) {
        self.built.fetch_max(index, Ordering::SeqCst);
    }

    /// Abhi bhejne layak checkpoint. State machine worker par chalta hai (apply ke saath serial), isliye cut aur marker ek
    /// hi pal ke. Haal hi wala tab tak dobara chalta hai jab tak uske aage ka log bacha hai.
    pub(crate) fn outgoing(&self, exec: &Executor) -> io::Result<Option<Arc<Outgoing>>> {
        let mut current = lock(&self.current);
        if let Some(o) = &*current {
            // Purge `built - keep` se aage nahi jaata: iske aage ki entries leader ke paas hain.
            if o.index().saturating_add(self.keep) >= self.built.load(Ordering::SeqCst) {
                o.touch();
                return Ok(Some(Arc::clone(o)));
            }
        }
        let applied = read_applied(exec)?;
        if applied.log_id.is_none() {
            return Ok(None);
        }
        let (root, n) = self.fresh_dir("out")?;
        let cut = exec
            .db()
            .begin_checkpoint(&root.0.join("ann"))
            .map_err(|e| io::Error::other(e.to_string()))?;
        let made = Arc::new(Outgoing {
            now: applied.now,
            meta: applied.into_meta(),
            tag: format!("{:016x}-{n}", self.source),
            cut: Mutex::new(Some(cut)),
            files: OnceLock::new(),
            used: Mutex::new(Instant::now()),
            root,
        });
        *current = Some(Arc::clone(&made));
        Ok(Some(made))
    }

    /// Kya log purge (yaani nayi `build_snapshot`) abhi taalna chahiye? Haan, jab koi peer snapshot le raha ho, ya lekar log
    /// se barabari kar raha ho: warna uske pahunchne tak zaroori log ja chuka hota aur snapshot phir se shuru hota rehta.
    pub(crate) fn defer_purge(&self) -> bool {
        let mut transfers = lock(&self.transfers);
        if transfers.is_empty() {
            return false;
        }
        let (applied, peers) = self
            .progress
            .get()
            .map_or_else(Progress::default, |read| read());
        let idle = self.idle;
        transfers.retain(|peer, t| {
            match peers.get(peer) {
                // Ab hum leader nahi, ya peer cluster mein nahi. (Bhejte waqt metrics thode purane ho sakte hain.)
                None => return t.sending && t.touched.elapsed() < idle,
                Some(matched) if !t.sending => {
                    if matched.is_some_and(|m| m.saturating_add(self.keep) >= applied) {
                        return false; // barabar aa gaya
                    }
                    if *matched != t.matched {
                        t.matched = *matched;
                        t.touched = Instant::now();
                    }
                }
                Some(_) => {}
            }
            // Ruka hua yaad rehta hai: usi checkpoint ki agli koshish ko naya waqt nahi milta.
            true
        });
        let defer = transfers.values().any(|t| t.touched.elapsed() < idle);
        if defer {
            self.counters.purge_deferred.fetch_add(1, Ordering::Relaxed);
        }
        defer
    }

    /// Peer ne `snap_begin` maan liya: is tak data ja raha hai. (Usse pehle nahi: band peer par koshish pragati nahi.)
    pub(crate) fn sending(&self, peer: u64, o: &Outgoing) {
        o.touch();
        let mut transfers = lock(&self.transfers);
        match transfers.get_mut(&peer).filter(|t| t.tag == o.tag) {
            Some(t) => t.sending = true,
            None => {
                transfers.insert(peer, Transfer::new(o, true));
            }
        }
    }

    /// Ek tukda pahuncha; `position` = checkpoint ke shuru se ab tak ke bytes.
    pub(crate) fn sent_chunk(&self, peer: u64, o: &Outgoing, position: u64) {
        o.touch();
        self.counters.chunks_sent.fetch_add(1, Ordering::Relaxed);
        if let Some(t) = lock(&self.transfers).get_mut(&peer) {
            if position > t.best {
                t.best = position;
                t.touched = Instant::now();
            }
        }
    }

    /// Peer ne snapshot laga liya: ab use log se barabari karni hai.
    pub(crate) fn sent(&self, peer: u64, o: &Outgoing, reused: usize) {
        self.counters
            .files_reused
            .fetch_add(reused as u64, Ordering::Relaxed);
        lock(&self.transfers).insert(peer, Transfer::new(o, false));
    }

    pub(crate) fn note_json(&self) {
        self.counters.json_sent.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn chunk_size(&self) -> usize {
        self.chunk
    }
}

// ---- wire

/// `snap_begin`.
#[derive(Serialize, Deserialize)]
pub(crate) struct Begin {
    version: u8,
    pub(crate) vote: VoteOf<TypeConfig>,
    meta: SnapshotMetaOf<TypeConfig>,
    // Kis checkpoint ki files (bhejne wale process + number).
    source: String,
    files: Vec<(String, u64)>,
}

impl Begin {
    pub(crate) fn new(vote: VoteOf<TypeConfig>, o: &Outgoing, files: &[SendFile]) -> Self {
        Self {
            version: STREAM_VERSION,
            vote,
            meta: o.meta.clone(),
            source: o.tag.clone(),
            files: files.iter().map(|f| (f.name.clone(), f.size)).collect(),
        }
    }
}

/// `snap_begin` ka jawab.
#[derive(Serialize, Deserialize)]
pub(crate) struct BeginReply {
    pub(crate) session: u64,
    // Ye files (list mein number) pehle se poori hain.
    pub(crate) have: Vec<u32>,
    // `Some` = data bhejne ki zaroorat hi nahi (bada vote dekha, ya sab kuch pehle se hai).
    pub(crate) done: Option<SnapshotResponse<TypeConfig>>,
}

/// `snap_end`.
#[derive(Serialize, Deserialize)]
pub(crate) struct End {
    pub(crate) session: u64,
}

/// Bhejne wali file ka padhne wala haal.
pub(crate) struct FileReader {
    file: File,
    crc: crc32fast::Hasher,
    offset: u64,
    size: u64,
}

impl FileReader {
    pub(crate) fn open(f: &SendFile) -> io::Result<Self> {
        Ok(Self {
            file: File::open(&f.path)?,
            crc: crc32fast::Hasher::new(),
            offset: 0,
            size: f.size,
        })
    }

    /// Agla tukda (poora message); file khatam ho to `None`.
    pub(crate) fn next(
        &mut self,
        session: u64,
        index: u32,
        chunk: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        let len = (self.size - self.offset).min(chunk as u64) as usize;
        if len == 0 {
            return Ok(None);
        }
        let mut out = vec![0u8; CHUNK_HEADER + len];
        self.file.read_exact(&mut out[CHUNK_HEADER..])?;
        self.crc.update(&out[CHUNK_HEADER..]);
        out[0] = STREAM_VERSION;
        out[1..9].copy_from_slice(&session.to_le_bytes());
        out[9..13].copy_from_slice(&index.to_le_bytes());
        out[13..21].copy_from_slice(&self.offset.to_le_bytes());
        out[21..25].copy_from_slice(&self.crc.clone().finalize().to_le_bytes());
        let crc = chunk_crc(&out);
        out[25..29].copy_from_slice(&crc.to_le_bytes());
        self.offset += len as u64;
        Ok(Some(out))
    }
}

// Tukde ka crc: apni jagah (25..29) chhodkar sab kuch.
fn chunk_crc(message: &[u8]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(&message[..25]);
    h.update(&message[CHUNK_HEADER..]);
    h.finalize()
}

// ---- lena

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    Table,
    Manifest,
    Graph,
}

// Sirf wahi naam jo hamara apna checkpoint banata hai, bilkul usi shakal mein (`..`, `/`, `\`, drive, stream sab bahar).
fn kind_of(name: &str) -> Option<FileKind> {
    let number = |s: &str| {
        (!s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    if name == "MANIFEST" || name == "CURRENT" {
        return Some(FileKind::Manifest);
    }
    if let Some(n) = name.strip_suffix(".sst").and_then(number) {
        return (format!("{n:06}.sst") == name).then_some(FileKind::Table);
    }
    if let Some(n) = name.strip_prefix("MANIFEST-").and_then(number) {
        return (format!("MANIFEST-{n:06}") == name).then_some(FileKind::Manifest);
    }
    let id = name.strip_prefix("ann/")?.strip_suffix(".hnsw")?;
    let n = u32::try_from(number(id)?).ok()?;
    (n.to_string() == id).then_some(FileKind::Graph)
}

struct RecvFile {
    name: String,
    size: u64,
    kind: FileKind,
    done: bool,
}

// Jo file abhi likhi ja rahi hai.
struct Writing {
    index: usize,
    file: File,
    written: u64,
    crc: crc32fast::Hasher,
}

// Aata hua snapshot.
struct Session {
    id: u64,
    vote: VoteOf<TypeConfig>,
    meta: SnapshotMetaOf<TypeConfig>,
    source: String,
    files: Vec<RecvFile>,
    writing: Option<Writing>,
    touched: Instant,
    root: TempTree,
}

impl Session {
    // `kind_of` paas kar chuka naam: live database ki files `db/` mein, graph `ann/` mein.
    fn path(&self, f: &RecvFile) -> PathBuf {
        match f.kind {
            FileKind::Graph => self.root.0.join(&f.name),
            _ => self.root.0.join("db").join(&f.name),
        }
    }

    // Tukda likho. `Err((message, fatal))`: `fatal` = disk ki dikkat, poora session chhodo.
    fn write(&mut self, message: &[u8]) -> Result<(), (String, bool)> {
        let bad = |why: &str| (format!("snapshot ka tukda galat: {why}"), false);
        let disk = |e: io::Error| (format!("snapshot likhte waqt disk error: {e}"), true);
        let head = message.get(..CHUNK_HEADER).ok_or_else(|| bad("chhota"))?;
        let u32_at =
            |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let data = &message[CHUNK_HEADER..];
        if u32_at(25) != chunk_crc(message) {
            return Err(bad("crc nahi mila"));
        }
        if data.is_empty() || data.len() > MAX_CHUNK {
            return Err(bad("size"));
        }
        let index = u32_at(9) as usize;
        let offset = u64::from(u32_at(13)) | (u64::from(u32_at(17)) << 32);
        let file = self.files.get(index).ok_or_else(|| bad("anjaani file"))?;
        if file.done {
            return Err(bad("ye file poori ho chuki"));
        }
        let path = self.path(file);
        if offset == 0 {
            // Pichhli koshish ka tukda ho to shuru se.
            self.writing = Some(Writing {
                index,
                file: File::create(&path).map_err(disk)?,
                written: 0,
                crc: crc32fast::Hasher::new(),
            });
        }
        let w = self
            .writing
            .as_mut()
            .filter(|w| w.index == index && w.written == offset)
            .ok_or_else(|| bad("kram toota"))?;
        let end = offset + data.len() as u64;
        if end > file.size {
            return Err(bad("batayi size se zyada"));
        }
        w.file.write_all(data).map_err(disk)?;
        w.written = end;
        w.crc.update(data);
        if end < file.size {
            return Ok(());
        }
        // File poori: pakki karo, phir **disk se** jaancho.
        let Some(w) = self.writing.take() else {
            return Err(bad("kram toota"));
        };
        w.file.sync_all().map_err(disk)?;
        drop(w.file);
        let want = u32_at(21);
        if w.crc.finalize() != want {
            return Err(bad("poori file ka crc nahi mila"));
        }
        let sound = match file.kind {
            FileKind::Table => SsTable::open(&path).and_then(|t| t.verify()).map_err(text),
            _ => match file_crc(&path) {
                Ok(crc) if crc == want => Ok(()),
                Ok(_) => Err("disk par crc alag".into()),
                Err(e) => Err(e.to_string()),
            },
        };
        sound.map_err(|e| bad(&format!("{}: {e}", file.name)))?;
        self.files[index].done = true;
        Ok(())
    }
}

fn file_crc(path: &Path) -> io::Result<u32> {
    let mut file = File::open(path)?;
    let mut crc = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(crc.finalize());
        }
        crc.update(&buf[..n]);
    }
}

impl Snapshots {
    /// `snap_begin` (blocking). `own` = mera abhi ka vote.
    pub(crate) fn begin(
        &self,
        exec: &Executor,
        own: VoteOf<TypeConfig>,
        payload: &[u8],
    ) -> Result<BeginReply, String> {
        if payload.len() > MAX_BEGIN {
            return Err("snap_begin bahut bada".into());
        }
        // Version pehle: naye format ke baaki fields shayad samajh hi na aayein.
        #[derive(Deserialize)]
        struct Version {
            version: u8,
        }
        let v: Version = serde_json::from_slice(payload).map_err(text)?;
        if v.version != STREAM_VERSION {
            return Err(format!(
                "snapshot stream version {} is binary ko nahi aata",
                v.version
            ));
        }
        let begin: Begin = serde_json::from_slice(payload).map_err(text)?;
        let done = |vote| BeginReply {
            session: 0,
            have: Vec::new(),
            done: Some(SnapshotResponse::new(vote)),
        };
        // Purana leader: apna vote bata do, wo hat jaayega.
        if begin.vote < own {
            return Ok(done(own));
        }
        if read_applied(exec).map_err(text)?.log_id >= begin.meta.last_log_id {
            return Ok(done(begin.vote));
        }
        let mut names = HashSet::new();
        let mut total = 0u64;
        let mut files = Vec::with_capacity(begin.files.len().min(MAX_FILES));
        if begin.files.len() > MAX_FILES {
            return Err(format!("snapshot mein {} files", begin.files.len()));
        }
        for (name, size) in begin.files {
            let kind =
                kind_of(&name).ok_or_else(|| format!("snapshot mein galat file naam {name:?}"))?;
            if size == 0 || (kind == FileKind::Manifest && size > MAX_MANIFEST) {
                return Err(format!("{name}: size {size} nahi chalegi"));
            }
            total = total
                .checked_add(size)
                .ok_or("snapshot ki kul size bahut badi")?;
            if !names.insert(name.clone()) {
                return Err(format!("{name} do baar"));
            }
            files.push(RecvFile {
                name,
                size,
                kind,
                done: false,
            });
        }
        let mut slot = lock(&self.session);
        let (root, id) = self.fresh_dir("in").map_err(text)?;
        for sub in ["db", "ann"] {
            fs::create_dir_all(root.0.join(sub)).map_err(text)?;
        }
        let old = slot.take();
        let mut next = Session {
            id,
            vote: begin.vote,
            meta: begin.meta,
            source: begin.source,
            files,
            writing: None,
            touched: Instant::now(),
            root,
        };
        // Tooti koshish ki poori SSTables: usi process ki, usi naam aur size ki = wahi bytes (file kabhi nahi badalti).
        let mut have = Vec::new();
        if let Some(old) = old.filter(|o| process_of(&o.source) == process_of(&next.source)) {
            let ready: HashMap<&str, &RecvFile> = old
                .files
                .iter()
                .filter(|f| f.done && f.kind == FileKind::Table)
                .map(|f| (f.name.as_str(), f))
                .collect();
            for n in 0..next.files.len() {
                let f = &next.files[n];
                let same = ready.get(f.name.as_str()).filter(|r| r.size == f.size);
                if let Some(r) = same {
                    if fs::rename(old.path(r), next.path(f)).is_ok() {
                        next.files[n].done = true;
                        have.push(n as u32);
                    }
                }
            }
        }
        tracing::info!(
            files = next.files.len(),
            reused = have.len(),
            bytes = total,
            "snapshot aana shuru"
        );
        *slot = Some(next);
        Ok(BeginReply {
            session: id,
            have,
            done: None,
        })
    }

    /// `snap_chunk` (blocking).
    pub(crate) fn chunk(&self, message: &[u8]) -> Result<(), String> {
        if message.len() < CHUNK_HEADER || message[0] != STREAM_VERSION {
            return Err("snapshot ka tukda galat: header".into());
        }
        let mut id = [0u8; 8];
        id.copy_from_slice(&message[1..9]);
        let mut slot = lock(&self.session);
        let session = slot
            .as_mut()
            .filter(|s| s.id == u64::from_le_bytes(id))
            .ok_or("ye snapshot session ab nahi hai")?;
        session.touched = Instant::now();
        match session.write(message) {
            Ok(()) => {
                self.counters
                    .chunks_received
                    .fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err((why, fatal)) => {
                tracing::warn!(error = %why, "snapshot ka tukda thukraya");
                // Aadhi file kabhi aage nahi badhti; poori files agli koshish ke liye rehti hain.
                session.writing = None;
                if fatal {
                    // Disk bhari ho sakti hai: jagah turant khaali.
                    *slot = None;
                }
                Err(why)
            }
        }
    }

    /// `snap_end` (blocking): saari jaanch, aur tables live folder mein (abhi chhupi). Kuch bhi galat ho to staging hat
    /// jaati hai aur live data waisa hi rehta hai.
    pub(crate) fn finish(
        &self,
        exec: &Executor,
        id: u64,
    ) -> Result<(VoteOf<TypeConfig>, SnapshotOf<TypeConfig, SnapshotData>), String> {
        let session = {
            let mut slot = lock(&self.session);
            if slot.as_ref().is_none_or(|s| s.id != id) {
                return Err("ye snapshot session ab nahi hai".into());
            }
            if slot
                .as_ref()
                .is_some_and(|s| s.files.iter().any(|f| !f.done))
            {
                return Err("snapshot adhoora hai".into());
            }
            slot.take().ok_or("ye snapshot session ab nahi hai")?
        };
        let staged = StagedCheckpoint::open(&session.root.0.join("db")).map_err(text)?;
        // Manifest wahi tables ginaye jo aayi (aur jaanchi) hain.
        let sent: HashSet<&str> = session
            .files
            .iter()
            .filter(|f| f.kind == FileKind::Table)
            .map(|f| f.name.as_str())
            .collect();
        let named = staged.table_names();
        if named.len() != sent.len() || !named.iter().all(|n| sent.contains(n.as_str())) {
            return Err("snapshot ka manifest aur files mel nahi khaate".into());
        }
        // Data ka apna marker = Raft ko bataya gaya meta. Farak ho to entries chhoot jaati ya do baar lagti.
        let key = wisedb_model::meta_storage_key(APPLIED);
        let marker = staged
            .get_latest(&key)
            .map_err(text)?
            .ok_or("snapshot mein applied marker nahi")?;
        let marker: Applied = serde_json::from_slice(&marker).map_err(text)?;
        if marker.into_meta() != session.meta {
            return Err("snapshot ka marker aur meta alag hain".into());
        }
        let ready = exec.db().prepare_checkpoint(staged).map_err(text)?;
        let ann = session.root.0.join("ann");
        Ok((
            session.vote,
            SnapshotOf::<TypeConfig, SnapshotData> {
                meta: session.meta,
                snapshot: SnapshotData::Staged(Box::new(StagedInstall {
                    ready,
                    ann,
                    _root: session.root,
                })),
            },
        ))
    }
}

// `source` ka process wala hissa.
fn process_of(source: &str) -> &str {
    source.split('-').next().unwrap_or(source)
}

#[cfg(test)]
mod receive_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_file_names_are_accepted() {
        for ok in [
            "000001.sst",
            "1234567.sst",
            "MANIFEST",
            "CURRENT",
            "MANIFEST-000003",
            "ann/7.hnsw",
        ] {
            assert!(kind_of(ok).is_some(), "{ok}");
        }
        for bad in [
            "",
            "1.sst",
            "0000001.sst",
            "../000001.sst",
            "ann/../../x.hnsw",
            "ann/07.hnsw",
            "ann/+7.hnsw",
            "ann/99999999999.hnsw",
            "ann\\7.hnsw",
            "/etc/passwd",
            "C:\\x",
            "000001.sst:stream",
            "000001.wal",
            "LOCK",
            "MANIFEST-",
            "MANIFEST-3",
            "CURRENT.tmp",
            "000001.SST",
        ] {
            assert!(kind_of(bad).is_none(), "{bad}");
        }
    }
}
