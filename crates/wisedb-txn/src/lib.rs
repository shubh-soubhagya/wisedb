//! WiseDB transactions: Snapshot Isolation + optimistic (first-committer-wins) conflict check.
//!
//! # Model
//! - `begin` ek `read_ts` deta hai = ab tak ka aakhri committed ts. Transaction ko poori umar wahi snapshot dikhta hai.
//! - `put` / `delete` sirf local buffer mein jaate hain; disk par kuch nahi.
//! - `commit`: agar kisi aur transaction ne **meri likhi hui kisi key** ko mere `read_ts` ke baad commit kiya,
//!   to [`TxnError::Conflict`] (client retry kare). Warna saari writes ek hi atomic batch mein, ek naye `commit_ts` par.
//! - **Sharded conflict check (Day 39):** conflict history 64 shards mein bati hai (key ke hash se). Commit sirf apni keys
//!   ke shards (sorted order mein, deadlock nahi) lock karta hai; `commit_ts` un locks ke **andar** allot hota hai, isliye
//!   ek hi key ke do commits ka order = unke ts ka order. Alag keys wale commits ek doosre ko nahi rokte.
//! - **Pipelined commit (Day 35 + 39):** disk write locks ke **bahar** hoti hai. [`Txn::commit_async`] WAL mein append karke
//!   turant [`CommitHandle`] deta hai; `wait()` durable hone par poora hota hai. Ek fsync tab tak ke saare pending commits
//!   le jaata hai. `last_committed` (naye readers ka `read_ts`) tab hi aage badhta hai jab us ts tak ke **saare** commits
//!   durable ho chuke hon (ring buffer + atomic, `pipeline` module); ack usse pehle nahi. Isse: commit order = ts order,
//!   koi reader aadha/chhed wala snapshot nahi dekhta.
//! - **Durability levels (Day 40):** har commit ka ek level ([`Durability`]). `Strict` (default) ka `wait` fsync ke baad.
//!   `Async` commit WAL buffer mein pahunchte hi "pakka" gina jaata hai; par visibility/ack prefix wahi rehta hai, isliye
//!   uska `wait` apne se pehle ke Strict commits ke fsync ka intezaar karta hai (read-your-writes bina chhed ke).
//! - **Write fail ho to manager poisoned (fail-stop):** ek ts ka write fail hua to uske baad ke ts durable hokar bhi
//!   `last_committed` us ts se aage nahi badh sakte (chhed). Isliye sab aage ke `commit` `Poisoned` dete hain; process restart par
//!   storage se sahi state aati hai (dekho `docs/decisions/0028-group-commit.md`).
//!
//! # Kya guarantee hai, kya nahi
//! Snapshot Isolation hai, Serializable nahi: do transactions alag keys likhkar write-skew kar sakte hain
//! (dono ne ek doosre ki key padhi, dono ne apni likhi). Read-set validation baad mein jodi ja sakti hai.
//!
//! # TTL (Day 51)
//! Har transaction ka ek "abhi" ([`Txn::now`], unix seconds) begin par tay hota hai: poori umar wahi row zinda / expired
//! dikhti hai, aur jab tak transaction chal raha hai compaction us waqt par zinda data nahi hataati.
//! [`Txn::put_with_expiry`] se likhi key `expire_at` ke baad `get` / `scan` mein nahi dikhti.
//!
//! # Row locks (Day 42)
//! [`Txn::lock_key`] transaction ke khatam hone tak key ko apna karta hai aur uski **abhi ki** committed value padhta hai.
//! Doosra locker line mein rukta hai; bina lock wala writer bhi us key par commit karte waqt rukta hai. Deadlock wait-for
//! graph se pakda jaata hai, aur `set_lock_wait` ki seema bhi hai. Dekho `docs/decisions/0040-row-locks.md`.
//!
//! # Crash safety
//! Poora transaction ek `write_batch_at` = ek WAL record. Crash par ya to saari writes aati hain ya ek bhi nahi.
//! `last_ts` bhi usi batch mein ek reserved key mein likha jaata hai, isliye restart par ts peeche nahi jaata.
//!
//! # Seema
//! Ek `MvccDb` par ek hi `TxnManager` banao (dusra manager ts aur conflicts ek doosre ke nahi dekhega).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::iter::Peekable;
use std::ops::Bound;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::time::Instant;

use bytes::Bytes;
use wisedb_storage::timers::{Lap, Spot};
use wisedb_storage::{
    CompactionStrategy, MvccDb, MvccEngine, PreparedInstall, StorageError, Ts, WriteBatch,
};
use xxhash_rust::xxh3::Xxh3;

/// Commit ka durability level (storage ka type; Day 40).
pub use wisedb_storage::Durability;

mod locks;
mod metrics;
mod pipeline;

pub use locks::LockStats;
use locks::Locks;
pub use metrics::{CommitMetrics, ConflictStats, TOP_KEYS};
use metrics::{Hot, Meters};
use pipeline::{Acks, GuardMode, Guards, Prefix, Shards, Wanted, DEFAULT_WINDOW};

// `await_applied` ke condvars.
const TURNS: u64 = 64;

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
    /// Row locks ka cycle bana aur ye transaction victim chuni gayi: rollback karke dobara try karo.
    #[error("deadlock: transaction victim chuni gayi, dobara try karo")]
    Deadlock,
    /// Row lock `set_lock_wait` ke andar nahi mila: rollback karke dobara try karo.
    #[error("lock wait timeout: row kisi aur transaction ke paas hai, dobara try karo")]
    LockTimeout,
    /// Commit ek locked key par ruka, aur maalik ne use badal diya. `key` pehle lock karke dobara chalao to safal hoga.
    #[error("write conflict: locked row ke intezaar ke baad wo badal chuki thi")]
    LockedConflict {
        /// Wo key.
        key: Bytes,
    },
    /// Neeche ke storage ka error.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// Is transaction ke shuru hone ke baad poora database badal diya gaya (Raft snapshot install, Day 68). Iska snapshot
    /// ab hai hi nahi: rollback karke dobara try karo.
    #[error("database snapshot se badal gaya, transaction dobara try karo")]
    Replaced,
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
    // Chalte transactions ke `read_ts` aur har ts par kitne. Sirf begin/finish ise lete hain; conflict check nahi.
    active: Mutex<BTreeMap<u64, usize>>,
    // Conflict history, key-hash ke shards mein.
    shards: Shards,
    // Guard keys (schema) ki history: DDL vs writer (decision 0042).
    guards: Guards,
    // Day 68: poora data badalna (`replace_data`). Commit ise ts lene se `register` tak read mein pakadta hai, install write
    // mein: install ke waqt koi commit aadhe raaste mein nahi hota. Lock order: gate -> active.
    gate: RwLock<()>,
    // Kitni baar data badla. `active` lock ke andar badalta hai, isliye har `Txn` ki generation = uske snapshot ka data.
    generation: AtomicU64,
    // Aakhri baanta hua ts (durable ho ya na ho).
    last_allotted: AtomicU64,
    // `upto` tak ke saare commits WAL + MemTable mein hain (fsync shayad baaki): pipelined client ka snapshot yahan tak.
    applied: Prefix,
    // `upto` tak ke saare commits apne level ke hisaab se ack layak hain (Strict = fsync ho chuka, Async = WAL buffer mein):
    // naye readers ka `read_ts` (= `last_committed`) yahi hai.
    durable: Prefix,
    // `true` = jis commit ne level nahi bataya wo Async (server ka `--durability periodic`).
    default_async: AtomicBool,
    // WAL ticket -> commit ts: append ho chuke Strict commits jinka durable mark hona baaki.
    pending: Mutex<BTreeMap<u64, u64>>,
    // Durable prefix ka intezaar karne walon ko jagana (decision 0061).
    acks: Acks,
    // `Some` = kisi commit ka write fail hua; ab koi commit nahi.
    poisoned: OnceLock<String>,
    // Is ts tak ki conflict history kisi ke kaam ki nahi (monotonic): shards apni baari par isse saaf karte hain.
    horizon: AtomicU64,
    counters: Counters,
    meters: Meters,
    // Day 41: kaunsi keys / tables par conflict ho rahe hain (sirf conflict ke raaste par chhua jaata hai).
    hot: Hot,
    // Day 42: wait-for graph aur lock counters (lock table khud `shards` mein).
    locks: Locks,
    // Agla transaction id (lock ka maalik pehchaanne ke liye).
    next_txn: AtomicU64,
    // Append-order ka intezaar (`await_applied`): target % TURNS wale condvar par, `order` lock ke saath.
    order: Mutex<()>,
    turns: [Condvar; TURNS as usize],
    // Sirf tests: agla disk write fail karo / har write se pehle (ts ke saath) ek hook chalao (jaise ek ts ko rok kar
    // doosre ko aage nikalne dena).
    fail_next_write: AtomicBool,
    // Sirf tests: kitne commit abhi "chhote ts ke durable hone ka intezaar" kar rahe hain.
    waiting: AtomicU64,
    before_write_hook: Mutex<Option<Hook>>,
}

