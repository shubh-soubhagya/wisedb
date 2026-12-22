//! WiseDB transactions: Snapshot Isolation + optimistic (first-committer-wins) conflict check.
//!
//! # Model
//! - `begin` ek `read_ts` deta hai = ab tak ka aakhri committed ts. Transaction ko poori umar wahi snapshot dikhta hai.
//! - `put` / `delete` sirf local buffer mein jaate hain; disk par kuch nahi.
//! - `commit`: agar kisi aur transaction ne **meri likhi hui kisi key** ko mere `read_ts` ke baad commit kiya,
//!   to [`TxnError::Conflict`] (client retry kare). Warna saari writes ek hi atomic batch mein, ek naye `commit_ts` par.
//! - **Group commit (Day 35):** lock ke andar sirf conflict check, `commit_ts` baantna aur conflict history mein keys
//!   daalna hota hai. Disk write (`write_batch_at`, fsync) lock ke **bahar** hoti hai, isliye kai threads ke commits storage
//!   ke group commit mein ek fsync baant sakte hain. `last_committed` (naye readers ka `read_ts`) tab hi aage badhta hai jab
//!   us ts tak ke **saare** commits durable ho chuke hon; aur `commit` tab tak nahi lautta jab tak uska ts `last_committed`
//!   mein na aa jaye. Isse: commit order = ts order, koi reader aadha/chhed wala snapshot nahi dekhta.
//! - **Write fail ho to manager poisoned (fail-stop):** ek ts ka write fail hua to uske baad ke ts durable hokar bhi
//!   `last_committed` us ts se aage nahi badh sakte (chhed). Isliye sab aage ke `commit` `Poisoned` dete hain; process restart par
//!   storage se sahi state aati hai (dekho `docs/decisions/0028-group-commit.md`).
//!
//! # Kya guarantee hai, kya nahi
//! Snapshot Isolation hai, Serializable nahi: do transactions alag keys likhkar write-skew kar sakte hain
//! (dono ne ek doosre ki key padhi, dono ne apni likhi). Read-set validation baad mein jodi ja sakti hai.
//!
//! # Crash safety
//! Poora transaction ek `write_batch_at` = ek WAL record. Crash par ya to saari writes aati hain ya ek bhi nahi.
//! `last_ts` bhi usi batch mein ek reserved key mein likha jaata hai, isliye restart par ts peeche nahi jaata.
//!
//! # Seema
//! Ek `MvccDb` par ek hi `TxnManager` banao (dusra manager ts aur conflicts ek doosre ke nahi dekhega).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::iter::Peekable;
use std::ops::Bound;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use wisedb_storage::{MvccDb, MvccEngine, StorageError, Ts, WriteBatch};

/// Is prefix wali keys WiseDB ke andar ki hain; user inhe nahi likh sakta.
const RESERVED_PREFIX: &[u8] = b"\0wisedb\0";
/// Aakhri committed ts yahin likha jaata hai (har commit ke batch mein).
const LAST_TS_KEY: &[u8] = b"\0wisedb\0last_ts";

/// Transaction ke errors.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TxnError {
    /// Kisi aur transaction ne meri likhi key ko mere snapshot ke baad commit kar diya. Dobara try karo.
    #[error("write conflict: key kisi aur transaction ne commit kar di")]
    Conflict,
    /// Key `\0wisedb\0` se shuru hoti hai, jo andar ke kaam ke liye reserved hai.
    #[error("key ka prefix reserved hai")]
    ReservedKey,
    /// Is transaction par laga deadline (`Txn::set_deadline`) scan ke beech mein nikal gaya: kaam adhura chhoda.
    #[error("deadline nikal gaya: scan beech mein roka gaya")]
    DeadlineExceeded,
    /// Neeche ke storage ka error.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// Pehle kisi commit ka disk write fail ho chuka hai: manager ab koi commit nahi leta (restart karo). Jis commit ne ye
    /// error paya uska nateeja anjaan hai (data durable ho chuka ho sakta hai par ack nahi hua).
    #[error("txn manager poisoned (pehle ek commit ka write fail hua): {0}")]
    Poisoned(String),
    /// Write set `set_max_write_bytes` ki seema se bada (Day 44). Ye write juda nahi; transaction rollback karo.
    #[error("transaction bahut badi: {used} bytes, seema {limit}")]
    TooLarge {
        /// Ye write judne par kitne bytes hote.
        used: usize,
        /// Seema.
        limit: usize,
    },
}

// Write set ki har entry ka andaaza overhead (BTreeMap node, Bytes headers) key+value ke upar.
const WRITE_OVERHEAD: usize = 64;

/// Transactions ka result.
pub type TxnResult<T> = std::result::Result<T, TxnError>;

/// `Snapshot::scan` ka iterator.
pub type SnapshotScan<'a> = Box<dyn Iterator<Item = TxnResult<(Bytes, Bytes)>> + 'a>;

// Manager ki shared state (ek Mutex ke andar).
#[derive(Debug)]
struct State {
    // Aakhri ts jo kisi commit ko baanta gaya (durable ho ya na ho).
    last_allotted: u64,
    // Aakhri ts jahan tak ke SAARE commits durable hain: naye readers ka `read_ts` yahi hai.
    last_committed: u64,
    // `last_committed` se aage ke ts jo durable ho chuke par beech mein koi chhota ts abhi pending hai.
    durable: BTreeSet<u64>,
    // `Some` = kisi commit ka write fail hua; ab koi commit nahi.
    poisoned: Option<String>,
    // Key -> uska aakhri commit ts (sirf wo jo kisi chalte transaction ke liye maayne rakh sakte hain).
    recent: HashMap<Bytes, u64>,
    // Commits ka log, ts ke order mein: pruning ke liye (key-by-key `recent` scan na karna pade).
    log: VecDeque<(u64, Vec<Bytes>)>,
    // Chalte transactions ke `read_ts` aur har ts par kitne.
    active: BTreeMap<u64, usize>,
}

impl State {
    // GC watermark: chalte transactions mein sabse purana read_ts; koi nahi to aakhri commit.
    // Compaction isse purane (aur har key ke latest ke alawa) versions hata sakti hai, kyunki koi unhe dekhta nahi.
    fn watermark(&self) -> u64 {
        self.active
            .keys()
            .next()
            .copied()
            .unwrap_or(self.last_committed)
    }

    // Transaction khatam: active se hatao aur jo conflict history ab kisi ke kaam ki nahi use saaf karo.
    fn finish(&mut self, read_ts: u64) {
        if let Some(count) = self.active.get_mut(&read_ts) {
            *count -= 1;
            if *count == 0 {
                self.active.remove(&read_ts);
            }
        }
        // Commit sirf tab conflict banata hai jab uska ts kisi chalte transaction ke read_ts se bada ho.
        // Isliye `<= sabse purana read_ts` wali history bekaar hai. Koi chalta nahi to saari.
        let oldest = self.active.keys().next().copied().unwrap_or(u64::MAX);
        while let Some((ts, _)) = self.log.front() {
            if *ts > oldest {
                break;
            }
            let Some((ts, keys)) = self.log.pop_front() else {
                break;
            };
            for key in keys {
                // Key kisi nayi commit se overwrite ho chuki ho to wo entry rehne do.
                if self.recent.get(&key) == Some(&ts) {
                    self.recent.remove(&key);
                }
            }
        }
    }
}