// `target` tak ka sabse bada (ticket, ts) jo append ho chuka par fsync baaki hai: uska fsync chhote sab saath le jaata hai.
fn drivable(pending: &BTreeMap<u64, u64>, target: u64) -> Option<(u64, u64)> {
    let mut newest_first = pending.iter().rev();
    newest_first
        .find(|(_, &ts)| ts <= target)
        .map(|(&ticket, &ts)| (ticket, ts))
}

// Poisoned Mutex se bhi andar ka data lo: har critical section data ko poori haalat mein chhodta hai.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// `last_ts` ki value.
fn decode_ts(bytes: &[u8]) -> Result<u64, StorageError> {
    let raw = bytes
        .try_into()
        .map_err(|_| StorageError::Corruption("last_ts ki value 8 bytes ki nahi".into()))?;
    Ok(u64::from_le_bytes(raw))
}

impl TxnManager {
    /// `engine` par manager banata hai. Pichhla aakhri ts storage se padhta hai, isliye restart ke baad ts aage badhte hain.
    pub fn open(engine: Arc<MvccDb>) -> TxnResult<Arc<Self>> {
        Self::open_with_window(engine, DEFAULT_WINDOW)
    }

    /// **Sirf tests:** `open`, par in-flight (allot hue, durable nahi) commits ki seema `window`. Stable API nahi.
    #[doc(hidden)]
    pub fn open_with_window(engine: Arc<MvccDb>, window: usize) -> TxnResult<Arc<Self>> {
        let last = match engine.get_at(LAST_TS_KEY, Ts(u64::MAX))? {
            None => 0,
            Some(bytes) => decode_ts(&bytes)?,
        };
        Ok(Arc::new(Self {
            engine,
            active: Mutex::new(BTreeMap::new()),
            shards: Shards::new(),
            guards: Guards::default(),
            gate: RwLock::new(()),
            generation: AtomicU64::new(0),
            last_allotted: AtomicU64::new(last),
            applied: Prefix::new(last, window),
            durable: Prefix::new(last, window),
            default_async: AtomicBool::new(false),
            pending: Mutex::new(BTreeMap::new()),
            acks: Acks::new(),
            order: Mutex::new(()),
            turns: std::array::from_fn(|_| Condvar::new()),
            poisoned: OnceLock::new(),
            horizon: AtomicU64::new(last),
            counters: Counters::default(),
            meters: Meters::default(),
            hot: Hot::default(),
            locks: Locks::default(),
            next_txn: AtomicU64::new(1),
            fail_next_write: AtomicBool::new(false),
            waiting: AtomicU64::new(0),
            before_write_hook: Mutex::new(None),
        }))
    }

    /// Jab session ya table kuch na bataye tab ka level. Default `Strict`; `Async` = poore DB par periodic fsync
    /// (Cassandra ke `periodic` jaisa). Saaf-saaf `Strict` maangne wale session/table phir bhi `Strict` hi rehte hain.
    pub fn set_default_durability(&self, durability: Durability) {
        self.default_async
            .store(durability == Durability::Async, Ordering::SeqCst);
    }

    /// Abhi ka default level.
    pub fn default_durability(&self) -> Durability {
        if self.default_async.load(Ordering::SeqCst) {
            Durability::Async
        } else {
            Durability::Strict
        }
    }

    /// Row lock ke liye adhiktam intezaar (default 5s); paar ho to [`TxnError::LockTimeout`].
    pub fn set_lock_wait(&self, wait: std::time::Duration) {
        self.locks.set_wait(wait);
    }

    /// Abhi kisi bhi key par row lock hai? (Executor isse tay karta hai ki statement dobara chalane layak copy rakhe.)
    pub fn has_row_locks(&self) -> bool {
        self.shards.any_locked()
    }

    /// Row locks ke counters (kitne ruke hain, deadlocks, timeouts).
    pub fn lock_stats(&self) -> LockStats {
        self.locks.stats()
    }

    /// Naya transaction shuru karta hai. Snapshot = ab tak ke saare committed writes.
    pub fn begin(self: &Arc<Self>) -> Txn {
        self.begin_at(0, None)
    }

    /// `begin`, par TTL ka "abhi" `now` (unix seconds) ho, ghadi ka nahi. Raft apply leader ka waqt deta hai taaki har
    /// node wahi rows zinda dekhe.
    pub fn begin_at_time(self: &Arc<Self>, now: u64) -> Txn {
        self.begin_at(0, Some(now))
    }

    /// Pipeline ke andar ka transaction: snapshot mein `after` ts tak ke commits bhi shaamil, chahe unka fsync abhi baaki
    /// ho (apne hi `commit_async` ke writes dikhne chahiye). `after` = isi client ke pichhle [`CommitHandle::ts`].
    ///
    /// **Zimmedari caller ki:** is snapshot se padhi koi cheez client ko tab tak na do jab tak `after` wale handle ka
    /// `wait()` safal na ho jaye. Commit ke liye ye khud safe hai: naye commit ka ack prefix rule se `after` ke baad hi
    /// aata hai.
    pub fn begin_after(self: &Arc<Self>, after: Ts) -> Txn {
        // `after` se chhote kisi doosre thread ke commit abhi append ho rahe hon to unka intezaar (fsync ka nahi).
        // Poisoned ho to `begin_at` applied tak hi simat jaata hai.
        self.await_applied(after.0);
        self.begin_at(after.0, None)
    }

    // `read_ts` = max(durable prefix, `after`); `after` sirf wahin tak jahan tak applied (poison par kam ho sakta hai).
    fn begin_at(self: &Arc<Self>, after: u64, now: Option<u64>) -> Txn {
        Counters::inc(&self.counters.begun);
        let mut lap = Lap::start();
        let mut active = lock(&self.active);
        lap.hit(Spot::ActiveWait);
        let read_ts = self.durable.upto().max(after.min(self.applied.upto()));
        *active.entry(read_ts).or_insert(0) += 1;
        self.publish_horizon(&active);
        let generation = self.generation.load(Ordering::SeqCst);
        drop(active);
        lap.hit(Spot::ActiveHold);
        // TTL ka waqt pakdo: compaction is se aage ka expired data abhi nahi hataayegi (Drop mein chhootta hai).
        let now = self.engine.pin_time(now);
        lap.hit(Spot::PinTime);
        Txn {
            manager: Arc::clone(self),
            generation,
            now,
            expiries: HashMap::new(),
            read_ts: Ts(read_ts),
            id: self.next_txn.fetch_add(1, Ordering::Relaxed),
            barrier: None,
            held: HashSet::new(),
            pins: BTreeMap::new(),
            pinned_at: HashMap::new(),
            aborted: None,
            writes: BTreeMap::new(),
            logs: BTreeMap::new(),
            reads: Mutex::default(),
            track_reads: true,
            blind_prefixes: Vec::new(),
            guards: Wanted::new(),
            families: Vec::new(),
            finished: false,
            deadline: None,
            write_bytes: 0,
            max_write_bytes: None,
            requested: None,
            table_level: None,
            unlabelled_write: false,
        }
    }

    // GC watermark aur history horizon = min(sabse purana chalta read_ts, durable prefix). `durable` se upar kabhi nahi:
    // warna `begin_after` wala akela txn watermark aage le jaata aur agle aam `begin` ke versions mit jaate.
    // Caller `active` lock pakde hai, isliye watermark monotonic rehta hai.
    fn publish_horizon(&self, active: &BTreeMap<u64, usize>) {
        let durable = self.durable.upto();
        let oldest = active.keys().next().map_or(durable, |&ts| ts.min(durable));
        self.horizon.fetch_max(oldest, Ordering::SeqCst);
        self.engine.set_gc_watermark(Ts(oldest));
    }

    // Transaction khatam: active se hatao aur watermark/horizon aage badhao.
    fn finish(&self, read_ts: u64) {
        let mut lap = Lap::start();
        let mut active = lock(&self.active);
        lap.hit(Spot::ActiveWait);
        if let Some(count) = active.get_mut(&read_ts) {
            *count -= 1;
            if *count == 0 {
                active.remove(&read_ts);
            }
        }
        self.publish_horizon(&active);
        drop(active);
        lap.hit(Spot::ActiveHold);
    }