/// Transactions ke counters ki tasveer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TxnStats {
    /// Shuru hue transactions (snapshots samet).
    pub begun: u64,
    /// Safal commits jinhone kuch likha.
    pub commits: u64,
    /// Read-only commits (kuch nahi likha).
    pub read_only_commits: u64,
    /// Write conflict se fail hue commits.
    pub conflicts: u64,
    /// Rollback ya bina commit ke drop hue.
    pub rollbacks: u64,
}

// Live counters (Relaxed: sirf ginti).
#[derive(Debug, Default)]
struct Counters {
    begun: AtomicU64,
    commits: AtomicU64,
    read_only_commits: AtomicU64,
    conflicts: AtomicU64,
    rollbacks: AtomicU64,
}

impl Counters {
    fn inc(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

// Test hook ka wrapper (`dyn Fn` Debug nahi hota, aur `TxnManager` Debug derive karta hai).
#[derive(Clone)]
struct Hook(Arc<dyn Fn(u64) + Send + Sync>);

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hook")
    }
}

/// Transactions ka manager: ts baantta hai aur conflicts pakadta hai.
#[derive(Debug)]
pub struct TxnManager {
    engine: Arc<MvccDb>,
    state: Mutex<State>,
    // `last_committed` aage badhne ya manager poison hone par jagao (commit apne ts ke durable-prefix mein aane ka intezaar karte hain).
    durable_cv: Condvar,
    counters: Counters,
    // Sirf tests: agla disk write fail karo / har write se pehle (ts ke saath) ek hook chalao (jaise ek ts ko rok kar
    // doosre ko aage nikalne dena).
    fail_next_write: AtomicBool,
    // Sirf tests: kitne commit abhi "chhote ts ke durable hone ka intezaar" kar rahe hain.
    waiting: AtomicU64,
    before_write_hook: Mutex<Option<Hook>>,
}

impl TxnManager {
    /// `engine` par manager banata hai. Pichhla aakhri ts storage se padhta hai, isliye restart ke baad ts aage badhte hain.
    pub fn open(engine: Arc<MvccDb>) -> TxnResult<Arc<Self>> {
        let last = match engine.get_at(LAST_TS_KEY, Ts(u64::MAX))? {
            None => 0,
            Some(bytes) => {
                let raw: [u8; 8] = bytes[..].try_into().map_err(|_| {
                    StorageError::Corruption("last_ts ki value 8 bytes ki nahi".into())
                })?;
                u64::from_le_bytes(raw)
            }
        };
        Ok(Arc::new(Self {
            engine,
            counters: Counters::default(),
            durable_cv: Condvar::new(),
            fail_next_write: AtomicBool::new(false),
            waiting: AtomicU64::new(0),
            before_write_hook: Mutex::new(None),
            state: Mutex::new(State {
                last_allotted: last,
                durable: BTreeSet::new(),
                poisoned: None,
                last_committed: last,
                recent: HashMap::new(),
                log: VecDeque::new(),
                active: BTreeMap::new(),
            }),
        }))
    }

    // Poisoned lock se bhi state lete hain: state sirf write ke baad (jo fail nahi hota) badalti hai.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Naya transaction shuru karta hai. Snapshot = ab tak ke saare committed writes.
    pub fn begin(self: &Arc<Self>) -> Txn {
        let mut state = self.lock();
        Counters::inc(&self.counters.begun);
        let read_ts = state.last_committed;
        *state.active.entry(read_ts).or_insert(0) += 1;
        // Naya read_ts hamesha >= purana watermark (last_committed peeche nahi jaata), isliye watermark monotonic rehta hai.
        self.engine.set_gc_watermark(Ts(state.watermark()));
        Txn {
            manager: Arc::clone(self),
            read_ts: Ts(read_ts),
            writes: BTreeMap::new(),
            logs: BTreeMap::new(),
            finished: false,
            deadline: None,
            write_bytes: 0,
            max_write_bytes: None,
        }
    }

    /// Neeche ka storage engine (flush/compact jaise operational kaam ke liye).
    pub fn engine(&self) -> &Arc<MvccDb> {
        &self.engine
    }

    /// Read-only snapshot: ab tak ke committed data ka ek sthir nazaara, jab tak `Snapshot` zinda hai.
    /// Lambi padhai ke dauran compaction chale to bhi snapshot ko apne purane versions milte rehte hain.
    pub fn snapshot(self: &Arc<Self>) -> Snapshot {
        Snapshot { txn: self.begin() }
    }

    /// Counters ki tasveer (commits, conflicts, rollbacks).
    pub fn stats(&self) -> TxnStats {
        let c = &self.counters;
        TxnStats {
            begun: c.begun.load(Ordering::Relaxed),
            commits: c.commits.load(Ordering::Relaxed),
            read_only_commits: c.read_only_commits.load(Ordering::Relaxed),
            conflicts: c.conflicts.load(Ordering::Relaxed),
            rollbacks: c.rollbacks.load(Ordering::Relaxed),
        }
    }

    /// Aakhri committed ts.
    pub fn last_committed(&self) -> Ts {
        Ts(self.lock().last_committed)
    }

    /// **Sirf tests:** agla disk write fail hoga (manager poisoned ho jayega). Stable API nahi.
    #[doc(hidden)]
    pub fn inject_write_failure(&self) {
        self.fail_next_write.store(true, Ordering::SeqCst);
    }

    /// **Sirf tests:** har commit ke disk write se pehle `hook(commit_ts)` chalta hai (ek ts ko rokne ke liye). Stable API nahi.
    #[doc(hidden)]
    pub fn set_before_write_hook(&self, hook: Option<Arc<dyn Fn(u64) + Send + Sync>>) {
        *self
            .before_write_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = hook.map(Hook);
    }

    /// **Sirf tests:** abhi kitne commit apne se chhote ts ke durable hone ka intezaar kar rahe hain. Stable API nahi.
    #[doc(hidden)]
    pub fn waiting_commits(&self) -> u64 {
        self.waiting.load(Ordering::SeqCst)
    }

    /// `Some(wajah)` agar koi commit ka write fail ho chuka (manager ab commit nahi leta).
    pub fn poisoned(&self) -> Option<String> {
        self.lock().poisoned.clone()
    }

    /// Conflict history mein abhi kitni keys hain (testing/monitoring ke liye; stable API nahi).
    #[doc(hidden)]
    pub fn tracked_keys(&self) -> usize {
        self.lock().recent.len()
    }
}

/// Ek transaction. `commit` ya drop (= rollback) par khatam.
#[derive(Debug)]
pub struct Txn {
    manager: Arc<TxnManager>,
    read_ts: Ts,
    // Local buffer: `Some(value)` = put, `None` = delete. BTreeMap: dobara likhne par aakhri jeete.
    writes: BTreeMap<Bytes, Option<Bytes>>,
    // Append-only log entries: (prefix, suffix) -> value. Asli key commit par `prefix ++ commit_ts ++ suffix` banti hai.
    logs: BTreeMap<(Vec<u8>, Vec<u8>), Bytes>,
    // commit ho chuka (Drop dobara finish na kare).
    finished: bool,
    // Server ka per-request deadline: lambe scan ko beech mein rokne ke liye (None = koi seema nahi).
    deadline: Option<std::time::Instant>,
    // Write set (writes + logs) ka andaaza bytes mein, har put/delete par chalta hisaab (Day 44).
    write_bytes: usize,
    // Write set ki seema (None = koi seema nahi).
    max_write_bytes: Option<usize>,
}

// Scan kitne items ke baad ek baar deadline dekhe (har item par `Instant::now()` mehnga hai).
const DEADLINE_CHECK_EVERY: u32 = 256;

// Scan iterator ka wrapper: deadline nikal jaye to ek `DeadlineExceeded` de kar band ho jaata hai.
struct DeadlineScan<I> {
    inner: I,
    deadline: std::time::Instant,
    seen: u32,
    done: bool,
}