    // Agla commit ts, ya `None` agar in-flight commits ki seema bhari hai (ring mein jagah nahi). Caller shard locks ke
    // andar bulata hai; fail par ts kharch nahi hota, isliye chhed nahi banta. (`fetch_add` ka bounded roop.)
    fn allot_ts(&self) -> Option<u64> {
        let mut last = self.last_allotted.load(Ordering::SeqCst);
        loop {
            if last.saturating_sub(self.durable.upto()) >= self.durable.window() {
                return None;
            }
            // CAS: beech mein kisi aur shard wale commit ne ts le liya ho to naye `last` se dobara.
            match self.last_allotted.compare_exchange(
                last,
                last + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(last + 1),
                Err(now) => last = now,
            }
        }
    }

    // Manager poison karo aur sab intezaar karne walon ko jagao.
    fn poison(&self, why: &str) {
        let _ = self.poisoned.set(why.to_string());
        {
            let _order = lock(&self.order);
            self.turns.iter().for_each(Condvar::notify_all);
        }
        self.acks.wake_all();
    }

    fn poisoned_error(&self) -> TxnError {
        TxnError::Poisoned(self.poisoned.get().cloned().unwrap_or_default())
    }

    // Commit `ts` ka batch WAL mein `ticket` par pahunch gaya: applied mark karo aur durable hone ki line mein daalo.
    fn register(&self, ticket: u64, ts: u64, durability: Durability) {
        let mut lap = Lap::start();
        let before = self.applied.upto();
        self.applied.mark(ts);
        let after = self.applied.upto();
        // Jo ts is mark se prefix mein aaye, unka intezaar karne walon ko jagao.
        if after > before {
            let _order = lock(&self.order);
            for t in (before + 1..=after).take(TURNS as usize) {
                self.turns[(t % TURNS) as usize].notify_all();
            }
        }
        lap.hit(Spot::Applied);
        match durability {
            // Fsync ke baad hi ack layak: ticket ki line mein.
            Durability::Strict => {
                let mut pending = lock(&self.pending);
                lap.hit(Spot::PendingWait);
                pending.insert(ticket, ts);
                drop(pending);
                // Bade ts wale Async commit isi ke liye so rahe hon to jaagkar iska fsync chala sakte hain.
                self.acks.wake_all();
                lap.hit(Spot::PendingHold);
                // Fsync is beech kisi aur ne kar diya ho (ya mode fsync wala hai hi nahi) to abhi mark kar do.
                self.advance();
            }
            // WAL buffer mein pahunchna hi kaafi: abhi mark. (Prefix niyam ab bhi laagu: chhota Strict ts baaki ho to
            // `upto` wahin ruka rahega.) Yahan koi lock nahi: Async commits ek dusre ko na rokein.
            Durability::Async => {
                self.mark_durable([ts]);
                lap.hit(Spot::Advance);
            }
        }
    }

    // Jin tickets tak disk pakki ho chuki unke ts durable mark karo, chahe unke handle par abhi koi `wait` na kar raha
    // ho: warna ek client jo 1000 handles lekar aakhri wale par ruke, khud hi atak jaata.
    fn advance(&self) {
        let mut lap = Lap::start();
        let synced = self.engine.inner().durable_ticket();
        lap.hit(Spot::Advance);
        let mut ready = Vec::new();
        {
            let mut pending = lock(&self.pending);
            while let Some(entry) = pending.first_entry() {
                if *entry.key() > synced {
                    break;
                }
                ready.push(entry.remove());
            }
        }
        lap.hit(Spot::PendingWait);
        if ready.is_empty() {
            return;
        }
        self.mark_durable(ready);
        lap.hit(Spot::Advance);
    }

    // Ye ts durable: prefix aage badhao aur sirf unhe jagao jinka ts is se poora hua.
    fn mark_durable(&self, done: impl IntoIterator<Item = u64>) {
        let before = self.durable.upto();
        for ts in done {
            self.durable.mark(ts);
        }
        // `before` mark se pehle padha, isliye mere mark se aage badha har ts is range mein hai.
        self.acks.wake(before, self.durable.upto());
    }

    // `target` tak ke saare commits durable hone tak ruko. Zaroorat ho to khud fsync chalao (jis bhi handle ka ho).
    fn await_durable(&self, target: u64) -> TxnResult<()> {
        loop {
            // Aam Async commit yahin se laut jaata hai: koi lock nahi.
            if self.durable.upto() >= target {
                return Ok(());
            }
            self.advance();
            if self.durable.upto() >= target {
                return Ok(());
            }
            let mut lap = Lap::start();
            let pending = lock(&self.pending);
            lap.hit(Spot::PendingWait);
            if self.durable.upto() >= target {
                continue;
            }
            // `target` tak ka koi commit append ho chuka par fsync baaki? Sabse bada ticket (chhote sab saath le jaata hai).
            let need = drivable(&pending, target);
            drop(pending);
            lap.hit(Spot::PendingHold);
            match need {
                Some((ticket, ts)) => {
                    let started = Instant::now();
                    let synced = self.engine.inner().wait_durable(ticket);
                    self.meters.sync_wait(started.elapsed());
                    if let Err(e) = synced {
                        self.poison(&e.to_string());
                        // Apna hi record tha to asli storage error, warna "poisoned".
                        return Err(if ts == target {
                            TxnError::Storage(e)
                        } else {
                            self.poisoned_error()
                        });
                    }
                }
                // Drive karne ko kuch nahi aur poisoned: `target` tak ka chhed kabhi nahi bharega.
                // (Poison ki jaanch drive ke BAAD: fail hue ts se chhote, likhe ja chuke commits ab bhi ack hote hain.)
                None if self.poisoned.get().is_some() => return Err(self.poisoned_error()),
                None => {
                    // Chhota ts abhi append (ya mark) ho raha hai: jagane ka intezaar.
                    self.waiting.fetch_add(1, Ordering::SeqCst);
                    self.acks.sleep_unless(target, || {
                        self.durable.upto() >= target
                            || self.poisoned.get().is_some()
                            || drivable(&lock(&self.pending), target).is_some()
                    });
                    self.waiting.fetch_sub(1, Ordering::SeqCst);
                    lap.hit(Spot::ProgressSleep);
                }
            }
        }
    }

    /// Poora database `ready` wale checkpoint se badlo (Raft snapshot install, Day 68).
    ///
    /// Commit aur `begin` itni der rukte hain; chalti transactions aage [`TxnError::Replaced`] paati hain (jo scan khula
    /// hai wo apna purana data poora deta hai). Iske baad ka har `begin` naya data dekhta hai, aur commit ts peeche nahi
    /// jaata: `max(apna aakhri, naye data ka aakhri)` se aage.
    ///
    /// `inside` tab chalta hai jab sab ruke hain aur data abhi purana hai (upar ki caches saaf karne ke liye); uska `Err`
    /// install rok deta hai.
    pub fn replace_data(
        &self,
        ready: PreparedInstall,
        inside: impl FnOnce() -> Result<(), StorageError>,
    ) -> TxnResult<()> {
        // Commit se pehle padho: kharab ho to kuch badla hi nahi.
        let incoming = match ready.get_latest(LAST_TS_KEY)? {
            None => 0,
            Some(bytes) => decode_ts(&bytes)?,
        };
        let _gate = self.gate.write().unwrap_or_else(PoisonError::into_inner);
        if self.poisoned.get().is_some() {
            return Err(self.poisoned_error());
        }
        // Gate ke andar koi commit append ke beech nahi: bas fsync baaki. Purane handles ko unka jawab mil jaaye.
        self.await_durable(self.last_allotted.load(Ordering::SeqCst))?;
        let active = lock(&self.active);
        // Data badalne se PEHLE: reads apna data uthane ke baad generation dekhte hain, to naya data kabhi purani
        // transaction ko nahi milta. (Install fail ho to purani transactions bekaar mein dobara chalengi, bas.)
        self.generation.fetch_add(1, Ordering::SeqCst);
        inside()?;
        self.engine.inner().commit_install(ready)?;
        let last = self.last_allotted.load(Ordering::SeqCst).max(incoming);
        self.last_allotted.store(last, Ordering::SeqCst);
        self.applied.jump(last);
        self.durable.jump(last);
        self.publish_horizon(&active);
        Ok(())
    }

    /// Neeche ka storage engine (flush/compact jaise operational kaam ke liye).
    pub fn engine(&self) -> &Arc<MvccDb> {
        &self.engine
    }