impl<I: Iterator<Item = TxnResult<(Bytes, Bytes)>>> Iterator for DeadlineScan<I> {
    type Item = TxnResult<(Bytes, Bytes)>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        // Pehle hi item par bhi dekho (deadline pehle se nikla ho), phir har 256 items par.
        if self.seen.is_multiple_of(DEADLINE_CHECK_EVERY)
            && std::time::Instant::now() >= self.deadline
        {
            self.done = true;
            return Some(Err(TxnError::DeadlineExceeded));
        }
        self.seen = self.seen.wrapping_add(1);
        self.inner.next()
    }
}

impl Txn {
    /// Is transaction ke scans par deadline lagao (`None` = hatao). Deadline ke baad ka scan `DeadlineExceeded` deta hai.
    pub fn set_deadline(&mut self, deadline: Option<std::time::Instant>) {
        self.deadline = deadline;
    }

    /// Write set ki seema lagao (`None` = hatao): isse bada karne wala write `TooLarge` deta hai.
    pub fn set_max_write_bytes(&mut self, max: Option<usize>) {
        self.max_write_bytes = max;
    }

    /// Write set ka abhi ka andaaza (bytes).
    pub fn write_bytes(&self) -> usize {
        self.write_bytes
    }

    // `old` bytes hata kar `new` jodne par seema check karo; paas ho to hisaab badlo.
    fn account(&mut self, old: usize, new: usize) -> TxnResult<()> {
        let used = self.write_bytes.saturating_sub(old).saturating_add(new);
        if let Some(limit) = self.max_write_bytes {
            if used > limit {
                return Err(TxnError::TooLarge { used, limit });
            }
        }
        self.write_bytes = used;
        Ok(())
    }

    // `key` write set mein pehle se ho to uske bytes (overwrite double na gine).
    fn write_size(&self, key: &[u8]) -> usize {
        self.writes.get(key).map_or(0, |v| {
            key.len() + v.as_ref().map_or(0, Bytes::len) + WRITE_OVERHEAD
        })
    }

    /// Is transaction ka snapshot ts.
    pub fn read_ts(&self) -> Ts {
        self.read_ts
    }

    /// `key` padhta hai: pehle apni likhi hui (local buffer), warna snapshot se.
    pub fn get(&self, key: &[u8]) -> TxnResult<Option<Bytes>> {
        if let Some(local) = self.writes.get(key) {
            return Ok(local.clone());
        }
        // Reserved key user ko nahi dikhti.
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        Ok(self.manager.engine.get_at(key, self.read_ts)?)
    }

    /// `[start, end)` ke live key-value jode, sorted: snapshot ka data **aur** is transaction ki apni likhi hui
    /// (put dikhte hain, delete chhupte hain). Lazy hai. `start >= end` par khaali.
    pub fn scan(&self, start: &[u8], end: &[u8]) -> TxnResult<SnapshotScan<'_>> {
        if start >= end {
            return Ok(Box::new(std::iter::empty()));
        }
        let base = self.manager.engine.scan_at(start, end, self.read_ts)?;
        // Snapshot ki reserved keys chhupao, errors `TxnError` mein.
        let base = base.filter_map(|item| match item {
            Ok((key, _)) if key.starts_with(RESERVED_PREFIX) => None,
            Ok(pair) => Some(Ok(pair)),
            Err(e) => Some(Err(TxnError::Storage(e))),
        });
        // Local keys reserved nahi ho sakti (put/delete rok dete hain).
        let local = self
            .writes
            .range::<[u8], _>((Bound::Included(start), Bound::Excluded(end)));
        let merged = MergeLocal {
            base: base.peekable(),
            local: local.peekable(),
        };
        match self.deadline {
            None => Ok(Box::new(merged)),
            Some(deadline) => Ok(Box::new(DeadlineScan {
                inner: merged,
                deadline,
                seen: 0,
                done: false,
            })),
        }
    }

    /// `key` ko `value` par set karta hai (commit tak sirf local).
    pub fn put(&mut self, key: &[u8], value: &[u8]) -> TxnResult<()> {
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        self.account(
            self.write_size(key),
            key.len() + value.len() + WRITE_OVERHEAD,
        )?;
        self.writes.insert(
            Bytes::copy_from_slice(key),
            Some(Bytes::copy_from_slice(value)),
        );
        Ok(())
    }

    /// `key` ko delete karta hai (commit tak sirf local).
    pub fn delete(&mut self, key: &[u8]) -> TxnResult<()> {
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        // Delete bhi write set mein jagah leta hai (tombstone).
        self.account(self.write_size(key), key.len() + WRITE_OVERHEAD)?;
        self.writes.insert(Bytes::copy_from_slice(key), None);
        Ok(())
    }

    /// Commit-timestamp wali log entry: commit par key `prefix ++ commit_ts (8 byte big-endian) ++ suffix` banti hai aur
    /// baaki writes ke **saath hi atomic batch** mein jaati hai. Isse log ts order mein padha ja sakta hai.
    ///
    /// Har key apne ts ki wajah se unique hai, isliye is par conflict check nahi hota. Commit se pehle `get`/`scan` ko ye
    /// entry nahi dikhti (ts abhi pata nahi). Ek hi `(prefix, suffix)` dobara likho to aakhri value rehti hai.
    pub fn append_log(&mut self, prefix: &[u8], suffix: &[u8], value: &[u8]) -> TxnResult<()> {
        if prefix.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        let old = self
            .logs
            .get(&(prefix.to_vec(), suffix.to_vec()))
            .map_or(0, |v| {
                prefix.len() + suffix.len() + v.len() + WRITE_OVERHEAD
            });
        self.account(
            old,
            prefix.len() + suffix.len() + value.len() + WRITE_OVERHEAD,
        )?;
        self.logs.insert(
            (prefix.to_vec(), suffix.to_vec()),
            Bytes::copy_from_slice(value),
        );
        Ok(())
    }

    /// Commit: conflict check, phir ek atomic batch. Safal hone par `commit_ts`.
    ///
    /// Teen charan: (1) lock ke andar: conflict check, ts baantna, conflict history; (2) lock ke **bahar**: disk write
    /// (fsync; storage ka group commit kai threads ke batch ek fsync mein le leta hai); (3) lock mein: durable mark karo,
    /// `last_committed` ko aage badhao jab tak sab chhote ts durable hain, aur apne ts ke `last_committed` mein aane tak ruko.
    ///
    /// Sirf padhne wala (koi write nahi) transaction kuch nahi likhta aur apna `read_ts` lautata hai.
    pub fn commit(mut self) -> TxnResult<Ts> {
        let manager = Arc::clone(&self.manager);
        let read_ts = self.read_ts.0;
        self.finished = true;

        // ---- Charan 1 (lock ke andar): faisla.
        let mut state = manager.lock();
        let early: Option<TxnResult<Ts>> = if let Some(why) = &state.poisoned {
            // Pehle ek write fail ho chuka: koi naya commit nahi (fail-stop).
            Some(Err(TxnError::Poisoned(why.clone())))
        } else if self.writes.is_empty() && self.logs.is_empty() {
            Counters::inc(&manager.counters.read_only_commits);
            Some(Ok(self.read_ts))
        } else if self
            .writes
            .keys()
            .any(|key| state.recent.get(key).is_some_and(|&ts| ts > read_ts))
        {
            Counters::inc(&manager.counters.conflicts);
            tracing::debug!(
                read_ts,
                "commit conflict: kisi aur ne likhi key commit kar di"
            );
            Some(Err(TxnError::Conflict))
        } else {
            None
        };
        if let Some(result) = early {
            state.finish(read_ts);
            manager.engine.set_gc_watermark(Ts(state.watermark()));
            return result;
        }
        // Ts baanto aur keys ko abhi se `recent` mein daalo (pending): ab koi aur transaction jo in keys ko mere `read_ts`
        // ke baad se likhna chahta hai, conflict dekhega, chahe mera write abhi disk par na pahuncha ho.
        let commit_ts = state.last_allotted + 1;
        state.last_allotted = commit_ts;
        let keys: Vec<Bytes> = self.writes.keys().cloned().collect();
        for key in &keys {
            state.recent.insert(key.clone(), commit_ts);
        }
        state.log.push_back((commit_ts, keys));
        drop(state);

        // ---- Charan 2 (lock ke bahar): batch banana aur disk write. Yahi slow hissa hai, isliye lock chhoda.
        let mut batch = WriteBatch::new();
        for (key, value) in &self.writes {
            match value {
                Some(value) => batch.put(key.clone(), value.clone()),
                None => batch.delete(key.clone()),
            }
        }
        // Log entries: ts ab pata hai, to asli key yahin banti hai.
        for ((prefix, suffix), value) in &self.logs {
            let mut key = Vec::with_capacity(prefix.len() + 8 + suffix.len());
            key.extend_from_slice(prefix);
            key.extend_from_slice(&commit_ts.to_be_bytes());
            key.extend_from_slice(suffix);
            batch.put(Bytes::from(key), value.clone());
        }
        // last_ts isi batch mein: ts aur data ek saath atomic.
        batch.put(
            Bytes::from_static(LAST_TS_KEY),
            Bytes::copy_from_slice(&commit_ts.to_le_bytes()),
        );
        let hook = manager
            .before_write_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(Hook(h)) = hook {
            h(commit_ts);
        }
        let wrote = if manager.fail_next_write.swap(false, Ordering::SeqCst) {
            Err(StorageError::Io(std::io::Error::other(
                "nakli write failure (test)",
            )))
        } else {
            manager.engine.write_batch_at(batch, Ts(commit_ts))
        };

        // ---- Charan 3 (lock mein): durable mark, prefix aage badhao, apne ts ka intezaar.
        let mut state = manager.lock();
        let result = match wrote {
            Err(e) => {
                // Is ts mein chhed: aage ke ts `last_committed` tak kabhi nahi pahunchenge. Fail-stop: sab ko jagao.
                state.poisoned.get_or_insert_with(|| e.to_string());
                manager.durable_cv.notify_all();
                Err(TxnError::Storage(e))
            }
            Ok(()) => {
                state.durable.insert(commit_ts);
                // Jab tak agla ts durable hai, `last_committed` aage badhao (order mein, koi chhed nahi).
                loop {
                    let next = state.last_committed + 1;
                    if !state.durable.remove(&next) {
                        break;
                    }
                    state.last_committed = next;
                }
                manager.durable_cv.notify_all();
                // Mere se chhote ts abhi pending hon to unke durable hone ya manager poison hone tak ruko.
                if state.last_committed < commit_ts && state.poisoned.is_none() {
                    manager.waiting.fetch_add(1, Ordering::SeqCst);
                    while state.last_committed < commit_ts && state.poisoned.is_none() {
                        state = manager
                            .durable_cv
                            .wait(state)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                    manager.waiting.fetch_sub(1, Ordering::SeqCst);
                }
                if state.last_committed >= commit_ts {
                    Counters::inc(&manager.counters.commits);
                    Ok(Ts(commit_ts))
                } else {
                    // Mera data durable hai par ek chhota ts fail hua: ack nahi de sakte (nateeja anjaan).
                    Err(TxnError::Poisoned(
                        state.poisoned.clone().unwrap_or_default(),
                    ))
                }
            }
        };
        state.finish(read_ts);
        manager.engine.set_gc_watermark(Ts(state.watermark()));
        result
    }

    /// Transaction chhod do; kuch likha nahi jaata. (Drop se bhi wahi hota hai.)
    pub fn rollback(self) {}
}

/// Snapshot scan aur local writes ka lazy merge. Barabari par local jeet-ta hai (wo naya hai); local delete key ko hata deta hai.
struct MergeLocal<'a, B: Iterator<Item = TxnResult<(Bytes, Bytes)>>> {
    base: Peekable<B>,
    local: Peekable<std::collections::btree_map::Range<'a, Bytes, Option<Bytes>>>,
}

impl<B: Iterator<Item = TxnResult<(Bytes, Bytes)>>> Iterator for MergeLocal<'_, B> {
    type Item = TxnResult<(Bytes, Bytes)>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            // Base mein error ho to turant bahar do (aage badhna bharose layak nahi).
            if matches!(self.base.peek(), Some(Err(_))) {
                return self.base.next();
            }
            let base_key = match self.base.peek() {
                Some(Ok((k, _))) => Some(k.clone()),
                _ => None,
            };
            let local_key = self.local.peek().map(|(k, _)| (*k).clone());
            let take_local = match (&base_key, &local_key) {
                (None, None) => return None,
                (Some(_), None) => false,
                (None, Some(_)) => true,
                (Some(b), Some(l)) => {
                    if b == l {
                        // Dono mein ek hi key: base wali chhodo, local lagu.
                        self.base.next();
                    }
                    l <= b
                }
            };
            if take_local {
                let (k, v) = self.local.next()?;
                match v {
                    Some(v) => return Some(Ok((k.clone(), v.clone()))),
                    None => continue, // local delete
                }
            }
            return self.base.next();
        }
    }
}

/// Read-only snapshot (`TxnManager::snapshot`). Drop hone par watermark aage badh sakta hai.
#[derive(Debug)]
pub struct Snapshot {
    txn: Txn,
}

impl Snapshot {
    /// Snapshot ka ts.
    pub fn read_ts(&self) -> Ts {
        self.txn.read_ts
    }

    /// `key` ki snapshot par value.
    pub fn get(&self, key: &[u8]) -> TxnResult<Option<Bytes>> {
        self.txn.get(key)
    }

    /// `[start, end)` ke live key-value jode, sorted, snapshot ke hisaab se. Lazy hai.
    pub fn scan(&self, start: &[u8], end: &[u8]) -> TxnResult<SnapshotScan<'_>> {
        let inner = self
            .txn
            .manager
            .engine
            .scan_at(start, end, self.txn.read_ts)?;
        // Andar ki reserved keys user ko nahi dikhtin; errors `TxnError` mein.
        Ok(Box::new(inner.filter_map(|item| match item {
            Ok((key, _)) if key.starts_with(RESERVED_PREFIX) => None,
            Ok(pair) => Some(Ok(pair)),
            Err(e) => Some(Err(TxnError::Storage(e))),
        })))
    }
}