    /// Read-only snapshot: ab tak ke committed data ka ek sthir nazaara, jab tak `Snapshot` zinda hai.
    /// Lambi padhai ke dauran compaction chale to bhi snapshot ko apne purane versions milte rehte hain.
    pub fn snapshot(self: &Arc<Self>) -> Snapshot {
        let mut txn = self.begin();
        // Read-only: read set jama karne ka koi fayda nahi.
        txn.set_read_tracking(false);
        Snapshot { txn }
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

    /// Commit pipeline ke counters: phase 1 latency, fsync wait, shard lock contention.
    pub fn commit_metrics(&self) -> CommitMetrics {
        self.meters.snapshot()
    }

    /// Conflict ki tasveer: table-group ke hisaab se ginti aur sabse garam keys (count-min sketch ka andaaza).
    pub fn conflict_stats(&self) -> ConflictStats {
        self.hot.snapshot()
    }

    /// Conflict wali key ko group (jaise table id) mein daalne ka niyam. Ek hi baar asar.
    pub fn set_conflict_grouper(&self, grouper: fn(&[u8]) -> Option<u32>) {
        self.hot.set_grouper(grouper);
    }

    // `target` tak ke saare commits WAL + MemTable mein hone tak ruko (fsync ka nahi). `false` = poisoned.
    fn await_applied(&self, target: u64) -> bool {
        if self.applied.upto() >= target {
            return true;
        }
        // Apne target ke hisaab se alag condvar: ek append sirf unhe jagata hai jinka target poora hua, saare 64
        // sote threads ko nahi.
        let turn = &self.turns[(target % TURNS) as usize];
        let mut order = lock(&self.order);
        while self.applied.upto() < target && self.poisoned.get().is_none() {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            order = turn.wait(order).unwrap_or_else(PoisonError::into_inner);
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
        self.applied.upto() >= target
    }

    /// `ts` tak ke saare commits ack layak (durable) hone tak ruko; zaroorat ho to fsync khud chalao. Jo ts durable ho
    /// chuka us par turant lautta hai. `Err` = wo commit kabhi durable nahi hoga (nateeja anjaan).
    pub fn wait_durable_ts(&self, ts: Ts) -> TxnResult<()> {
        self.await_durable(ts.0)
    }

    /// Aakhri committed ts.
    pub fn last_committed(&self) -> Ts {
        Ts(self.durable.upto())
    }

    /// **Sirf tests:** agla disk write fail hoga (manager poisoned ho jayega). Stable API nahi.
    #[doc(hidden)]
    pub fn inject_write_failure(&self) {
        self.fail_next_write.store(true, Ordering::SeqCst);
    }

    /// **Sirf tests:** har commit ke disk write se pehle `hook(commit_ts)` chalta hai (ek ts ko rokne ke liye). Stable API nahi.
    #[doc(hidden)]
    pub fn set_before_write_hook(&self, hook: Option<Arc<dyn Fn(u64) + Send + Sync>>) {
        *lock(&self.before_write_hook) = hook.map(Hook);
    }

    /// **Sirf tests:** abhi kitne commit (ya `begin_after`) apne se chhote ts ka intezaar kar rahe hain. Stable API nahi.
    #[doc(hidden)]
    pub fn waiting_commits(&self) -> u64 {
        self.waiting.load(Ordering::SeqCst)
    }

    /// `Some(wajah)` agar koi commit ka write fail ho chuka (manager ab commit nahi leta).
    pub fn poisoned(&self) -> Option<String> {
        self.poisoned.get().cloned()
    }

    /// Conflict history mein abhi kitni keys hain, saare shards saaf karne ke baad (testing/monitoring; stable API nahi).
    #[doc(hidden)]
    pub fn tracked_keys(&self) -> usize {
        self.publish_horizon(&lock(&self.active));
        self.shards.prune_all(self.horizon.load(Ordering::SeqCst))
    }
}

/// [`Txn::commit_async`] ka nateeja: commit ka faisla ho chuka (conflict nahi), durable hona baaki ho sakta hai.
///
/// `wait()` safal hone se pehle commit ko **ack mat samjho**. Handle drop karne par bhi durable hone tak ruka jaata hai
/// (nateeja phenk diya jaata hai), taaki koi commit adhar mein na rahe.
#[derive(Debug)]
#[must_use = "wait() ke bina commit ka nateeja pata nahi chalta"]
pub struct CommitHandle {
    manager: Arc<TxnManager>,
    ts: Ts,
    // `false` = read-only (intezaar ki cheez nahi) ya `wait` ho chuka.
    pending: bool,
}

impl CommitHandle {
    /// Commit ka ts (read-only transaction ka `read_ts`).
    pub fn ts(&self) -> Ts {
        self.ts
    }

    /// Durable hone (aur saare chhote ts ke durable hone) tak ruko. `Err` = commit ack nahi hua (nateeja anjaan).
    pub fn wait(mut self) -> TxnResult<Ts> {
        self.complete()?;
        Ok(self.ts)
    }

    // Ek hi baar: durable prefix mere ts tak pahunchne ka intezaar.
    fn complete(&mut self) -> TxnResult<()> {
        if !std::mem::take(&mut self.pending) {
            return Ok(());
        }
        self.manager.await_durable(self.ts.0)?;
        // Durable prefix aage badha: GC watermark bhi (warna agle begin/finish tak purana hi rehta).
        let mut lap = Lap::start();
        let active = lock(&self.manager.active);
        lap.hit(Spot::ActiveWait);
        self.manager.publish_horizon(&active);
        drop(active);
        lap.hit(Spot::ActiveHold);
        Counters::inc(&self.manager.counters.commits);
        Ok(())
    }
}

impl Drop for CommitHandle {
    fn drop(&mut self) {
        // `wait` na bulaya ho to bhi commit ko anjaam tak pahunchao; error manager ke poison mein yaad rehta hai.
        let _ = self.complete();
    }
}

/// Ek transaction. `commit` ya drop (= rollback) par khatam.
#[derive(Debug)]
pub struct Txn {
    manager: Arc<TxnManager>,
    // Day 68: shuru hote waqt ki `TxnManager::generation`.
    generation: u64,
    read_ts: Ts,
    // Day 51: TTL ke liye "abhi".
    now: u64,
    // Put wali keys ki `expire_at` (jinki TTL hai).
    expiries: HashMap<Bytes, u64>,
    // Day 42: lock table mein meri pehchaan.
    id: u64,
    // Decision 0055: `Some` = lock ke waqt pichhle commit ke fsync ka intezaar mat karo, uska ts yahan likh do.
    barrier: Option<Arc<AtomicU64>>,
    // Jin keys ke row locks mere paas hain.
    held: HashSet<Bytes>,
    // Locked keys ki lock ke waqt ki committed value (Delete = row nahi thi): snapshot ke upar ki parat.
    pins: BTreeMap<Bytes, Write>,
    // Locked key -> wo ts jis par padhi gayi (conflict check isi se).
    pinned_at: HashMap<Bytes, u64>,
    // Deadlock (`Some(true)`) / lock timeout (`Some(false)`) ho chuka: locks chhoot gaye, commit nahi ho sakta.
    aborted: Option<bool>,
    // Local buffer: put / delete / merge operands. BTreeMap: dobara likhne par aakhri jeete (merge judte hain).
    writes: BTreeMap<Bytes, Write>,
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
    // Session/request ka maanga durability level.
    requested: Option<Durability>,
    // Likhi gayi tables ke saaf-saaf bataye levels mein sabse strict.
    table_level: Option<Durability>,
    // Koi aisi write hui jiski table ne level nahi bataya.
    unlabelled_write: bool,
    // Database se kya-kya padha: merge wali key padhi gayi ho to uska conflict check chalta hai.
    reads: Mutex<Reads>,
    // `false` = abhi ke reads hisaab mein nahi (sirf maujoodgi dekhne wale, jinpar nateeja nirbhar nahi).
    track_reads: bool,
    // In prefix wali keys par write-write conflict check nahi (last-writer-wins tables).
    blind_prefixes: Vec<Vec<u8>>,
    // Commit par jaanche jaane wale guards (decision 0042).
    guards: Wanted,
    // Commit par banne wali column families (Day 49), likhe hue order mein.
    families: Vec<FamilyChange>,
}

// Ek DDL ka column family wala kaam. Conflict check paas hone ke BAAD, WAL append se pehle chalta hai: haarne wali
// transaction kuch nahi banati, aur is txn ka apna data seedha nayi family mein jaata hai.
#[derive(Debug)]
enum FamilyChange {
    Declare {
        prefixes: Vec<Vec<u8>>,
        strategy: CompactionStrategy,
    },
    Extend {
        member: Vec<u8>,
        prefixes: Vec<Vec<u8>>,
    },
}

// DDL ki column families banao. Na ban paane wali (prefix mein data) default mein rehti hai: galat nahi, bas ek log.
fn apply_families(engine: &MvccDb, changes: &[FamilyChange]) -> Result<(), StorageError> {
    for change in changes {
        let made = match change {
            FamilyChange::Declare { prefixes, strategy } => {
                engine.declare_family(prefixes, *strategy)?.is_some()
            }
            FamilyChange::Extend { member, prefixes } => engine.extend_family(member, prefixes)?,
        };
        if !made {
            tracing::debug!(?change, "column family nahi bani, keys default family mein");
        }
    }
    Ok(())
}

// Ek key ka pending write.
#[derive(Debug, Clone)]
enum Write {
    Put(Bytes),
    Delete,
    // Operands likhne ke order mein; base commit/read ke waqt storage se.
    Merge(Vec<Bytes>),
}

impl Write {
    // `work_mem` / seema ke liye payload bytes.
    fn payload(&self) -> usize {
        match self {
            Write::Put(v) => v.len(),
            Write::Delete => 0,
            Write::Merge(ops) => ops.iter().map(Bytes::len).sum(),
        }
    }
}

// Transaction ka read set: point keys aur scan ranges.
#[derive(Debug, Default)]
struct Reads {
    keys: HashSet<Bytes>,
    ranges: Vec<(Bytes, Bytes)>,
}

impl Reads {
    fn contains(&self, key: &[u8]) -> bool {
        self.keys.contains(key)
            || self
                .ranges
                .iter()
                .any(|(s, e)| &s[..] <= key && key < &e[..])
    }
}

// Abort ho chuki transaction par agle har kadam ka error: wahi wajah.
fn lock_abort(deadlock: bool) -> TxnError {
    if deadlock {
        TxnError::Deadlock
    } else {
        TxnError::LockTimeout
    }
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
        self.writes
            .get(key)
            .map_or(0, |w| key.len() + w.payload() + WRITE_OVERHEAD)
    }

    /// Is commit ke liye client (session ya request) ka maanga level; `None` = kuch nahi bataya.
    pub fn set_durability(&mut self, durability: Option<Durability>) {
        self.requested = durability;
    }

    /// Likhne wali layer batati hai: is transaction ne ek table likhi jiska apna level `table` hai (`None` = table ne
    /// kuch nahi bataya, jaise purane schema ya raw key-value).
    pub fn note_table_durability(&mut self, table: Option<Durability>) {
        match table {
            // `max`: kai tables mein se sabse strict.
            Some(level) => self.table_level = self.table_level.max(Some(level)),
            None => self.unlabelled_write = true,
        }
    }

    /// Commit kis level par hoga: client ke level aur likhi gayi tables ke levels mein se **sabse strict**.
    ///
    /// Jis table ka apna level nahi wo client ke level (na ho to manager ke default) par chalti hai; isliye session
    /// `Async` sirf wahan strict banta hai jahan table ne saaf `Strict` kaha.
    pub fn durability(&self) -> Durability {
        let default = self.manager.default_durability();
        // Client ne na bataya ho to bina-level wali writes default maangti hain.
        let base = self
            .requested
            .or_else(|| self.unlabelled_write.then_some(default));
        // `None < Some(Async) < Some(Strict)`, to `max` hi "sabse strict" hai.
        self.table_level.max(base).unwrap_or(default)
    }

    /// Is transaction ka snapshot ts.
    pub fn read_ts(&self) -> Ts {
        self.read_ts
    }

    /// Aage ke `get`/`scan` read set mein jaayein ya nahi (default: haan). `false` sirf tab jab padhi value par koi
    /// faisla **nirbhar nahi** (jaise blind merge se pehle "row hai ya nahi"), warna lost update ho sakta hai.
    pub fn set_read_tracking(&mut self, on: bool) {
        self.track_reads = on;
    }

    /// Is `prefix` se shuru hone wali meri writes par write-write conflict check mat karo (last-writer-wins).
    pub fn skip_conflict_check(&mut self, prefix: &[u8]) {
        if !self.blind_prefixes.iter().any(|p| p == prefix) {
            self.blind_prefixes.push(prefix.to_vec());
        }
    }

    /// Commit par `prefixes` (user key prefixes) ke liye `strategy` wali column family banao (dekho
    /// `Db::declare_family`). Prefix mein pehle se data ho to family nahi banti; data par koi asar nahi.
    pub fn declare_family(&mut self, prefixes: Vec<Vec<u8>>, strategy: CompactionStrategy) {
        self.families
            .push(FamilyChange::Declare { prefixes, strategy });
    }

    /// Commit par `member` prefix wali family mein `prefixes` jodo (`member` default family ka ho to kuch nahi).
    pub fn extend_family(&mut self, member: Vec<u8>, prefixes: Vec<Vec<u8>>) {
        self.families
            .push(FamilyChange::Extend { member, prefixes });
    }

    /// Ye commit `key` (jaise table ka schema) par **nirbhar** hai: mere snapshot ke baad kisi ne use badla
    /// ([`Txn::guard_update`]) to commit `Conflict` dega. `guard_shared` wale aapas mein kabhi nahi takraate.
    ///
    /// Guard sirf memory mein hai, data nahi likhta; bina write wala transaction kuch jaanchta bhi nahi.
    pub fn guard_shared(&mut self, key: &[u8]) {
        self.guard(key, GuardMode::Shared);
    }

    /// Main `key` badal raha hoon: jo commit purane snapshot se is par nirbhar hain wo mere baad `Conflict` paayenge.
    pub fn guard_update(&mut self, key: &[u8]) {
        self.guard(key, GuardMode::Update);
    }

    /// `guard_update`, aur ulta bhi: mere snapshot ke baad koi nirbhar commit ho chuka ho to **mera** commit `Conflict`
    /// dega (mujhe unka data dikha hi nahi, jaise index backfill ya table drop).
    pub fn guard_exclusive(&mut self, key: &[u8]) {
        self.guard(key, GuardMode::Exclusive);
    }

    // Data beech mein badla to nahi (Day 68)? Storage se value / iterator lene ke BAAD bulao: install pehle generation
    // badhata hai, phir data.
    fn check_current(&self) -> TxnResult<()> {
        if self.manager.generation.load(Ordering::SeqCst) == self.generation {
            Ok(())
        } else {
            Err(TxnError::Replaced)
        }
    }

    // Ek key par sabse bada maanga mode yaad rakho.
    fn guard(&mut self, key: &[u8], mode: GuardMode) {
        match self.guards.get_mut(key) {
            // pehle se hai: bada wala jeete (har row write par allocation bhi nahi)
            Some(held) => *held = (*held).max(mode),
            None => {
                self.guards.insert(Bytes::copy_from_slice(key), mode);
            }
        }
    }

    // `key` read set mein daalo.
    fn note_read(&self, key: &[u8]) {
        if self.track_reads {
            let mut reads = lock(&self.reads);
            if !reads.keys.contains(key) {
                reads.keys.insert(Bytes::copy_from_slice(key));
            }
        }
    }

    /// `key` ka row lock lo aur uski **abhi ki** committed value pin karo (aage ke `get`/`scan` wahi dekhte hain, aur
    /// conflict check us waqt se hota hai). Lock commit / rollback / drop par chhootta hai. Kisi aur ke paas ho to
    /// rukta hai; [`TxnError::Deadlock`] / [`TxnError::LockTimeout`] par ye transaction apne saare locks chhod deti hai.
    pub fn lock_key(&mut self, key: &[u8]) -> TxnResult<()> {
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        if self.pinned_at.contains_key(key) {
            return Ok(());
        }
        let key = Bytes::copy_from_slice(key);
        // Locks bhi RAM lete hain: write set ki hi seema mein ginti.
        self.account(0, key.len() + WRITE_OVERHEAD)?;
        self.acquire(&key)?;
        let manager = Arc::clone(&self.manager);
        let last = manager.shards.last_commit(&key).unwrap_or(0);
        match &self.barrier {
            // Pichhla commit jiski ts history mein hai, padhne layak (durable) hone tak ruko.
            None => manager.await_durable(last)?,
            // Sirf uske WAL + MemTable mein pahunchne ka intezaar; durable hone ka caller ke zimme.
            Some(barrier) => {
                if !manager.await_applied(last) {
                    return Err(manager.poisoned_error());
                }
                barrier.fetch_max(last, Ordering::SeqCst);
            }
        }
        // Lock mere paas hai, to `last` ke baad is key ko koi commit nahi kar sakta.
        let at = manager.durable.upto().max(self.read_ts.0).max(last);
        let value = manager
            .engine
            .get_at_time(&key, Ts(at), self.now)?
            .map(|(v, _)| v);
        self.check_current()?;
        self.account(0, value.as_ref().map_or(0, Bytes::len))?;
        self.pinned_at.insert(key.clone(), at);
        self.pins
            .insert(key, value.map_or(Write::Delete, Write::Put));
        Ok(())
    }

    /// Row lock ke waqt pichhle commit ke fsync ka intezaar **talo** (decision 0055): `lock_key` uski ts `barrier` mein
    /// (max) likhta hai aur us commit ki value pin karta hai, chahe wo abhi durable na ho. `None` = wapas aam tareeka.
    ///
    /// **Zimmedari caller ki:** is transaction se padhi koi cheez client ko tab tak na do jab tak
    /// [`TxnManager::wait_durable_ts`]`(barrier)` safal na ho jaye. Is transaction ka apna commit khud safe hai: uska ts
    /// bada hai, to ack prefix rule se predecessor ke baad hi aata hai.
    pub fn defer_lock_durability(&mut self, barrier: Option<Arc<AtomicU64>>) {
        self.barrier = barrier;
    }

    /// Kya `key` is transaction ne [`Txn::lock_key`] se lock ki hai?
    pub fn holds_lock(&self, key: &[u8]) -> bool {
        self.pinned_at.contains_key(key)
    }

    /// `[start, end)` ke andar meri locked keys, sorted. (Inke `get` snapshot nahi, lock ke waqt ki value dete hain,
    /// to snapshot wale index se inhe dhoondhna kaafi nahi.)
    pub fn locked_keys<'a>(&'a self, start: &[u8], end: &[u8]) -> impl Iterator<Item = &'a Bytes> {
        self.pins
            .range::<[u8], _>((Bound::Included(start), Bound::Excluded(end)))
            .map(|(k, _)| k)
    }

    /// Kya koi row lock mere paas hai?
    pub fn has_locks(&self) -> bool {
        !self.held.is_empty()
    }

    // Lock table se `key` lo. Deadlock / timeout = abort: saare locks turant chhodo taaki doosre aage badhein.
    fn acquire(&mut self, key: &Bytes) -> TxnResult<()> {
        if let Some(deadlock) = self.aborted {
            return Err(lock_abort(deadlock));
        }
        let weight = self.held.len() + self.writes.len();
        match self
            .manager
            .locks
            .acquire(&self.manager.shards, self.id, key, weight, self.deadline)
        {
            Ok(_) => {
                self.held.insert(key.clone());
                Ok(())
            }
            Err(e) => {
                // Deadline sirf is statement ka: txn aur uske locks rehte hain (baaki fail statements jaisa).
                if !matches!(e, TxnError::DeadlineExceeded) {
                    self.aborted = Some(matches!(e, TxnError::Deadlock));
                    self.release_locks();
                }
                Err(e)
            }
        }
    }

    fn release_locks(&mut self) {
        if !self.held.is_empty() {
            Locks::release(&self.manager.shards, self.id, &self.held);
            self.held.clear();
        }
    }

    /// `key` padhta hai: pehle apni likhi hui (local buffer), warna snapshot se. Pending merge ho to snapshot ki value
    /// par lagakar (aur ye ek read hai: us key ka conflict check ab hoga).
    pub fn get(&self, key: &[u8]) -> TxnResult<Option<Bytes>> {
        Ok(self.get_with_expiry(key)?.map(|(value, _)| value))
    }

    /// `get`, saath mein key ki `expire_at` (`0` = TTL nahi): likhne wali layer purani TTL bachane ke liye use karti hai.
    pub fn get_with_expiry(&self, key: &[u8]) -> TxnResult<Option<(Bytes, u64)>> {
        let pending = match self.writes.get(key) {
            Some(Write::Put(v)) => {
                let expire_at = self.expiries.get(key).copied().unwrap_or(0);
                return Ok(Some((v.clone(), expire_at)));
            }
            Some(Write::Delete) => return Ok(None),
            Some(Write::Merge(ops)) => Some(ops),
            None => None,
        };
        // Reserved key user ko nahi dikhti.
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        self.note_read(key);
        // Locked key: snapshot nahi, lock ke waqt ki value.
        let engine = &self.manager.engine;
        let base = match self.pins.get(key) {
            // Locked key: expiry usi ts ke version ki jis par pin hua.
            Some(Write::Put(v)) => {
                let at = self.pinned_at.get(key).map_or(self.read_ts, |&ts| Ts(ts));
                let expire_at = engine.get_at_time(key, at, self.now)?.map_or(0, |(_, e)| e);
                Some((v.clone(), expire_at))
            }
            Some(_) => None,
            None => engine.get_at_time(key, self.read_ts, self.now)?,
        };
        self.check_current()?;
        match (base, pending) {
            // Merge row ki TTL nahi badalta.
            (Some((base, expire_at)), Some(ops)) => {
                Ok(Some((engine.apply_merge(base, ops)?, expire_at)))
            }
            (base, _) => Ok(base),
        }
    }

    /// `key` par merge operand jodo (bina padhe). Jis transaction ne ye key padhi nahi, uska is key par conflict check
    /// nahi hota: do merges commute karte hain (commit order hi fold order hai).
    pub fn merge(&mut self, key: &[u8], operand: &[u8]) -> TxnResult<()> {
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        let operand = Bytes::copy_from_slice(operand);
        let next = match self.writes.get(key) {
            // Apni hi put ke baad: seedha us value par lagao (normal write hi rehta hai).
            Some(Write::Put(v)) => Write::Put(
                self.manager
                    .engine
                    .apply_merge(v.clone(), std::slice::from_ref(&operand))?,
            ),
            // Apne delete ke baad: row hai hi nahi.
            Some(Write::Delete) => Write::Delete,
            Some(Write::Merge(ops)) => {
                let mut ops = ops.clone();
                ops.push(operand);
                Write::Merge(ops)
            }
            None => Write::Merge(vec![operand]),
        };
        self.account(
            self.write_size(key),
            key.len() + next.payload() + WRITE_OVERHEAD,
        )?;
        self.writes.insert(Bytes::copy_from_slice(key), next);
        Ok(())
    }

    /// `[start, end)` ke live key-value jode, sorted: snapshot ka data **aur** is transaction ki apni likhi hui
    /// (put dikhte hain, delete chhupte hain). Lazy hai. `start >= end` par khaali.
    pub fn scan(&self, start: &[u8], end: &[u8]) -> TxnResult<SnapshotScan<'_>> {
        self.scan_with(start, end, true)
    }

    /// [`Txn::scan`], sirf values: item ki key khaali ho sakti hai (us par bharosa mat karo). Read set, apni writes, locks
    /// aur deadline bilkul `scan` jaise.
    pub fn scan_values(&self, start: &[u8], end: &[u8]) -> TxnResult<SnapshotScan<'_>> {
        self.scan_with(start, end, false)
    }

    fn scan_with(&self, start: &[u8], end: &[u8], keys: bool) -> TxnResult<SnapshotScan<'_>> {
        if start >= end {
            return Ok(Box::new(std::iter::empty()));
        }
        // Range read set mein (is range ki merge keys ka conflict check hoga).
        if self.track_reads {
            let range = (Bytes::copy_from_slice(start), Bytes::copy_from_slice(end));
            let mut reads = lock(&self.reads);
            if reads.ranges.last() != Some(&range) {
                reads.ranges.push(range);
            }
        }
        let bounds = (Bound::Included(start), Bound::Excluded(end));
        // Is range mein apni writes, pins ya reserved keys hon to key se tulna hoti hai: tab key banani hi padegi.
        let plain = !keys
            && start > RESERVED_PREFIX
            && !start.starts_with(RESERVED_PREFIX)
            && self.writes.range::<[u8], _>(bounds).next().is_none()
            && self.pins.range::<[u8], _>(bounds).next().is_none();
        let engine = &self.manager.engine;
        let base = if plain {
            engine.scan_values_at_time(start, end, self.read_ts, self.now)?
        } else {
            engine.scan_at_time(start, end, self.read_ts, self.now)?
        };
        self.check_current()?;
        // Snapshot ki reserved keys chhupao, errors `TxnError` mein.
        let base = base.filter_map(|item| match item {
            Ok((key, _)) if key.starts_with(RESERVED_PREFIX) => None,
            Ok(pair) => Some(Ok(pair)),
            Err(e) => Some(Err(TxnError::Storage(e))),
        });
        // Locked keys ki pinned values snapshot ke upar (local writes unke bhi upar).
        let base: SnapshotScan<'_> = if self.pins.is_empty() {
            Box::new(base)
        } else {
            Box::new(MergeLocal {
                base: (Box::new(base) as SnapshotScan<'_>).peekable(),
                local: self
                    .pins
                    .range::<[u8], _>((Bound::Included(start), Bound::Excluded(end)))
                    .peekable(),
                engine: &self.manager.engine,
            })
        };
        // Local keys reserved nahi ho sakti (put/delete rok dete hain).
        let local = self
            .writes
            .range::<[u8], _>((Bound::Included(start), Bound::Excluded(end)));
        let merged = MergeLocal {
            base: base.peekable(),
            local: local.peekable(),
            engine: &self.manager.engine,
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

    /// Is transaction ne ab tak jo padha: akeli keys `(key, None)` aur ranges `(start, Some(end))`.
    pub fn read_set(&self) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        let reads = lock(&self.reads);
        let points = reads.keys.iter().map(|k| (k.to_vec(), None));
        let ranges = reads
            .ranges
            .iter()
            .map(|(s, e)| (s.to_vec(), Some(e.to_vec())));
        points.chain(ranges).collect()
    }

    /// `start` key (`end = None`) ya `[start, end)` range ke content ka 128-bit hash, aur kitne bytes hash hue. Do
    /// replicas jinke paas wahi data hai wahi hash nikaalte hain (commit ts hash mein nahi). `max` bytes se zyada ho to
    /// [`TxnError::TooLarge`].
    pub fn digest(
        &self,
        start: &[u8],
        end: Option<&[u8]>,
        max: usize,
    ) -> TxnResult<([u8; 16], usize)> {
        let mut hasher = Xxh3::new();
        let mut used = 0usize;
        // Length pehle: ("ab","c") aur ("a","bc") ka hash alag rahe.
        let mut feed = |key: &[u8], value: &[u8]| {
            for part in [key, value] {
                hasher.update(&(part.len() as u64).to_le_bytes());
                hasher.update(part);
            }
            used = used.saturating_add(key.len() + value.len());
            if used > max {
                return Err(TxnError::TooLarge { used, limit: max });
            }
            Ok(())
        };
        match end {
            // Khaali hash = key thi hi nahi.
            None => {
                if let Some(value) = self.get(start)? {
                    feed(start, &value)?;
                }
            }
            Some(end) => {
                for item in self.scan(start, end)? {
                    let (key, value) = item?;
                    feed(&key, &value)?;
                }
            }
        }
        Ok((hasher.digest128().to_le_bytes(), used))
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
        // Aam put ki koi TTL nahi (pehle ki `put_with_expiry` bhi hat jaati hai).
        if !self.expiries.is_empty() {
            self.expiries.remove(key);
        }
        self.writes.insert(
            Bytes::copy_from_slice(key),
            Write::Put(Bytes::copy_from_slice(value)),
        );
        Ok(())
    }

    /// `put`, par `expire_at` (unix seconds) se aage key dikhti nahi. `0` = kabhi expire nahi (aam `put`).
    pub fn put_with_expiry(&mut self, key: &[u8], value: &[u8], expire_at: u64) -> TxnResult<()> {
        self.put(key, value)?;
        if expire_at != 0 {
            self.expiries.insert(Bytes::copy_from_slice(key), expire_at);
        }
        Ok(())
    }

    /// Is transaction ka TTL "abhi" (unix seconds).
    pub fn now(&self) -> u64 {
        self.now
    }

    /// `key` ko delete karta hai (commit tak sirf local).
    pub fn delete(&mut self, key: &[u8]) -> TxnResult<()> {
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        // Delete bhi write set mein jagah leta hai (tombstone).
        self.account(self.write_size(key), key.len() + WRITE_OVERHEAD)?;
        if !self.expiries.is_empty() {
            self.expiries.remove(key);
        }
        self.writes
            .insert(Bytes::copy_from_slice(key), Write::Delete);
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

    /// Commit: conflict check, phir ek atomic batch. Safal hone par `commit_ts`. (= `commit_async()?.wait()`.)
    ///
    /// Sirf padhne wala (koi write nahi) transaction kuch nahi likhta aur apna `read_ts` lautata hai.
    pub fn commit(self) -> TxnResult<Ts> {
        self.commit_async()?.wait()
    }

    /// Commit ka pehla hissa: conflict check + ts + WAL append, fsync ka intezaar **nahi**. Conflict yahin pata chalta hai.
    /// Lautaye [`CommitHandle`] ka `wait()` durable hone par poora hota hai; kai handles ek hi fsync baant sakte hain.
    ///
    /// Is commit ke writes naye `begin` ko tab tak nahi dikhte jab tak wo (aur saare chhote ts) durable na hon.
    /// Apne hi agle transaction mein dikhane ke liye [`TxnManager::begin_after`].
    pub fn commit_async(mut self) -> TxnResult<CommitHandle> {
        let started = Instant::now();
        let mut lap = Lap::start();
        let manager = Arc::clone(&self.manager);
        let read_ts = self.read_ts.0;
        // Level ab tay: iske baad writes nahi badalte.
        let durability = self.durability();
        // Ab `Drop` dobara finish na kare; neeche har raaste par `finish` khud bulate hain.
        self.finished = true;

        // Lock nahi mil paya tha: aadhi padhi transaction commit nahi hoti.
        if let Some(deadlock) = self.aborted {
            manager.finish(read_ts);
            return Err(lock_abort(deadlock));
        }
        // Pehle ek write fail ho chuka: koi naya commit nahi (fail-stop).
        if manager.poisoned.get().is_some() {
            manager.finish(read_ts);
            return Err(manager.poisoned_error());
        }
        if self.writes.is_empty() && self.logs.is_empty() {
            Counters::inc(&manager.counters.read_only_commits);
            manager.finish(read_ts);
            return Ok(CommitHandle {
                manager,
                ts: self.read_ts,
                pending: false,
            });
        }

        // Kin keys par conflict check nahi: last-writer-wins prefix, ya bina padhe sirf merge.
        let skip: HashSet<Bytes> = {
            let reads = lock(&self.reads);
            self.writes
                .iter()
                .filter(|(key, write)| {
                    self.blind_prefixes.iter().any(|p| key.starts_with(p))
                        || (matches!(write, Write::Merge(_)) && !reads.contains(key))
                })
                .map(|(key, _)| key.clone())
                .collect()
        };

        // ---- Charan 1: sirf apni keys ke shards lock karke faisla.
        let plan = manager.shards.plan(self.writes.keys());
        // Commit ke waqt jin locked keys ke liye rukna pada.
        let mut waited: HashSet<Bytes> = HashSet::new();
        lap.hit(Spot::Prep);
        // `gate`: ts milne se WAL mein darj hone tak data badla nahi ja sakta.
        let (commit_ts, gate) = loop {
            let gate = manager.gate.read().unwrap_or_else(PoisonError::into_inner);
            if let Err(e) = self.check_current() {
                manager.finish(read_ts);
                return Err(e);
            }
            // Guard lock PEHLE (lock order), aur record tak pakde raho: check aur darj ke beech koi DDL na ghuse.
            let mut guarded = manager.guards.lock(&self.guards);
            let mut locked = manager.shards.lock(&plan, &manager.meters);
            lap.hit(Spot::ShardWait);
            // Koi aur row lock pakde hai: shard locks chhod kar uski line mein lago, phir dobara. Check aur record ek
            // hi shard lock mein hain, isliye beech mein naya lock nahi aa sakta.
            if let Some(key) = locked.locked_by_other(&plan, self.id) {
                drop(locked);
                // Schema guard bhi chhodo: lock holder ke commit ko yahi guard chahiye, pakde rahe to dono atak jaate.
                drop(guarded);
                // Gate bhi: install line mein ho to lock holder apna commit shuru hi nahi kar paata.
                drop(gate);
                if let Err(e) = self.acquire(&key) {
                    manager.finish(read_ts);
                    return Err(e);
                }
                waited.insert(key);
                continue;
            }
            let horizon = manager.horizon.load(Ordering::SeqCst);
            // Pehle schema guard, phir keys ka write-write conflict.
            let clash = guarded
                .conflict(&self.guards, read_ts)
                .or_else(|| locked.conflicts(&plan, read_ts, horizon, &skip, &self.pinned_at));
            if let Some(key) = clash {
                drop(locked);
                drop(guarded);
                Counters::inc(&manager.counters.conflicts);
                manager.hot.record(&key);
                tracing::debug!(
                    read_ts,
                    "commit conflict: kisi aur ne likhi key commit kar di"
                );
                manager.finish(read_ts);
                return Err(if waited.contains(&key) {
                    TxnError::LockedConflict { key }
                } else {
                    TxnError::Conflict
                });
            }
            // Ts shard locks ke ANDAR: same key ka agla commit ye locks baad mein payega, to uska ts bhi bada hoga.
            if let Some(ts) = manager.allot_ts() {
                // Keys abhi se history mein (pending): baad wala writer conflict dekhega, chahe mera write disk par na ho.
                locked.record(&plan, ts);
                guarded.record(&self.guards, ts, horizon);
                break (ts, gate);
            }
            // In-flight seema bhari: locks chhodo, sabse purane ko durable karwao, phir dobara (check bhi dobara).
            drop(locked);
            drop(guarded);
            manager.meters.window_stall();
            if let Err(e) = manager.await_durable(manager.durable.upto() + 1) {
                manager.finish(read_ts);
                return Err(e);
            }
        };
        lap.hit(Spot::ShardHold);
        manager.finish(read_ts);
        lap.skip();
        manager
            .shards
            .prune_one(manager.horizon.load(Ordering::SeqCst));
        manager.meters.phase1(started.elapsed());
        lap.hit(Spot::Prune);

        // ---- Charan 2 (bina shard locks): batch banana aur WAL append (fsync yahan nahi).
        // Bina conflict check wali writes ka append order = ts order hona zaroori: ek hi key ke do aise commits saath
        // chal sakte hain, aur ulta append materialize/compaction ko aadhi chain dikhata. Isliye pehle chhote ts append hon.
        if !skip.is_empty() && !manager.await_applied(commit_ts - 1) {
            return Err(manager.poisoned_error());
        }
        let mut batch = WriteBatch::new();
        let mut merges = Vec::new();
        for (key, write) in &self.writes {
            match write {
                Write::Put(value) => batch.put(key.clone(), value.clone()),
                Write::Delete => batch.delete(key.clone()),
                Write::Merge(ops) => merges.push((key.clone(), ops.clone())),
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
        let hook = lock(&manager.before_write_hook).clone();
        if let Some(Hook(h)) = hook {
            h(commit_ts);
        }
        // Column families data se PEHLE (manifest mein pakki), taaki is batch ki keys seedha apni family mein jaayein.
        if let Err(e) = apply_families(&manager.engine, &self.families) {
            manager.poison(&e.to_string());
            return Err(TxnError::Storage(e));
        }
        let wrote = if manager.fail_next_write.swap(false, Ordering::SeqCst) {
            Err(StorageError::Io(std::io::Error::other(
                "nakli write failure (test)",
            )))
        } else {
            lap.hit(Spot::BuildBatch);
            manager.engine.write_commit_deferred(
                batch,
                &self.expiries,
                &merges,
                Ts(commit_ts),
                durability,
            )
        };
        match wrote {
            Ok(ticket) => {
                manager.register(ticket, commit_ts, durability);
                drop(gate);
                Ok(CommitHandle {
                    manager,
                    ts: Ts(commit_ts),
                    pending: true,
                })
            }
            Err(e) => {
                // Is ts mein chhed: aage ke ts `last_committed` tak kabhi nahi pahunchenge. Fail-stop: sab ko jagao.
                manager.poison(&e.to_string());
                Err(TxnError::Storage(e))
            }
        }
    }

    /// Transaction chhod do; kuch likha nahi jaata. (Drop se bhi wahi hota hai.)
    pub fn rollback(self) {}
}

/// Snapshot scan aur local writes ka lazy merge. Barabari par local jeet-ta hai (wo naya hai); local delete key ko hata deta hai.
struct MergeLocal<'a, B: Iterator<Item = TxnResult<(Bytes, Bytes)>>> {
    base: Peekable<B>,
    local: Peekable<std::collections::btree_map::Range<'a, Bytes, Write>>,
    // Pending merge ko base value par lagane ke liye.
    engine: &'a MvccDb,
}

impl<B: Iterator<Item = TxnResult<(Bytes, Bytes)>>> Iterator for MergeLocal<'_, B> {
    type Item = TxnResult<(Bytes, Bytes)>;

    fn next(&mut self) -> Option<Self::Item> {
        // Aage koi local write nahi (aam read): base ki row bina peek aur key clone ke.
        if self.local.peek().is_none() {
            return self.base.next();
        }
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
            // Barabar key par base ki value (pending merge ko chahiye).
            let mut under = None;
            let take_local = match (&base_key, &local_key) {
                (None, None) => return None,
                (Some(_), None) => false,
                (None, Some(_)) => true,
                (Some(b), Some(l)) => {
                    if b == l {
                        // Dono mein ek hi key: base wali chhodo, local lagu.
                        under = self.base.next().and_then(Result::ok).map(|(_, v)| v);
                    }
                    l <= b
                }
            };
            if take_local {
                let (k, v) = self.local.next()?;
                match v {
                    Write::Put(v) => return Some(Ok((k.clone(), v.clone()))),
                    Write::Delete => continue, // local delete
                    Write::Merge(ops) => match under {
                        Some(base) => {
                            return Some(
                                self.engine
                                    .apply_merge(base, ops)
                                    .map(|v| (k.clone(), v))
                                    .map_err(TxnError::Storage),
                            )
                        }
                        // Base row hi nahi: merge ka koi asar nahi.
                        None => continue,
                    },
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
        let inner =
            self.txn
                .manager
                .engine
                .scan_at_time(start, end, self.txn.read_ts, self.txn.now)?;
        self.txn.check_current()?;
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
        // Row locks har raaste par yahin chhootte hain (commit mein: WAL append + register ke baad).
        self.release_locks();
        // TTL pin bhi har raaste par yahin (commit `self` ko leta hai).
        let mut lap = Lap::start();
        self.manager.engine.unpin_time(self.now);
        lap.hit(Spot::PinTime);
        if !self.finished {
            Counters::inc(&self.manager.counters.rollbacks);
            self.manager.finish(self.read_ts.0);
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

    // `scan_values` = `scan` ki values: apni writes, delete, pending merge, locked (pinned) key aur reserved keys ke saath bhi.
    #[test]
    fn scan_values_sees_exactly_what_scan_sees() {
        struct Append;
        impl wisedb_storage::MergeOperator for Append {
            fn apply(&self, base: &[u8], operand: &[u8]) -> wisedb_storage::Result<Vec<u8>> {
                Ok([base, operand].concat())
            }
        }
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        mgr.engine().set_merge_operator(Arc::new(Append));
        for k in ["a", "b", "c", "d", "e"] {
            set(&mgr, k, &format!("{k}1"));
        }
        let values = |t: &Txn, lo: &[u8], hi: &[u8]| {
            let of = |s: SnapshotScan<'_>| s.map(|r| r.unwrap().1).collect::<Vec<_>>();
            let (all, only) = (
                of(t.scan(lo, hi).unwrap()),
                of(t.scan_values(lo, hi).unwrap()),
            );
            assert_eq!(all, only, "{lo:?}..{hi:?}");
            only
        };
        let mut t = mgr.begin();
        // Aam raasta: apni koi write nahi, to key banti hi nahi.
        assert!(t
            .scan_values(b"a", b"z")
            .unwrap()
            .all(|r| r.unwrap().0.is_empty()));
        assert_eq!(values(&t, b"a", b"z").len(), 5);
        // Range reserved key ko chhue: wo chhupi rahe.
        assert_eq!(values(&t, b"", &[0xFF]).len(), 5);
        // Apni writes: overwrite, delete, nayi key, pending merge.
        t.put(b"b", b"b2").unwrap();
        t.delete(b"c").unwrap();
        t.put(b"cc", b"new").unwrap();
        t.merge(b"d", b"+x").unwrap();
        assert_eq!(
            values(&t, b"a", b"z"),
            [b("a1"), b("b2"), b("new"), b("d1+x"), b("e1")]
        );
        t.rollback();
        // Lock ke waqt ki value snapshot se nayi hai: wahi dikhe.
        let mut t = mgr.begin();
        set(&mgr, "a", "a9");
        t.lock_key(b"a").unwrap();
        assert_eq!(values(&t, b"a", b"b"), [b("a9")]);
    }

    // Key na banane se read tracking nahi badalti: padhi hui range read set mein, aur us par conflict pehle jaisa.
    #[test]
    fn scan_values_is_tracked_like_scan() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "k1", "1");
        let t = mgr.begin();
        // iterator chhue bina bhi: range scan kholte hi darj hoti hai
        let _ = t.scan_values(b"k", b"l").unwrap();
        assert_eq!(t.read_set(), vec![(b"k".to_vec(), Some(b"l".to_vec()))]);
        let mut late = mgr.begin();
        late.set_deadline(Some(std::time::Instant::now()));
        assert!(matches!(
            late.scan_values(b"k", b"l").unwrap().next(),
            Some(Err(TxnError::DeadlineExceeded))
        ));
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