impl Drop for Txn {
    // Commit/rollback na hua ho to bhi chalte transactions ki list se hatao, warna conflict history kabhi saaf nahi hoti.
    fn drop(&mut self) {
        if !self.finished {
            Counters::inc(&self.manager.counters.rollbacks);
            let mut state = self.manager.lock();
            state.finish(self.read_ts.0);
            self.manager.engine.set_gc_watermark(Ts(state.watermark()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use tempfile::{tempdir, TempDir};
    use wisedb_storage::{Db, DbOptions, Engine, SsTableOptions, SyncMode};

    fn db_options() -> DbOptions {
        DbOptions {
            memtable_size_limit: 2048,
            sync_mode: SyncMode::OsDecides,
            sstable: SsTableOptions {
                block_size: 256,
                bloom_bits_per_key: 10,
            },
            l0_compaction_trigger: 2,
            target_file_size: 4096,
            ..DbOptions::default()
        }
    }

    fn open(dir: &TempDir) -> Arc<TxnManager> {
        let db = Db::open_with_options(dir.path(), db_options()).unwrap();
        TxnManager::open(Arc::new(MvccDb::new(db))).unwrap()
    }

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    // Ek key set karke commit.
    fn set(mgr: &Arc<TxnManager>, key: &str, value: &str) -> Ts {
        let mut txn = mgr.begin();
        txn.put(key.as_bytes(), value.as_bytes()).unwrap();
        txn.commit().unwrap()
    }

    // Apni likhi hui value commit se pehle dikhe, aur commit ke baad naye transaction ko.
    #[test]
    fn txn_scan_merges_local_writes_with_snapshot() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let mut t = mgr.begin();
        for k in ["a", "b", "c", "d"] {
            t.put(k.as_bytes(), b"old").unwrap();
        }
        t.commit().unwrap();
        let mut t = mgr.begin();
        t.put(b"b", b"new").unwrap(); // overwrite
        t.delete(b"c").unwrap(); // local delete
        t.put(b"bb", b"ins").unwrap(); // naya key beech mein
        t.put(b"z", b"out").unwrap(); // range ke bahar
        let got: Vec<(Vec<u8>, Vec<u8>)> = t
            .scan(b"a", b"e")
            .unwrap()
            .map(|r| {
                let (k, v) = r.unwrap();
                (k.to_vec(), v.to_vec())
            })
            .collect();
        let want: Vec<(Vec<u8>, Vec<u8>)> =
            [("a", "old"), ("b", "new"), ("bb", "ins"), ("d", "old")]
                .iter()
                .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
                .collect();
        assert_eq!(got, want);
        assert_eq!(t.scan(b"e", b"a").unwrap().count(), 0);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        // Txn::scan = model (BTreeMap) jo committed data par local ops lagata hai.
        #[test]
        fn txn_scan_matches_model(
            committed in proptest::collection::vec((0u8..12, any::<bool>()), 0..20),
            local in proptest::collection::vec((0u8..12, proptest::option::of(any::<u8>())), 0..20),
            lo in 0u8..12, hi in 0u8..13,
        ) {
            let dir = tempdir().unwrap();
            let mgr = open(&dir);
            let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
            let mut t = mgr.begin();
            for (k, put) in &committed {
                if *put { t.put(&[*k], b"c").unwrap(); model.insert(vec![*k], b"c".to_vec()); }
                else { t.delete(&[*k]).unwrap(); model.remove(&vec![*k]); }
            }
            t.commit().unwrap();
            let mut t = mgr.begin();
            for (k, v) in &local {
                match v {
                    Some(v) => { t.put(&[*k], &[*v]).unwrap(); model.insert(vec![*k], vec![*v]); }
                    None => { t.delete(&[*k]).unwrap(); model.remove(&vec![*k]); }
                }
            }
            let got: Vec<(Vec<u8>, Vec<u8>)> = t.scan(&[lo], &[hi]).unwrap()
                .map(|r| { let (k, v) = r.unwrap(); (k.to_vec(), v.to_vec()) }).collect();
            let want: Vec<(Vec<u8>, Vec<u8>)> = if lo >= hi { vec![] } else {
                model.range(vec![lo]..vec![hi]).map(|(k, v)| (k.clone(), v.clone())).collect() };
            prop_assert_eq!(got, want);
        }
    }

    #[test]
    fn read_your_own_writes_and_commit_visibility() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let mut t = mgr.begin();
        assert_eq!(t.get(b"k").unwrap(), None);
        t.put(b"k", b"v").unwrap();
        assert_eq!(t.get(b"k").unwrap(), Some(b("v")));
        // Doosre transaction ko abhi nahi dikhta.
        assert_eq!(mgr.begin().get(b"k").unwrap(), None);
        t.delete(b"k").unwrap();
        assert_eq!(t.get(b"k").unwrap(), None);
        t.put(b"k", b"v2").unwrap();
        let ts = t.commit().unwrap();
        assert_eq!(ts, Ts(1));
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("v2")));
    }

    // Snapshot: shuru hone ke baad hue commits nahi dikhte.
    #[test]
    fn snapshot_ignores_later_commits() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "k", "old");
        let reader = mgr.begin();
        set(&mgr, "k", "new");
        set(&mgr, "other", "x");
        assert_eq!(reader.get(b"k").unwrap(), Some(b("old")));
        assert_eq!(reader.get(b"other").unwrap(), None);
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("new")));
    }

    // Plan ka checkpoint: 2 transactions same key likhein, ek fail ho.
    #[test]
    fn second_writer_of_same_key_conflicts() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let mut a = mgr.begin();
        let mut c = mgr.begin();
        a.put(b"k", b"from-a").unwrap();
        c.put(b"k", b"from-c").unwrap();
        a.commit().unwrap();
        assert!(matches!(c.commit(), Err(TxnError::Conflict)));
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("from-a")));
        // Retry naye snapshot par chalta hai.
        let mut retry = mgr.begin();
        retry.put(b"k", b"from-c").unwrap();
        retry.commit().unwrap();
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("from-c")));
    }

    // Alag keys likhne wale dono commit hon; delete bhi conflict banata hai.
    #[test]
    fn disjoint_writes_commit_and_delete_conflicts() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "x", "1");
        let mut a = mgr.begin();
        let mut c = mgr.begin();
        a.put(b"a", b"1").unwrap();
        c.put(b"c", b"1").unwrap();
        a.commit().unwrap();
        c.commit().unwrap();
        let mut d1 = mgr.begin();
        let mut d2 = mgr.begin();
        d1.delete(b"x").unwrap();
        d2.put(b"x", b"2").unwrap();
        d1.commit().unwrap();
        assert!(matches!(d2.commit(), Err(TxnError::Conflict)));
        assert_eq!(mgr.begin().get(b"x").unwrap(), None);
    }

    // Read-only commit kuch nahi likhta aur ts nahi badhata. Rollback/drop se kuch nahi likhta.
    #[test]
    fn read_only_and_rollback_write_nothing() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "k", "v");
        let t = mgr.begin();
        assert_eq!(t.commit().unwrap(), Ts(1));
        assert_eq!(mgr.last_committed(), Ts(1));
        let mut t = mgr.begin();
        t.put(b"k", b"lost").unwrap();
        t.rollback();
        let mut t = mgr.begin();
        t.put(b"k", b"lost2").unwrap();
        drop(t);
        assert_eq!(mgr.last_committed(), Ts(1));
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("v")));
    }

    // Log entry ki key mein usi commit ka ts hota hai, data ke saath aati hai, aur rollback par kuch nahi.
    #[test]
    fn append_log_keys_carry_the_commit_ts() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "x", "1");
        let mut t = mgr.begin();
        t.append_log(b"L", b"pk", b"old").unwrap();
        t.append_log(b"L", b"pk", b"new").unwrap(); // wahi entry: aakhri jeete
        assert_eq!(t.scan(b"L", b"M").unwrap().count(), 0);
        let ts = t.commit().unwrap(); // sirf log bhi ek asli commit hai
        assert_eq!(ts, Ts(2));
        let mut want = b"L".to_vec();
        want.extend_from_slice(&2u64.to_be_bytes());
        want.extend_from_slice(b"pk");
        let got: Vec<_> = mgr
            .begin()
            .scan(b"L", b"M")
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(got, vec![(Bytes::from(want), b("new"))]);
        let mut t = mgr.begin();
        t.append_log(b"L", b"q", b"v").unwrap();
        t.rollback();
        assert_eq!(mgr.begin().scan(b"L", b"M").unwrap().count(), 1);
        assert!(matches!(
            mgr.begin().append_log(b"\0wisedb\0", b"", b""),
            Err(TxnError::ReservedKey)
        ));
    }

    // Reserved keys user ke liye band.
    #[test]
    fn reserved_keys_are_rejected() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let mut t = mgr.begin();
        assert!(matches!(
            t.put(b"\0wisedb\0x", b"v"),
            Err(TxnError::ReservedKey)
        ));
        assert!(matches!(
            t.delete(b"\0wisedb\0"),
            Err(TxnError::ReservedKey)
        ));
        assert!(matches!(t.get(LAST_TS_KEY), Err(TxnError::ReservedKey)));
        // Milti-julti par reserved nahi: theek.
        t.put(b"\0wisedb", b"ok").unwrap();
        t.put(b"wisedb", b"ok").unwrap();
    }

    // Restart ke baad data aur ts dono: ts peeche nahi jaata, purane commits ke saath conflict nahi.
    #[test]
    fn timestamps_and_data_survive_restart() {
        let dir = tempdir().unwrap();
        {
            let mgr = open(&dir);
            set(&mgr, "a", "1");
            set(&mgr, "b", "2");
            set(&mgr, "a", "3");
            assert_eq!(mgr.last_committed(), Ts(3));
        }
        let mgr = open(&dir);
        assert_eq!(mgr.last_committed(), Ts(3));
        let t = mgr.begin();
        assert_eq!(t.read_ts(), Ts(3));
        assert_eq!(t.get(b"a").unwrap(), Some(b("3")));
        assert_eq!(set(&mgr, "a", "4"), Ts(4));
    }

    // Conflict history chalte transactions ke khatam hone par saaf ho jaaye.
    #[test]
    fn conflict_history_is_pruned() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let long_reader = mgr.begin();
        for i in 0..50 {
            set(&mgr, &format!("k{i}"), "v");
        }
        // long_reader zinda hai: history rakhni padti hai.
        assert_eq!(mgr.tracked_keys(), 50);
        drop(long_reader);
        // Agla transaction khatam hote hi sab saaf.
        mgr.begin().rollback();
        assert_eq!(mgr.tracked_keys(), 0);
        // Commit ke baad bhi (koi chalta nahi).
        set(&mgr, "z", "1");
        assert_eq!(mgr.tracked_keys(), 0);
    }

    // Classic lost-update test: kai threads ek counter badhate hain, conflict par retry. Gina hua total sahi hona chahiye.
    #[test]
    fn concurrent_counter_has_no_lost_updates() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "counter", "0");
        const THREADS: usize = 4;
        const PER_THREAD: usize = 50;
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let mgr = Arc::clone(&mgr);
                std::thread::spawn(move || {
                    let mut conflicts = 0usize;
                    for _ in 0..PER_THREAD {
                        loop {
                            let mut t = mgr.begin();
                            let n: u64 =
                                String::from_utf8(t.get(b"counter").unwrap().unwrap().to_vec())
                                    .unwrap()
                                    .parse()
                                    .unwrap();
                            t.put(b"counter", (n + 1).to_string().as_bytes()).unwrap();
                            match t.commit() {
                                Ok(_) => break,
                                Err(TxnError::Conflict) => conflicts += 1,
                                Err(e) => panic!("{e}"),
                            }
                        }
                    }
                    conflicts
                })
            })
            .collect();
        let conflicts: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
        let value = mgr.begin().get(b"counter").unwrap().unwrap();
        assert_eq!(value, b(&(THREADS * PER_THREAD).to_string()));
        // Har safal commit ek ts: 1 (init) + THREADS * PER_THREAD.
        assert_eq!(mgr.last_committed(), Ts(1 + (THREADS * PER_THREAD) as u64));
        eprintln!("conflicts (retry hue): {conflicts}");
        assert_eq!(mgr.tracked_keys(), 0);
    }

    // Transaction ki saari writes crash/restart ke baad saath-saath dikhein (ek atomic batch).
    #[test]
    fn multi_key_transaction_is_all_or_nothing_after_restart() {
        let dir = tempdir().unwrap();
        {
            let mgr = open(&dir);
            let mut t = mgr.begin();
            for i in 0..100 {
                t.put(format!("key{i:03}").as_bytes(), b"v").unwrap();
            }
            t.commit().unwrap();
            // Drop bina flush: sirf WAL mein.
        }
        let mgr = open(&dir);
        let t = mgr.begin();
        for i in 0..100 {
            assert_eq!(
                t.get(format!("key{i:03}").as_bytes()).unwrap(),
                Some(b("v"))
            );
        }
    }

    // Plan ka checkpoint: batch ke beech crash (WAL ka aakhri record adhoora) to poora transaction ya kuch nahi.
    #[test]
    fn torn_commit_record_loses_the_whole_transaction() {
        let dir = tempdir().unwrap();
        {
            let mgr = open(&dir);
            set(&mgr, "safe", "1");
            let mut t = mgr.begin();
            for i in 0..100 {
                t.put(format!("key{i:03}").as_bytes(), b"v").unwrap();
            }
            t.commit().unwrap();
        }
        // Sabse naya WAL: uska aakhri record (bada transaction) beech se kaat do.
        let mut wals: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "wal"))
            .collect();
        wals.sort();
        let wal = wals.last().unwrap();
        let len = std::fs::metadata(wal).unwrap().len();
        let file = std::fs::OpenOptions::new().write(true).open(wal).unwrap();
        file.set_len(len - 10).unwrap();
        drop(file);

        let mgr = open(&dir);
        let t = mgr.begin();
        assert_eq!(t.get(b"safe").unwrap(), Some(b("1")));
        for i in 0..100 {
            assert_eq!(
                t.get(format!("key{i:03}").as_bytes()).unwrap(),
                None,
                "key {i}"
            );
        }
        // last_ts bhi usi batch ke saath gaya: ts peeche aaya, aur naya commit usi ts par ban sakta hai.
        assert_eq!(mgr.last_committed(), Ts(1));
        assert_eq!(set(&mgr, "next", "1"), Ts(2));
    }

    // Directory mein ab kitni internal (version) entries hain, reserved last_ts ko chhodkar.
    fn raw_versions(mgr: &Arc<TxnManager>) -> usize {
        mgr.engine()
            .inner()
            .scan(&[], &[0xFF; 40])
            .unwrap()
            .map(|r| r.unwrap().0)
            // Internal key mein user key escaped hoti hai, isliye pehle decode.
            .filter(|k| {
                !wisedb_storage::decode_key(k)
                    .unwrap()
                    .0
                    .starts_with(RESERVED_PREFIX)
            })
            .count()
    }

    // Plan ka checkpoint: lambi snapshot ke dauran compaction chale, phir bhi snapshot ko apna purana version mile.
    #[test]
    fn long_snapshot_keeps_its_versions_across_compaction() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        for i in 0..20 {
            set(&mgr, &format!("k{i:02}"), "v0");
        }
        let snapshot = mgr.snapshot();
        // Ab bahut overwrite + delete, aur baar-baar flush/compaction.
        for round in 1..=10 {
            for i in 0..20 {
                if i % 5 == 0 {
                    let mut t = mgr.begin();
                    t.delete(format!("k{i:02}").as_bytes()).unwrap();
                    t.commit().unwrap();
                } else {
                    set(&mgr, &format!("k{i:02}"), &format!("v{round}"));
                }
            }
            mgr.engine().inner().flush().unwrap();
            mgr.engine().inner().compact().unwrap();
        }
        // Snapshot ko ab bhi purani poori duniya: 20 keys, sab "v0".
        for i in 0..20 {
            assert_eq!(
                snapshot.get(format!("k{i:02}").as_bytes()).unwrap(),
                Some(b("v0")),
                "key {i}"
            );
        }
        let all: Vec<_> = snapshot
            .scan(b"k", b"l")
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(all.len(), 20);
        assert!(all.iter().all(|(_, v)| v == &b("v0")));
        // Naye transaction ko nayi duniya.
        let now = mgr.begin();
        assert_eq!(now.get(b"k00").unwrap(), None);
        assert_eq!(now.get(b"k01").unwrap(), Some(b("v10")));
    }

    // Snapshot chhodne ke baad compaction purane versions hata de: disk par sirf live data bachta hai.
    #[test]
    fn gc_reclaims_old_versions_once_snapshot_is_dropped() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        for i in 0..20 {
            set(&mgr, &format!("k{i:02}"), "v0");
        }
        let snapshot = mgr.snapshot();
        for round in 1..=10 {
            for i in 0..20 {
                set(&mgr, &format!("k{i:02}"), &format!("v{round}"));
            }
            mgr.engine().inner().flush().unwrap();
            mgr.engine().inner().compact().unwrap();
        }
        let with_snapshot = raw_versions(&mgr);
        // Snapshot zinda: 20 purane + naye versions (har key ka v0 aur kam se kam latest) kaafi zyada.
        assert!(with_snapshot >= 40, "{with_snapshot}");
        drop(snapshot);
        // Ek commit watermark aage badhata hai; phir compaction.
        set(&mgr, "k00", "final");
        mgr.engine().inner().flush().unwrap();
        mgr.engine().inner().compact_all().unwrap();
        assert_eq!(
            raw_versions(&mgr),
            20,
            "ab har key ka sirf ek (latest) version"
        );
        let t = mgr.begin();
        assert_eq!(t.get(b"k00").unwrap(), Some(b("final")));
        assert_eq!(t.get(b"k07").unwrap(), Some(b("v10")));
    }

    // Deleted keys (tombstone) bhi GC mein poori tarah gayab; aur purana Put wapas zinda nahi hota,
    // chahe wo alag L1 file mein ho (boundary par versions na bichdein).
    #[test]
    fn gc_drops_tombstones_without_resurrecting_old_versions() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        // Bahut keys: L1 mein kai files, "k050" ka Put ek beech ki file mein.
        let mut t = mgr.begin();
        for i in 0..200 {
            t.put(format!("k{i:03}").as_bytes(), b"payload-payload-payload")
                .unwrap();
        }
        t.commit().unwrap();
        mgr.engine().inner().flush().unwrap();
        mgr.engine().inner().compact().unwrap();
        assert!(mgr.engine().inner().stats().l1_table_ids.len() > 2);
        // Ab sirf kuch keys delete: L0 mein chhoti range, L1 ki purani files non-overlapping rehti hain.
        for key in ["k050", "k051", "k150"] {
            let mut t = mgr.begin();
            t.delete(key.as_bytes()).unwrap();
            t.commit().unwrap();
        }
        mgr.begin().rollback();
        mgr.engine().inner().flush().unwrap();
        mgr.engine().inner().compact_all().unwrap();
        let t = mgr.begin();
        for key in ["k050", "k051", "k150"] {
            assert_eq!(
                t.get(key.as_bytes()).unwrap(),
                None,
                "{key} wapas zinda ho gayi"
            );
        }
        assert_eq!(t.get(b"k052").unwrap(), Some(b("payload-payload-payload")));
        // Tombstone aur purane Put dono gaye: 200 - 3 = 197 versions.
        assert_eq!(raw_versions(&mgr), 197);
        drop(t);
        // Restart ke baad bhi wahi.
        drop(mgr);
        let mgr = open(&dir);
        assert_eq!(mgr.begin().get(b"k050").unwrap(), None);
        assert_eq!(raw_versions(&mgr), 197);
    }

    // Boundary: purana Put ek L1 file mein, uska tombstone L0 mein; file ki range L0 ki range se jaise-taise bachti hai.
    // `expand_range` ke bina tombstone hat jaata aur purana Put wapas zinda ho jaata. Normal (poora nahi) compaction par.
    #[test]
    fn gc_expands_range_so_versions_of_a_key_are_never_split() {
        let dir = tempdir().unwrap();
        let options = DbOptions {
            // Har entry apni alag L1 file: boundary hamesha version ke beech.
            target_file_size: 1,
            l0_compaction_trigger: 100,
            memtable_size_limit: usize::MAX,
            ..db_options()
        };
        let db = Db::open_with_options(dir.path(), options).unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::new(db))).unwrap();
        for key in ["a", "k", "z"] {
            set(&mgr, key, "old");
        }
        mgr.engine().inner().flush().unwrap();
        mgr.engine().inner().compact().unwrap();
        assert!(mgr.engine().inner().stats().l1_table_ids.len() >= 3);
        let mut t = mgr.begin();
        t.delete(b"k").unwrap();
        t.commit().unwrap();
        // Watermark aage badhao, phir sirf tombstone wali L0 ko compact karo.
        mgr.begin().rollback();
        mgr.engine().inner().flush().unwrap();
        mgr.engine().inner().compact().unwrap();
        assert_eq!(
            mgr.begin().get(b"k").unwrap(),
            None,
            "purana Put wapas zinda ho gaya"
        );
        assert_eq!(mgr.begin().get(b"a").unwrap(), Some(b("old")));
        // "k" ke dono version (Put aur tombstone) gaye, baaki do bache.
        assert_eq!(raw_versions(&mgr), 2);
    }

    // Counters: commits, conflicts, rollbacks, read-only.
    #[test]
    fn stats_count_commits_conflicts_and_rollbacks() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "k", "1");
        let mut a = mgr.begin();
        let mut c = mgr.begin();
        a.put(b"k", b"a").unwrap();
        c.put(b"k", b"c").unwrap();
        a.commit().unwrap();
        assert!(matches!(c.commit(), Err(TxnError::Conflict)));
        mgr.begin().rollback();
        mgr.begin().commit().unwrap();
        drop(mgr.begin());
        assert_eq!(
            mgr.stats(),
            TxnStats {
                begun: 6,
                commits: 2,
                read_only_commits: 1,
                conflicts: 1,
                rollbacks: 2,
            }
        );
    }

    // Model: 3 slots, random begin/put/delete/get/commit/rollback ek thread se interleave. Model SI ke niyam
    // seedhe likhta hai (committed log + conflict = "mere likhe key par read_ts ke baad koi commit").
    #[derive(Clone, Debug)]
    enum Op {
        Begin(usize),
        Put(usize, u8, u8),
        Delete(usize, u8),
        Get(usize, u8),
        Commit(usize),
        Rollback(usize),
        // Flush + compaction (GC chalta hai): chalte transactions ko fir bhi apna snapshot dikhna chahiye.
        Compact,
        // Process crash (saaf): saare chalte transactions ud jaate hain, committed data bachta hai.
        Restart,
        // Commit, phir crash jisme us commit ka WAL record beech se kat gaya (crash commit ke dauran).
        // `cut` batata hai record ka kitna hissa kata (seed).
        TornCommit(usize, u16),
    }

    fn op_strategy() -> impl Strategy<Value = Op> {
        prop_oneof![
            3 => (0usize..3).prop_map(Op::Begin),
            6 => (0usize..3, 0u8..5, any::<u8>()).prop_map(|(s, k, v)| Op::Put(s, k, v)),
            2 => (0usize..3, 0u8..5).prop_map(|(s, k)| Op::Delete(s, k)),
            6 => (0usize..3, 0u8..5).prop_map(|(s, k)| Op::Get(s, k)),
            4 => (0usize..3).prop_map(Op::Commit),
            1 => (0usize..3).prop_map(Op::Rollback),
            2 => Just(Op::Compact),
            1 => Just(Op::Restart),
            2 => (0usize..3, any::<u16>()).prop_map(|(s, c)| Op::TornCommit(s, c)),
        ]
    }

    // Sabse naya WAL file aur uski lambai (id sabse bada = sabse naya).
    fn newest_wal(dir: &TempDir) -> (std::path::PathBuf, u64) {
        let mut wals: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "wal"))
            .collect();
        wals.sort();
        let wal = wals.pop().unwrap();
        let len = std::fs::metadata(&wal).unwrap().len();
        (wal, len)
    }

    // Crash: manager (aur Db) bina kuch kiye gira do, `torn` ho to sabse naye WAL ka aakhri `cut` bytes kaat do, phir
    // dobara kholo. Sab chalte transactions pehle hi hata diye gaye hone chahiye (wo process ke saath mar jaate hain).
    fn crash_restart(
        dir: &TempDir,
        mgr: Arc<TxnManager>,
        torn: Option<(std::path::PathBuf, u64)>,
    ) -> Arc<TxnManager> {
        drop(mgr);
        if let Some((wal, cut)) = torn {
            let len = std::fs::metadata(&wal).unwrap().len();
            let file = std::fs::OpenOptions::new().write(true).open(&wal).unwrap();
            file.set_len(len - cut).unwrap();
        }
        open(dir)
    }

    // Model ka ek chalta transaction.
    struct ModelTxn {
        read_ts: u64,
        writes: BTreeMap<u8, Option<u8>>,
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn matches_snapshot_isolation_model(ops in proptest::collection::vec(op_strategy(), 0..80)) {
            let dir = tempdir().unwrap();
            let mut mgr = open(&dir);
            let mut txns: [Option<Txn>; 3] = [None, None, None];
            let mut models: [Option<ModelTxn>; 3] = [None, None, None];
            // Model ka committed log: (commit_ts, key -> Option<value>).
            let mut log: Vec<(u64, BTreeMap<u8, Option<u8>>)> = Vec::new();
            let mut last = 0u64;
            let visible = |log: &Vec<(u64, BTreeMap<u8, Option<u8>>)>, key: u8, ts: u64| -> Option<u8> {
                log.iter()
                    .rfind(|(cts, w)| *cts <= ts && w.contains_key(&key))
                    .and_then(|(_, w)| w[&key])
            };
            let key_bytes = |k: u8| vec![b'k', k];
            for op in ops {
                match op {
                    Op::Begin(s) => {
                        if txns[s].is_none() {
                            let t = mgr.begin();
                            prop_assert_eq!(t.read_ts(), Ts(last));
                            txns[s] = Some(t);
                            models[s] = Some(ModelTxn { read_ts: last, writes: BTreeMap::new() });
                        }
                    }
                    Op::Put(s, k, v) => {
                        if let (Some(t), Some(m)) = (txns[s].as_mut(), models[s].as_mut()) {
                            t.put(&key_bytes(k), &[v]).unwrap();
                            m.writes.insert(k, Some(v));
                        }
                    }
                    Op::Delete(s, k) => {
                        if let (Some(t), Some(m)) = (txns[s].as_mut(), models[s].as_mut()) {
                            t.delete(&key_bytes(k)).unwrap();
                            m.writes.insert(k, None);
                        }
                    }
                    Op::Get(s, k) => {
                        if let (Some(t), Some(m)) = (txns[s].as_ref(), models[s].as_ref()) {
                            let expected = match m.writes.get(&k) {
                                Some(local) => *local,
                                None => visible(&log, k, m.read_ts),
                            };
                            let got = t.get(&key_bytes(k)).unwrap().map(|b| b[0]);
                            prop_assert_eq!(got, expected);
                        }
                    }
                    Op::Commit(s) => {
                        if let (Some(t), Some(m)) = (txns[s].take(), models[s].take()) {
                            let conflict = m.writes.keys().any(|k| {
                                log.iter().any(|(cts, w)| *cts > m.read_ts && w.contains_key(k))
                            });
                            let result = t.commit();
                            if m.writes.is_empty() {
                                prop_assert_eq!(result.unwrap(), Ts(m.read_ts));
                            } else if conflict {
                                prop_assert!(matches!(result, Err(TxnError::Conflict)));
                            } else {
                                last += 1;
                                prop_assert_eq!(result.unwrap(), Ts(last));
                                log.push((last, m.writes));
                            }
                        }
                    }
                    Op::Compact => {
                        mgr.engine().inner().flush().unwrap();
                        mgr.engine().inner().compact().unwrap();
                    }
                    Op::Rollback(s) => {
                        if let Some(t) = txns[s].take() {
                            t.rollback();
                            models[s] = None;
                        }
                    }
                    Op::Restart => {
                        txns.iter_mut().for_each(|t| *t = None);
                        models.iter_mut().for_each(|m| *m = None);
                        mgr = crash_restart(&dir, mgr, None);
                        prop_assert_eq!(mgr.last_committed(), Ts(last));
                    }
                    Op::TornCommit(s, seed) => {
                        // Sirf wo transaction jo likhta hai aur conflict nahi karta; baaki ko normal commit jaisa.
                        let (Some(t), Some(m)) = (txns[s].take(), models[s].take()) else {
                            continue;
                        };
                        let conflict = m.writes.keys().any(|k| {
                            log.iter().any(|(cts, w)| *cts > m.read_ts && w.contains_key(k))
                        });
                        let (wal_before, len_before) = newest_wal(&dir);
                        let result = t.commit();
                        if m.writes.is_empty() {
                            prop_assert_eq!(result.unwrap(), Ts(m.read_ts));
                            continue;
                        }
                        if conflict {
                            prop_assert!(matches!(result, Err(TxnError::Conflict)));
                            continue;
                        }
                        prop_assert_eq!(result.unwrap(), Ts(last + 1));
                        let (wal_after, len_after) = newest_wal(&dir);
                        txns.iter_mut().for_each(|t| *t = None);
                        models.iter_mut().for_each(|m| *m = None);
                        if wal_after == wal_before && len_after > len_before {
                            // Commit ka record isi WAL ke aakhir mein hai: usme se 1..=poora kaat do. Commit kho jaata hai.
                            let cut = 1 + u64::from(seed) % (len_after - len_before);
                            mgr = crash_restart(&dir, mgr, Some((wal_after, cut)));
                        } else {
                            // WAL rotate ho gaya (purana sync ho chuka): commit durable, bas restart.
                            last += 1;
                            log.push((last, m.writes));
                            mgr = crash_restart(&dir, mgr, None);
                        }
                        prop_assert_eq!(mgr.last_committed(), Ts(last));
                    }
                }
            }
            // Baaki transactions chhodo, restart karo: committed state model jaisi.
            drop(txns);
            drop(mgr);
            mgr = open(&dir);
            prop_assert_eq!(mgr.last_committed(), Ts(last));
            let t = mgr.begin();
            for k in 0u8..5 {
                prop_assert_eq!(t.get(&key_bytes(k)).unwrap().map(|b| b[0]), visible(&log, k, last));
            }
        }
    }
}
