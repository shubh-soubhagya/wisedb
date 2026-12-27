//! MVCC: har key ke kai versions (timestamp ke saath), aur "ts par kya dikhta tha" padhna.
//!
//! `MvccDb` ek patla wrapper hai jo [`Db`] ke upar chalta hai. `Db` aur uska disk format bilkul nahi badla:
//! har version ek alag normal key-value hai, jiski key mein timestamp juda hai.
//!
//! # Internal key
//! `escape(user_key) ++ 0x00 0x00 ++ (u64::MAX - ts).to_be_bytes()`
//!
//! - **`u64::MAX - ts`**: bade `ts` ka matlab chhota number, to same key ke **naye versions pehle** sort hote hain.
//!   Isliye "ts par sabse nayi value" = seek karke pehla item.
//! - **escape**: user key ke har `0x00` byte ko `0x00 0xFF` likhte hain, aur end `0x00 0x00` se. Plan mein
//!   "length-prefix" ka sujhav tha, par length pehle rakhne se keys ka sorted order tut jaata hai (chhoti keys pehle,
//!   chahe bytes kuch bhi hon) aur `scan` range kaam nahi karti. Ye escaping order **bachaati** hai:
//!   `"a" < "a\0" < "ab"` internal keys mein bhi waisa hi rehta hai.
//!
//! # Value
//! Pehla byte tag: `1` = Put (baaki bytes value), `0` = Delete (MVCC tombstone, ye ek asli version hai
//! jo purane versions ko us ts ke baad chhupata hai), `2` = **Merge** (Day 41).
//!
//! # Merge version (format version 1)
//! `[2][1][count u32 LE] ([len u32 LE][operand])*`. Operand opaque bytes hain; unka matlab upar ki layer ka
//! [`MergeOperator`] jaanta hai. Padhne par: sabse naye merge versions se neeche pehle Put tak jao (base), phir
//! operands **purane se naye** order mein lagao. Base na ho (key kabhi bani nahi / delete ho chuki) to merge ka koi
//! asar nahi. Purane data mein sirf tag 0/1 the, wo waise hi padhe jaate hain.
//!
//! Lambi chain read ko mehenga na kare isliye likhte waqt [`MAX_SUCCESSIVE_MERGES`] par poori value (Put) likh di jaati hai.
//!
//! # TTL version (Day 51, format version 1)
//! `[3][1][expire_at u64 LE][value]`: aam Put, bas `expire_at` (unix seconds) se aage "hai hi nahi" (neeche ka purana
//! version wapas **nahi** dikhta). Waqt padhne wala batata hai (`get_at_time`), taaki ek transaction ko poori umar ek hi
//! "abhi" dikhe aur Raft ke saare nodes wahi faisla lein. Compaction expired value ko tombstone banati hai, par sirf
//! [`MvccDb`] ke expiry horizon tak: `min(ghadi, sabse purane chalte transaction ka waqt, ceiling)`.
//!
//! # Seemayein
//! Purane versions abhi kabhi nahi hatte (compaction version-unaware hai). Garbage collection Day 11 mein, watermark ke saath.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use bytes::Bytes;

use crate::batch::{BatchOp, WriteBatch};
use crate::db::Db;
use crate::engine::{Engine, ScanIter, Value};
use crate::error::{Result, StorageError};
use crate::family::CompactionStrategy;
use crate::filter::{CompactionFilter, CompactionSession, EntryClass};
use crate::memtable::Entry;
use crate::metrics::Metrics;
use crate::wal::Durability;

/// Ek logical timestamp. Bada ts = baad ka. Koi bhi `u64` valid hai.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ts(pub u64);

/// Value ka tag: tombstone.
const TAG_DELETE: u8 = 0;
/// Value ka tag: asli value.
const TAG_PUT: u8 = 1;
/// Value ka tag: merge operands.
const TAG_MERGE: u8 = 2;
/// Merge version ke andar ka format version.
const MERGE_FORMAT: u8 = 1;
/// Value ka tag: TTL wali value (Day 51).
const TAG_TTL: u8 = 3;
/// TTL version ke andar ka format version.
const TTL_FORMAT: u8 = 1;
/// TTL header: tag + format + expire_at.
const TTL_HEADER: usize = 10;
/// Ek scan itne se zyada deleted / expired keys lange to warning.
const TOMBSTONE_WARN: u64 = 1000;
/// Ek key par itne lagataar merge versions ke baad agla write operand ki jagah poori (folded) value likhta hai, taaki
/// read kabhi isse zyada versions na chale.
pub const MAX_SUCCESSIVE_MERGES: usize = 16;

/// Merge operand ko value par lagane ka niyam, upar ki layer deti hai (storage ko row format nahi pata).
///
/// **Deterministic** hona zaroori: wahi base + wahi operand = wahi nateeja (replay, compaction, cluster).
pub trait MergeOperator: Send + Sync {
    /// `base` par `operand` lagakar nayi value.
    fn apply(&self, base: &[u8], operand: &[u8]) -> Result<Vec<u8>>;
}

/// Wall clock (unix seconds). Tests nakli ghadi dete hain.
pub type ExpiryClock = Arc<dyn Fn() -> u64 + Send + Sync>;

// Asli ghadi. 1970 se pehle ho to 0 (tab kuch expire nahi hota).
fn wall_clock() -> ExpiryClock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    })
}

// TTL ka saanjha waqt: ghadi, chalte transactions ke "abhi" (pins), aur upar ki seema (Raft).
struct Expiry {
    clock: RwLock<ExpiryClock>,
    // Pin kiya hua waqt -> kitne transactions.
    pins: Mutex<BTreeMap<u64, usize>>,
    // Horizon isse aage nahi jaata (default koi seema nahi).
    ceiling: AtomicU64,
}

impl Expiry {
    fn now(&self) -> u64 {
        let clock = self.clock.read().unwrap_or_else(PoisonError::into_inner);
        clock()
    }

    // Compaction is waqt tak expire hua data hata sakti hai. Pins ke lock ke andar ghadi padhte hain, taaki beech mein
    // koi transaction purane "abhi" ke saath na ghus jaaye.
    fn horizon(&self) -> u64 {
        let pins = self.pins.lock().unwrap_or_else(PoisonError::into_inner);
        let oldest = pins.keys().next().copied().unwrap_or(u64::MAX);
        self.now()
            .min(oldest)
            .min(self.ceiling.load(Ordering::SeqCst))
    }
}

// `expire_at` (0 = kabhi nahi) `now` par beet chuka?
fn expired(expire_at: u64, now: u64) -> bool {
    expire_at != 0 && expire_at <= now
}

// Registered operator (na ho to merge padhna error).
type Merger = Arc<OnceLock<Arc<dyn MergeOperator>>>;

/// Key ke aakhir mein ts ke bytes.
const TS_LEN: usize = 8;

/// Multi-version engine ka interface.
pub trait MvccEngine: Send + Sync {
    /// `key` ki wo value jo `read_ts` par dikhti thi (`ts <= read_ts` wala sabse naya version).
    /// Us version ka delete hona ya koi version na hona: `None`.
    fn get_at(&self, key: &[u8], read_ts: Ts) -> Result<Option<Value>>;

    /// `[start, end)` ke live key-value jode, sorted, jaise `read_ts` par dikhte the.
    fn scan_at(&self, start: &[u8], end: &[u8], read_ts: Ts) -> Result<ScanIter<'_>>;

    /// Batch ke saare operations ek saath, ek hi `commit_ts` par, atomically likhta hai.
    fn write_batch_at(&self, batch: WriteBatch, commit_ts: Ts) -> Result<()>;
}

// Order-preserving escape: 0x00 -> 0x00 0xFF.
fn push_escaped(out: &mut Vec<u8>, user_key: &[u8]) {
    for &byte in user_key {
        out.push(byte);
        if byte == 0 {
            out.push(0xFF);
        }
    }
}

// User key prefixes -> storage prefixes. Escape jodne par bachta hai, to `user` ke prefix wali har internal key is se
// shuru hoti hai.
fn escaped(prefixes: &[Vec<u8>]) -> Vec<Vec<u8>> {
    prefixes
        .iter()
        .map(|p| {
            let mut out = Vec::with_capacity(p.len());
            push_escaped(&mut out, p);
            out
        })
        .collect()
}

/// `(user_key, ts)` ki internal key.
pub fn encode_key(user_key: &[u8], ts: Ts) -> Vec<u8> {
    let mut out = Vec::with_capacity(user_key.len() + 2 + TS_LEN);
    push_escaped(&mut out, user_key);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(u64::MAX - ts.0).to_be_bytes());
    out
}

// `user_key` ke saare versions se pehle aane wali sabse chhoti internal key (ts = u64::MAX par). Sirf tests mein.
#[cfg(test)]
fn first_version(user_key: &[u8]) -> Vec<u8> {
    encode_key(user_key, Ts(u64::MAX))
}

// `user_key` ke saare versions ke baad, par agli user key se pehle ki internal key.
// `0x00 0x01` > har version ke `0x00 0x00`, aur < kisi bhi bade user key ke escaped roop.
fn after_versions(user_key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(user_key.len() + 2);
    push_escaped(&mut out, user_key);
    out.extend_from_slice(&[0, 1]);
    out
}

// Range ki start/end ke liye: `user_key` ke versions se pehle (inclusive start) / ya us key se pehle (exclusive end).
fn range_bound(user_key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(user_key.len() + 2);
    push_escaped(&mut out, user_key);
    out.extend_from_slice(&[0, 0]);
    out
}

/// Internal key ko `(user_key, ts)` mein todta hai. Format galat ho to `Corruption`.
pub fn decode_key(internal: &[u8]) -> Result<(Vec<u8>, Ts)> {
    let bad = || StorageError::Corruption("mvcc internal key ka format galat hai".into());
    if internal.len() < TS_LEN + 2 {
        return Err(bad());
    }
    let (body, ts_bytes) = internal.split_at(internal.len() - TS_LEN);
    let Some(escaped) = body.strip_suffix(&[0, 0]) else {
        return Err(bad());
    };
    // Har 0x00 ke saath ek escape byte hai: theek utni jagah, taaki `Bytes` banate waqt dobara allocation na ho.
    let zeros = escaped.iter().filter(|&&b| b == 0).count();
    let mut user = Vec::with_capacity(escaped.len().saturating_sub(zeros));
    let mut i = 0;
    while i < escaped.len() {
        user.push(escaped[i]);
        if escaped[i] == 0 {
            // Escaped 0x00 ke baad hamesha 0xFF aata hai.
            if escaped.get(i + 1) != Some(&0xFF) {
                return Err(bad());
            }
            i += 1;
        }
        i += 1;
    }
    let mut raw = [0u8; TS_LEN];
    raw.copy_from_slice(ts_bytes);
    Ok((user, Ts(u64::MAX - u64::from_be_bytes(raw))))
}

fn encode_put(value: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(value.len() + 1);
    out.push(TAG_PUT);
    out.extend_from_slice(value);
    Bytes::from(out)
}

// `expire_at` 0 ho to aam Put (purana format hi), warna TTL version.
fn encode_put_expiring(value: &[u8], expire_at: u64) -> Bytes {
    if expire_at == 0 {
        return encode_put(value);
    }
    let mut out = Vec::with_capacity(value.len() + TTL_HEADER);
    out.extend_from_slice(&[TAG_TTL, TTL_FORMAT]);
    out.extend_from_slice(&expire_at.to_le_bytes());
    out.extend_from_slice(value);
    Bytes::from(out)
}

// TTL version ka `expire_at`; baaki kisi bhi value ke liye 0.
fn expire_of(stored: &[u8]) -> u64 {
    match stored {
        [TAG_TTL, TTL_FORMAT, rest @ ..] if rest.len() >= 8 => {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(&rest[..8]);
            u64::from_le_bytes(raw)
        }
        _ => 0,
    }
}

// Value ko `Some((value, expire_at))` (Put) ya `None` (Delete) mein kholo. Expiry yahan **nahi** dekhte.
pub(crate) fn decode_value(stored: &Bytes) -> Result<Option<(Value, u64)>> {
    match stored.first() {
        Some(&TAG_PUT) => Ok(Some((stored.slice(1..), 0))),
        Some(&TAG_TTL) if stored.len() >= TTL_HEADER && stored[1] == TTL_FORMAT => {
            Ok(Some((stored.slice(TTL_HEADER..), expire_of(stored))))
        }
        Some(&TAG_DELETE) if stored.len() == 1 => Ok(None),
        _ => Err(StorageError::Corruption(
            "mvcc value ka tag galat hai".into(),
        )),
    }
}

// Operands ko merge version ki stored value mein.
fn encode_merge(operands: &[Bytes]) -> Result<Bytes> {
    let too_big = |_| StorageError::Corruption("merge operand bahut bada".into());
    let mut out = vec![TAG_MERGE, MERGE_FORMAT];
    out.extend_from_slice(
        &u32::try_from(operands.len())
            .map_err(too_big)?
            .to_le_bytes(),
    );
    for op in operands {
        out.extend_from_slice(&u32::try_from(op.len()).map_err(too_big)?.to_le_bytes());
        out.extend_from_slice(op);
    }
    Ok(Bytes::from(out))
}

// Merge version ki stored value se operands (likhe hue order mein).
fn decode_merge(stored: &Bytes) -> Result<Vec<Bytes>> {
    let bad = || StorageError::Corruption("merge version ka format galat".into());
    // Byte 0 tag hai (caller dekh chuka); byte 1 format version.
    if stored.get(1) != Some(&MERGE_FORMAT) {
        return Err(bad());
    }
    let mut r = crate::codec::Reader::new(&stored[2..]);
    let count = r.u32()?;
    let mut out = Vec::new();
    for _ in 0..count {
        out.push(r.bytes()?);
    }
    if !r.is_done() {
        return Err(bad());
    }
    Ok(out)
}

// `versions` = merge versions ke operands, **naye pehle** (scan ka order). `base` par purane se naye lagao.
fn fold(merger: &Merger, base: Value, versions: &[Vec<Bytes>]) -> Result<Value> {
    let op = merger.get().ok_or_else(|| {
        StorageError::Corruption("merge version mila par MergeOperator set nahi".into())
    })?;
    let mut value = base;
    // Sabse purana version pehle; ek version ke andar likhne ka order.
    for operand in versions.iter().rev().flatten() {
        value = Bytes::from(op.apply(&value, operand)?);
    }
    Ok(value)
}

// Ek key ki `ts` par dikhti chain: merge versions (naye pehle) aur unke neeche ka base.
struct Chain {
    merges: Vec<Vec<Bytes>>,
    // (value, expire_at): expiry ka faisla caller ka.
    base: Option<(Value, u64)>,
}

/// `Db` ke upar multi-version layer.
pub struct MvccDb {
    db: Db,
    // GC watermark: is ts se purane, ab kisi ko na dikhne wale versions compaction hata sakti hai.
    // 0 (default) = kuch nahi hatta. Transaction layer ise chalte transactions ke hisaab se badhati hai.
    watermark: Arc<AtomicU64>,
    // Merge operator (compaction filter ke saath shared; baad mein register hota hai).
    merger: Merger,
    // TTL ka waqt (compaction filter ke saath shared).
    expiry: Arc<Expiry>,
}

impl std::fmt::Debug for MvccDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MvccDb").finish_non_exhaustive()
    }
}

impl MvccDb {
    /// Ek khule `Db` ko MVCC wrapper deta hai. Us `Db` mein sirf MVCC keys honi chahiye.
    pub fn new(db: Db) -> Self {
        let watermark = Arc::new(AtomicU64::new(0));
        let merger: Merger = Arc::default();
        let expiry = Arc::new(Expiry {
            clock: RwLock::new(wall_clock()),
            pins: Mutex::default(),
            ceiling: AtomicU64::new(u64::MAX),
        });
        // Compaction ko MVCC ka niyam sikhao.
        db.set_compaction_filter(Arc::new(MvccGc {
            watermark: Arc::clone(&watermark),
            merger: Arc::clone(&merger),
            expiry: Arc::clone(&expiry),
        }));
        Self {
            db,
            watermark,
            merger,
            expiry,
        }
    }

    /// TTL ki ghadi badlo (tests: nakli ghadi).
    pub fn set_clock(&self, clock: ExpiryClock) {
        *self
            .expiry
            .clock
            .write()
            .unwrap_or_else(PoisonError::into_inner) = clock;
    }

    /// TTL ki ghadi ka abhi (unix seconds).
    pub fn now(&self) -> u64 {
        self.expiry.now()
    }

    /// Ek transaction ka "abhi" pakdo (`None` = ghadi se). Jab tak [`MvccDb::unpin_time`] na ho, compaction is waqt par
    /// zinda data nahi hataati.
    pub fn pin_time(&self, at: Option<u64>) -> u64 {
        let mut pins = self
            .expiry
            .pins
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Ghadi lock ke andar: horizon() bhi isi lock mein padhta hai.
        let now = at.unwrap_or_else(|| self.expiry.now());
        *pins.entry(now).or_insert(0) += 1;
        now
    }

    /// [`MvccDb::pin_time`] wala waqt chhodo.
    pub fn unpin_time(&self, at: u64) {
        let mut pins = self
            .expiry
            .pins
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = pins.get_mut(&at) {
            *count -= 1;
            if *count == 0 {
                pins.remove(&at);
            }
        }
    }

    /// Compaction is waqt se aage ka expired data na hataaye. Raft node yahan aakhri apply hui entry ka waqt rakhta hai:
    /// peeche chal rahe node ko aage aane wali entry ke liye data chahiye ho sakta hai.
    pub fn set_expiry_ceiling(&self, at: u64) {
        self.expiry.ceiling.store(at, Ordering::SeqCst);
    }

    /// Abhi ki expiry seema (`set_expiry_ceiling`); monitoring/tests.
    pub fn expiry_ceiling(&self) -> u64 {
        self.expiry.ceiling.load(Ordering::SeqCst)
    }

    /// Merge operator register karo (ek hi baar asar; dobara bulana chup-chaap ignore). Jab tak na ho, merge versions
    /// padhe nahi ja sakte aur compaction unhe fold nahi karti.
    pub fn set_merge_operator(&self, operator: Arc<dyn MergeOperator>) {
        let _ = self.merger.set(operator);
    }

    /// `base` par `operands` (likhne ke order mein) lagao: transaction ke apne pending merges padhne ke liye.
    pub fn apply_merge(&self, base: Value, operands: &[Bytes]) -> Result<Value> {
        fold(&self.merger, base, std::slice::from_ref(&operands.to_vec()))
    }

    // `ts <= read_ts` wale versions naye se purane: merge jama karo, pehle Put/Delete par ruko.
    fn chain(&self, key: &[u8], read_ts: Ts) -> Result<Chain> {
        // Scan lazy hai: sirf utne versions padhe jaate hain jitne chahiye. Range is key ke versions tak seemit.
        let start = encode_key(key, read_ts);
        let end = after_versions(key);
        let mut merges = Vec::new();
        for item in self.db.scan(&start, &end)? {
            let stored = item?.1;
            if stored.first() == Some(&TAG_MERGE) {
                merges.push(decode_merge(&stored)?);
                continue;
            }
            // Apni copy: `stored` poore SSTable block ka slice ho sakta hai, aur point read ki value lambe samay (jaise lock ke
            // saath) rakhi jaaye to chhoti si value poora block RAM mein roke rakhti.
            return Ok(Chain {
                merges,
                base: decode_value(&Bytes::copy_from_slice(&stored))?,
            });
        }
        Ok(Chain { merges, base: None })
    }

    /// `batch` aur `merges` (key, operands) ek hi `commit_ts` par, ek atomic record mein, fsync ka intezaar kiye bina.
    ///
    /// **Zimmedari caller ki:** `commit_ts` se chhote saare commits pehle hi append ho chuke hon (warna materialize
    /// hote waqt koi operand chhoot sakta hai, aur compaction base ke bina fold kar sakti hai).
    pub fn write_merge_batch_deferred(
        &self,
        batch: WriteBatch,
        merges: &[(Bytes, Vec<Bytes>)],
        commit_ts: Ts,
        durability: Durability,
    ) -> Result<u64> {
        self.write_commit_deferred(batch, &HashMap::new(), merges, commit_ts, durability)
    }

    /// `write_merge_batch_deferred`, TTL ke saath: `expiries` = put wali key -> `expire_at` (unix seconds).
    pub fn write_commit_deferred(
        &self,
        batch: WriteBatch,
        expiries: &HashMap<Bytes, u64>,
        merges: &[(Bytes, Vec<Bytes>)],
        commit_ts: Ts,
        durability: Durability,
    ) -> Result<u64> {
        let mut lap = crate::timers::Lap::start();
        let mut out = versioned(&batch, expiries, commit_ts);
        for (key, operands) in merges {
            let chain = self.chain(key, Ts(commit_ts.0.saturating_sub(1)))?;
            // Base hi nahi (row delete ho chuki): merge ka koi asar nahi, kuch likhne ki zaroorat nahi.
            // Expiry yahan nahi dekhte (ghadi par tika faisla write mein nahi): base ki expiry naye Put par bani rehti hai.
            let Some((base, expire_at)) = chain.base else {
                continue;
            };
            let stored = if chain.merges.len() + 1 >= MAX_SUCCESSIVE_MERGES {
                // Chain lambi ho gayi: poori value likho taaki agle reads chhote rahein.
                let value = fold(&self.merger, base, &chain.merges)?;
                let value = self.apply_merge(value, operands)?;
                encode_put_expiring(&value, expire_at)
            } else {
                encode_merge(operands)?
            };
            out.put(Bytes::from(encode_key(key, commit_ts)), stored);
        }
        lap.hit(crate::timers::Spot::BuildBatch);
        if out.is_empty() {
            return Ok(0);
        }
        self.db.write_versions_deferred(out, durability)
    }

    /// GC watermark set karta hai: `ts <= watermark` par har key ka sirf sabse naya version (aur wo bhi
    /// delete ho to nahi) rakha jaata hai, compaction ke dauran.
    ///
    /// **Zimmedari caller ki:** `get_at` / `scan_at` jo `read_ts < watermark` par hon unka jawab adhoora ho sakta hai.
    /// `wisedb-txn` ise chalte transactions ke sabse purane `read_ts` par rakhta hai. Watermark peeche nahi jaana chahiye.
    pub fn set_gc_watermark(&self, watermark: Ts) {
        self.watermark.store(watermark.0, Ordering::SeqCst);
    }

    /// Abhi ka GC watermark.
    pub fn gc_watermark(&self) -> Ts {
        Ts(self.watermark.load(Ordering::SeqCst))
    }

    /// `dir` mein `Db` kholkar wrap karta hai.
    pub fn open(dir: impl AsRef<std::path::Path>) -> Result<Self> {
        Ok(Self::new(Db::open(dir)?))
    }

    /// `open`, par WAL sync mode alag (`SyncMode::OsDecides` + haath se `Db::sync`: Raft state machine batch ke baad ek sync).
    pub fn open_with(dir: impl AsRef<std::path::Path>, sync_mode: crate::SyncMode) -> Result<Self> {
        Ok(Self::new(Db::open_with(dir, sync_mode)?))
    }

    /// [`Db::declare_family`], user keys ke prefixes ke saath (har version usi family mein jaata hai).
    pub fn declare_family(
        &self,
        prefixes: &[Vec<u8>],
        strategy: CompactionStrategy,
    ) -> Result<Option<u32>> {
        self.db.declare_family(&escaped(prefixes), strategy)
    }

    /// [`Db::extend_family`], user keys ke prefixes ke saath.
    pub fn extend_family(&self, member: &[u8], prefixes: &[Vec<u8>]) -> Result<bool> {
        let mut key = Vec::new();
        push_escaped(&mut key, member);
        self.db.extend_family(&key, &escaped(prefixes))
    }

    /// Neeche ka `Db` (flush, compact, stats jaise kaam ke liye).
    pub fn inner(&self) -> &Db {
        &self.db
    }

    /// `write_batch_at` ka pipelined roop: fsync ka intezaar kiye bina ticket lautata hai (dekho
    /// [`Db::write_batch_deferred`]).
    pub fn write_batch_at_deferred(&self, batch: WriteBatch, commit_ts: Ts) -> Result<u64> {
        self.write_batch_at_deferred_with(batch, commit_ts, Durability::Strict)
    }

    /// `write_batch_at_deferred`, durability level ke saath (dekho [`Db::write_batch_deferred_with`]).
    pub fn write_batch_at_deferred_with(
        &self,
        batch: WriteBatch,
        commit_ts: Ts,
        durability: Durability,
    ) -> Result<u64> {
        // Khaali batch: koi version nahi banta.
        if batch.is_empty() {
            return Ok(0);
        }
        self.db
            .write_versions_deferred(versioned(&batch, &HashMap::new(), commit_ts), durability)
    }

    /// `key` ki `read_ts` par dikhti value aur uski `expire_at` (0 = kabhi nahi), jab "abhi" `now` ho.
    pub fn get_at_time(&self, key: &[u8], read_ts: Ts, now: u64) -> Result<Option<(Value, u64)>> {
        // `ts <= read_ts` wala sabse naya version; wo merge ho to neeche base tak jaakar fold.
        let chain = self.chain(key, read_ts)?;
        match chain.base {
            // Expired base = row hai hi nahi (merges bhi bekaar; purana version wapas nahi).
            Some((_, expire_at)) if expired(expire_at, now) => Ok(None),
            Some((base, expire_at)) if !chain.merges.is_empty() => {
                Ok(Some((fold(&self.merger, base, &chain.merges)?, expire_at)))
            }
            // Merge nahi tha, ya base nahi (tab merge bekaar).
            base => Ok(base),
        }
    }

    /// [`MvccEngine::scan_at`], par TTL `now` par dekha jaata hai.
    pub fn scan_at_time(
        &self,
        start: &[u8],
        end: &[u8],
        read_ts: Ts,
        now: u64,
    ) -> Result<ScanIter<'_>> {
        self.visible(start, end, read_ts, now, true)
    }

    /// [`MvccDb::scan_at_time`], par keys ki jagah khaali `Bytes`: jise sirf values chahiye wo key banane ka kharcha na de.
    pub fn scan_values_at_time(
        &self,
        start: &[u8],
        end: &[u8],
        read_ts: Ts,
        now: u64,
    ) -> Result<ScanIter<'_>> {
        self.visible(start, end, read_ts, now, false)
    }

    fn visible(
        &self,
        start: &[u8],
        end: &[u8],
        read_ts: Ts,
        now: u64,
        keys: bool,
    ) -> Result<ScanIter<'_>> {
        let inner = self.db.scan(&range_bound(start), &range_bound(end))?;
        Ok(Box::new(VisibleScan {
            keys,
            inner,
            read_ts,
            now,
            skipped: 0,
            metrics: self.db.metrics_handle(),
            resolved: None,
            merger: Arc::clone(&self.merger),
            merging: None,
        }))
    }
}

// Har op ek version ban jaata hai (key + ts); saare ek Db batch mein, to WAL ka ek record: atomic.
fn versioned(batch: &WriteBatch, expiries: &HashMap<Bytes, u64>, commit_ts: Ts) -> WriteBatch {
    let mut out = WriteBatch::new();
    for op in batch.iter() {
        match op {
            BatchOp::Put { key, value } => {
                let expire_at = expiries.get(key).copied().unwrap_or(0);
                out.put(
                    Bytes::from(encode_key(key, commit_ts)),
                    encode_put_expiring(value, expire_at),
                );
            }
            BatchOp::Delete { key } => {
                out.put(
                    Bytes::from(encode_key(key, commit_ts)),
                    Bytes::from_static(&[TAG_DELETE]),
                );
            }
        }
    }
    out
}

impl MvccEngine for MvccDb {
    fn get_at(&self, key: &[u8], read_ts: Ts) -> Result<Option<Value>> {
        Ok(self
            .get_at_time(key, read_ts, self.now())?
            .map(|(value, _)| value))
    }

    fn scan_at(&self, start: &[u8], end: &[u8], read_ts: Ts) -> Result<ScanIter<'_>> {
        self.scan_at_time(start, end, read_ts, self.now())
    }

    fn write_batch_at(&self, batch: WriteBatch, commit_ts: Ts) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        self.db
            .write_batch(versioned(&batch, &HashMap::new(), commit_ts))
    }
}

// MVCC ka compaction niyam.
struct MvccGc {
    watermark: Arc<AtomicU64>,
    merger: Merger,
    expiry: Arc<Expiry>,
}

impl CompactionFilter for MvccGc {
    fn expand_range(&self, lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>) {
        // `lo` ki user key ke sabse naye version se `hi` ki user key ke sabse purane version ke baad tak.
        // Format samajh na aaye to range jaisi hai waisi (compaction galat nahi hoti, bas kam GC).
        let new_lo = match decode_key(lo) {
            Ok((user, _)) => encode_key(&user, Ts(u64::MAX)),
            Err(_) => lo.to_vec(),
        };
        let new_hi = match decode_key(hi) {
            Ok((user, _)) => after_versions(&user),
            Err(_) => hi.to_vec(),
        };
        (new_lo, new_hi)
    }

    fn begin(&self) -> Box<dyn CompactionSession> {
        // Watermark compaction shuru hone par ek baar padho: beech mein badhe to agli compaction mein dikhega.
        Box::new(GcSession {
            watermark: self.watermark.load(Ordering::SeqCst),
            current_key: None,
            resolved: false,
            merger: Arc::clone(&self.merger),
            pending: None,
            bottommost: true,
            horizon: self.expiry.horizon(),
            expired_dropped: 0,
        })
    }

    fn classify(&self, _key: &[u8], entry: &Entry) -> EntryClass {
        match entry {
            Entry::Delete => EntryClass::of(entry),
            // MVCC ka delete bhi ek `Put` hai: tag se pehchaano.
            Entry::Put(stored) => EntryClass {
                tombstone: matches!(stored.first(), Some(&TAG_DELETE)),
                expire_at: expire_of(stored),
            },
        }
    }

    fn expiry_horizon(&self) -> u64 {
        self.expiry.horizon()
    }
}

// Ek compaction ka MVCC niyam. Entries user key ke hisaab se aati hain, har key ke naye version pehle.
struct GcSession {
    watermark: u64,
    // Jis user key ke versions abhi aa rahe hain.
    current_key: Option<Vec<u8>>,
    // Is key ka "sabse naya version jo watermark par ya usse purana ho" mil chuka.
    resolved: bool,
    merger: Merger,
    // Wo version merge tha: base milne tak roka hua.
    pending: Option<PendingFold>,
    // Abhi wali user key ka data output level ke neeche ho hi nahi sakta (Day 47). Tabhi tombstone ya bina base ke
    // merge operand hataye ja sakte hain.
    bottommost: bool,
    // Is waqt tak expire hua data kisi reader ko nahi dikhega (compaction shuru hone par ek baar).
    horizon: u64,
    expired_dropped: u64,
}

// Watermark par/neeche ka merge jo abhi base dhoondh raha hai.
struct PendingFold {
    // Merge versions jaise aaye (naye pehle, kabhi khaali nahi). Folded value pehli ki internal key (ts) par likhi
    // jaati hai; base is compaction mein na mile aur neeche ho sakta ho to yahi waise hi wapas likhte hain.
    held: Vec<(Bytes, Entry)>,
    // Ye user key bottommost hai?
    bottommost: bool,
}

// Base mila hi nahi: sabse neeche hain to row hai hi nahi (operands bekaar); warna base neeche ho sakta hai, to
// operand **kabhi** mat hatao.
fn release(pending: &mut Option<PendingFold>, out: &mut Vec<(Bytes, Entry)>) {
    if let Some(p) = pending.take() {
        if !p.bottommost {
            out.extend(p.held);
        }
    }
}

// Ek held merge entry ke operands.
fn operands(entry: &Entry) -> Result<Vec<Bytes>> {
    match entry {
        Entry::Put(stored) => decode_merge(stored),
        // `held` mein sirf merge `Put` jaate hain.
        Entry::Delete => Ok(Vec::new()),
    }
}

impl CompactionSession for GcSession {
    fn process_leveled(
        &mut self,
        key: &[u8],
        entry: Entry,
        bottommost: bool,
        out: &mut Vec<(Bytes, Entry)>,
    ) -> Result<()> {
        // Ek user key ke saare versions ke liye jawab ek hi (expand_range poori key deta hai).
        self.bottommost = bottommost;
        self.process(key, entry, out)
    }

    fn process(&mut self, key: &[u8], entry: Entry, out: &mut Vec<(Bytes, Entry)>) -> Result<()> {
        // Expired TTL value = usi ts ka delete. Har reader ke liye dono ek jaise hain, to watermark ka intezaar nahi;
        // neeche ka purana version hataane / tombstone rakhne ka faisla aam tombstone wale niyam karte hain.
        let entry = match entry {
            Entry::Put(stored) if expired(expire_of(&stored), self.horizon) => {
                self.expired_dropped += 1;
                Entry::Put(Bytes::from_static(&[TAG_DELETE]))
            }
            other => other,
        };
        let (user, ts) = decode_key(key)?;
        let same = self.current_key.as_deref() == Some(&user[..]);
        if !same {
            // Pichhli key ka base is compaction mein mila hi nahi.
            release(&mut self.pending, out);
        }
        let stored = match &entry {
            Entry::Put(stored) => Some(stored),
            Entry::Delete => None,
        };
        let is_merge = stored.is_some_and(|s| s.first() == Some(&TAG_MERGE));
        // Roka hua fold: is purane version se base ya aur operands.
        if let Some(mut pending) = self.pending.take() {
            if is_merge {
                pending
                    .held
                    .push((Bytes::copy_from_slice(key), entry.clone()));
                self.pending = Some(pending);
                return Ok(());
            }
            match stored.map(decode_value).transpose()?.flatten() {
                Some((base, expire_at)) => {
                    let merges = pending
                        .held
                        .iter()
                        .map(|(_, e)| operands(e))
                        .collect::<Result<Vec<_>>>()?;
                    let value = fold(&self.merger, base, &merges)?;
                    if let Some((newest, _)) = pending.held.into_iter().next() {
                        // Fold ke baad bhi row usi waqt expire ho.
                        out.push((newest, Entry::Put(encode_put_expiring(&value, expire_at))));
                    }
                }
                // Base tombstone: operands ka koi asar nahi. Par neeche purani value ho sakti hai to tombstone rahe.
                None if !pending.bottommost => {
                    out.push((Bytes::copy_from_slice(key), entry));
                }
                None => {}
            }
            return Ok(());
        }
        // Watermark par/neeche ka pehla (visible) version merge hai aur operator hai: use roko.
        if is_merge && ts.0 <= self.watermark && !(same && self.resolved) {
            if self.merger.get().is_some() {
                self.current_key = Some(user);
                self.resolved = true;
                self.pending = Some(PendingFold {
                    held: vec![(Bytes::copy_from_slice(key), entry)],
                    bottommost: self.bottommost,
                });
            } else {
                // Operator nahi: fold nahi kar sakte, to is key ka kuch mat hatao (base tak sab chahiye).
                self.current_key = Some(user);
                self.resolved = false;
                out.push((Bytes::copy_from_slice(key), entry));
            }
            return Ok(());
        }
        if self.keep(key, &entry)? {
            out.push((Bytes::copy_from_slice(key), entry));
        }
        Ok(())
    }

    fn expired_dropped(&self) -> u64 {
        self.expired_dropped
    }

    fn finish(&mut self, out: &mut Vec<(Bytes, Entry)>) -> Result<()> {
        // Aakhri key ka base is compaction mein nahi mila.
        release(&mut self.pending, out);
        Ok(())
    }

    fn keep(&mut self, key: &[u8], entry: &Entry) -> Result<bool> {
        let (user, ts) = decode_key(key)?;
        if self.current_key.as_deref() != Some(&user[..]) {
            self.current_key = Some(user);
            self.resolved = false;
        }
        // Watermark ke upar ke versions: koi chalta reader inhe dekh sakta hai, sab rakho.
        if ts.0 > self.watermark {
            return Ok(true);
        }
        // Watermark par ya neeche: pehla (sabse naya) woh version hai jo har reader (read_ts >= watermark)
        // ko is key ke liye dikhta hai. Usse purane sab bekaar.
        if self.resolved {
            return Ok(false);
        }
        self.resolved = true;
        // Wo sabse naya version tombstone ho to key is point par "nahi hai": use bhi hata do, par **tabhi** jab neeche
        // ki levels mein is key ka koi purana version na ho sake (isi level/output ke versions `expand_range` ne saath
        // laaye aur abhi hat jaayenge).
        let tombstone = match entry {
            Entry::Put(stored) => matches!(stored.first(), Some(&TAG_DELETE)),
            Entry::Delete => true,
        };
        Ok(!tombstone || !self.bottommost)
    }
}

// Internal keys ke stream (user key ke baad naye version pehle) se wo version chunta hai jo `read_ts` par dikhta tha.
struct VisibleScan<'a> {
    inner: ScanIter<'a>,
    // User key banani hai? (nahi to item mein khaali key.)
    keys: bool,
    read_ts: Ts,
    // TTL ke liye "abhi".
    now: u64,
    // Is scan ne kitni deleted / expired keys laanghi.
    skipped: u64,
    metrics: Arc<Metrics>,
    // Jis user key ka visible version mil chuka (value ho ya tombstone), uske baaki versions skip.
    // Key yahan escaped roop mein hai (internal key ka ts se pehle ka hissa).
    resolved: Option<Bytes>,
    merger: Merger,
    // Visible version merge tha: is user key ka base abhi dhoondh rahe hain (operands naye pehle).
    merging: Option<(Bytes, Vec<Vec<Bytes>>)>,
}

impl Drop for VisibleScan<'_> {
    // Scan khatam (ya beech mein chhoda): laanghi gayi keys histogram mein, bahut zyada hon to warning.
    fn drop(&mut self) {
        self.metrics.record_scan_skips(self.skipped);
        if self.skipped > TOMBSTONE_WARN {
            tracing::warn!(
                skipped = self.skipped,
                "scan ne bahut saare tombstones / expired keys laanghe"
            );
        }
    }
}

impl VisibleScan<'_> {
    // Agli dikhti hui value, ya `None` = scan khatam.
    fn advance(&mut self) -> Result<Option<(Bytes, Value)>> {
        for item in self.inner.by_ref() {
            let (mut raw, stored) = item?;
            // `raw` = escaped user key + `00 00`, uske baad ts. Same user key <=> same `raw`, to tulna bina unescape ke.
            let at = raw
                .len()
                .checked_sub(TS_LEN)
                .filter(|&at| raw[..at].ends_with(&[0, 0]))
                .ok_or_else(|| {
                    StorageError::Corruption("mvcc internal key ka format galat hai".into())
                })?;
            // Is key ka jawab pehle hi tay ho chuka.
            if self.resolved.as_deref() == Some(&raw[..at]) {
                continue;
            }
            let (user, ts) = if self.keys {
                let (user, ts) = decode_key(&raw)?;
                (Bytes::from(user), ts)
            } else {
                let mut ts = [0u8; TS_LEN];
                ts.copy_from_slice(&raw[at..]);
                (Bytes::new(), Ts(u64::MAX - u64::from_be_bytes(ts)))
            };
            // `read_ts` ke baad ka version: abhi dikhna nahi chahiye, aage purane versions dekho.
            if ts > self.read_ts {
                continue;
            }
            raw.truncate(at);
            // Pichhli key merge karte-karte khatam ho gayi (base nahi mila): use bhool jao.
            if self.merging.as_ref().is_some_and(|(key, _)| *key != raw) {
                self.merging = None;
            }
            if stored.first() == Some(&TAG_MERGE) {
                let operands = decode_merge(&stored)?;
                self.merging
                    .get_or_insert_with(|| (raw, Vec::new()))
                    .1
                    .push(operands);
                continue;
            }
            self.resolved = Some(raw);
            let merges = self.merging.take();
            // Expired = delete jaisa.
            match decode_value(&stored)?.filter(|&(_, at)| !expired(at, self.now)) {
                Some((base, _)) => {
                    let value = match merges {
                        Some((_, merges)) => fold(&self.merger, base, &merges)?,
                        None => base,
                    };
                    return Ok(Some((user, value)));
                }
                // Tombstone / expired: ye key is ts par "nahi hai".
                None => self.skipped += 1,
            }
        }
        Ok(None)
    }
}

impl Iterator for VisibleScan<'_> {
    type Item = Result<(Bytes, Value)>;

    fn next(&mut self) -> Option<Self::Item> {
        self.advance().transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::DbOptions;
    use crate::sstable::SsTableOptions;
    use crate::wal::SyncMode;
    use proptest::prelude::*;
    use std::collections::BTreeMap;
    use tempfile::{tempdir, TempDir};

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    fn opts() -> DbOptions {
        DbOptions {
            memtable_size_limit: 512,
            sync_mode: SyncMode::OsDecides,
            sstable: SsTableOptions {
                block_size: 256,
                bloom_bits_per_key: 10,
            },
            l0_compaction_trigger: 2,
            target_file_size: 2048,
            ..DbOptions::default()
        }
    }

    fn open(dir: &TempDir) -> MvccDb {
        MvccDb::new(Db::open_with_options(dir.path(), opts()).unwrap())
    }

    fn put_at(db: &MvccDb, key: &str, value: &str, ts: u64) {
        let mut batch = WriteBatch::new();
        batch.put(b(key), b(value));
        db.write_batch_at(batch, Ts(ts)).unwrap();
    }

    fn delete_at(db: &MvccDb, key: &str, ts: u64) {
        let mut batch = WriteBatch::new();
        batch.delete(b(key));
        db.write_batch_at(batch, Ts(ts)).unwrap();
    }

    fn get(db: &MvccDb, key: &str, ts: u64) -> Option<Bytes> {
        db.get_at(key.as_bytes(), Ts(ts)).unwrap()
    }

    fn scan(db: &MvccDb, start: &str, end: &str, ts: u64) -> Vec<(String, String)> {
        db.scan_at(start.as_bytes(), end.as_bytes(), Ts(ts))
            .unwrap()
            .map(|r| {
                let (k, v) = r.unwrap();
                (
                    String::from_utf8(k.to_vec()).unwrap(),
                    String::from_utf8(v.to_vec()).unwrap(),
                )
            })
            .collect()
    }

    // Plan ka checkpoint: ts=5 aur ts=10 par likho; ts=7 purani, ts=12 nayi.
    #[test]
    fn get_at_sees_the_version_as_of_read_ts() {
        let dir = tempdir().unwrap();
        let db = open(&dir);
        put_at(&db, "k", "old", 5);
        put_at(&db, "k", "new", 10);
        assert_eq!(get(&db, "k", 4), None, "ts=5 se pehle kuch nahi tha");
        assert_eq!(get(&db, "k", 5), Some(b("old")));
        assert_eq!(get(&db, "k", 7), Some(b("old")));
        assert_eq!(get(&db, "k", 10), Some(b("new")));
        assert_eq!(get(&db, "k", 12), Some(b("new")));
        assert_eq!(get(&db, "k", u64::MAX), Some(b("new")));
        assert_eq!(get(&db, "other", 12), None);
    }

    // Delete ek version hai: delete ke baad None, par delete se pehle ke ts par purani value.
    #[test]
    fn delete_is_a_version() {
        let dir = tempdir().unwrap();
        let db = open(&dir);
        put_at(&db, "k", "v1", 1);
        delete_at(&db, "k", 5);
        put_at(&db, "k", "v2", 9);
        assert_eq!(get(&db, "k", 3), Some(b("v1")));
        assert_eq!(get(&db, "k", 5), None);
        assert_eq!(get(&db, "k", 8), None);
        assert_eq!(get(&db, "k", 9), Some(b("v2")));
    }

    // Padosi keys (prefix, 0x00 wali) ke versions ek dusre mein na ghuse.
    #[test]
    fn neighbouring_keys_do_not_leak_into_each_other() {
        let dir = tempdir().unwrap();
        let db = open(&dir);
        let mut batch = WriteBatch::new();
        batch.put(Bytes::from_static(b"a"), b("A"));
        batch.put(Bytes::from_static(b"a\0"), b("A0"));
        batch.put(Bytes::from_static(b"a\0\0"), b("A00"));
        batch.put(Bytes::from_static(b"ab"), b("AB"));
        db.write_batch_at(batch, Ts(3)).unwrap();
        assert_eq!(db.get_at(b"a", Ts(3)).unwrap(), Some(b("A")));
        assert_eq!(db.get_at(b"a\0", Ts(3)).unwrap(), Some(b("A0")));
        assert_eq!(db.get_at(b"a\0\0", Ts(3)).unwrap(), Some(b("A00")));
        assert_eq!(db.get_at(b"ab", Ts(3)).unwrap(), Some(b("AB")));
        assert_eq!(db.get_at(b"", Ts(3)).unwrap(), None);
        // Scan [a, ab): "a", "a\0", "a\0\0" aani chahiye, "ab" nahi.
        let got: Vec<Vec<u8>> = db
            .scan_at(b"a", b"ab", Ts(3))
            .unwrap()
            .map(|r| r.unwrap().0.to_vec())
            .collect();
        assert_eq!(got, vec![b"a".to_vec(), b"a\0".to_vec(), b"a\0\0".to_vec()]);
    }

    // Bina base ka merge (aam raaste se likha hi nahi jaata, isliye seedhe): uske operands agli key par na chipkein.
    #[test]
    fn operands_without_a_base_do_not_leak_into_the_next_key() {
        struct Concat;
        impl MergeOperator for Concat {
            fn apply(&self, base: &[u8], operand: &[u8]) -> Result<Vec<u8>> {
                Ok([base, operand].concat())
            }
        }
        let dir = tempdir().unwrap();
        let db = open(&dir);
        db.set_merge_operator(Arc::new(Concat));
        put_at(&db, "b", "b", 1);
        put_at(&db, "c", "c", 1);
        for (key, operand) in [("a", "x"), ("c", "y")] {
            let stored = encode_merge(&[b(operand)]).unwrap();
            let key = Bytes::from(encode_key(key.as_bytes(), Ts(2)));
            db.inner().put(key, stored).unwrap();
        }
        let got: Vec<_> = db
            .scan_at(b"a", b"z", Ts(9))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(got, [(b("b"), b("b")), (b("c"), b("cy"))]);
        let values = db.scan_values_at_time(b"a", b"z", Ts(9), 0).unwrap();
        let values: Vec<_> = values.map(|r| r.unwrap().1).collect();
        assert_eq!(values, [b("b"), b("cy")]);
    }

    // Scan ek ts par ek key ka ek hi version dikhaye, aur deleted keys gayab.
    #[test]
    fn scan_at_shows_one_visible_version_per_key() {
        let dir = tempdir().unwrap();
        let db = open(&dir);
        put_at(&db, "a", "a1", 1);
        put_at(&db, "b", "b1", 1);
        put_at(&db, "c", "c1", 1);
        put_at(&db, "a", "a2", 5);
        delete_at(&db, "b", 6);
        put_at(&db, "d", "d1", 7);
        assert_eq!(
            scan(&db, "a", "z", 1),
            vec![
                ("a".into(), "a1".into()),
                ("b".into(), "b1".into()),
                ("c".into(), "c1".into())
            ]
        );
        assert_eq!(
            scan(&db, "a", "z", 5),
            vec![
                ("a".into(), "a2".into()),
                ("b".into(), "b1".into()),
                ("c".into(), "c1".into())
            ]
        );
        assert_eq!(
            scan(&db, "a", "z", 9),
            vec![
                ("a".into(), "a2".into()),
                ("c".into(), "c1".into()),
                ("d".into(), "d1".into())
            ]
        );
        // Bounds: [b, d).
        assert_eq!(scan(&db, "b", "d", 9), vec![("c".into(), "c1".into())]);
        assert!(scan(&db, "a", "z", 0).is_empty());
    }

    // Ek batch ke saare ops ek ts par, ek saath dikhte hain.
    #[test]
    fn batch_is_visible_all_at_once() {
        let dir = tempdir().unwrap();
        let db = open(&dir);
        let mut batch = WriteBatch::new();
        batch.put(b("x"), b("1"));
        batch.put(b("y"), b("2"));
        batch.delete(b("z"));
        // Ek hi key do baar: aakhri op jeete.
        batch.put(b("x"), b("1b"));
        db.write_batch_at(batch, Ts(4)).unwrap();
        assert_eq!(get(&db, "x", 3), None);
        assert_eq!(get(&db, "x", 4), Some(b("1b")));
        assert_eq!(get(&db, "y", 4), Some(b("2")));
        // Khaali batch kuch nahi karta.
        db.write_batch_at(WriteBatch::new(), Ts(5)).unwrap();
    }

    // Versions flush, compaction aur reopen ke baad bhi.
    #[test]
    fn versions_survive_flush_compaction_and_reopen() {
        let dir = tempdir().unwrap();
        {
            let db = open(&dir);
            for ts in 1..=60u64 {
                put_at(&db, "k", &format!("v{ts}"), ts);
                put_at(&db, &format!("pad{ts:03}"), "p", ts);
            }
            db.inner().flush().unwrap();
            db.inner().compact().unwrap();
            assert_eq!(get(&db, "k", 30), Some(b("v30")));
        }
        let db = open(&dir);
        assert_eq!(get(&db, "k", 1), Some(b("v1")));
        assert_eq!(get(&db, "k", 30), Some(b("v30")));
        assert_eq!(get(&db, "k", 1000), Some(b("v60")));
        assert_eq!(scan(&db, "pad", "pae", 10).len(), 10);
    }

    // Kharab internal key / value saaf Corruption de.
    #[test]
    fn decode_rejects_malformed_input() {
        assert!(decode_key(b"").is_err());
        assert!(decode_key(&[0u8; 9]).is_err());
        // Terminator nahi.
        assert!(decode_key(b"abcdefghijkl").is_err());
        // 0x00 ke baad 0xFF ke bajay kuch aur.
        let mut bad = vec![b'a', 0, 7, 0, 0];
        bad.extend_from_slice(&[0u8; 8]);
        assert!(decode_key(&bad).is_err());
        assert!(decode_value(&Bytes::new()).is_err());
        assert!(decode_value(&Bytes::from_static(&[7, 1])).is_err());
        assert!(decode_value(&Bytes::from_static(&[0, 1])).is_err());
    }

    proptest! {
        // encode -> decode wapas wahi, har user key aur ts ke liye.
        #[test]
        fn key_roundtrip(key in proptest::collection::vec(any::<u8>(), 0..12), ts in any::<u64>()) {
            let enc = encode_key(&key, Ts(ts));
            prop_assert_eq!(decode_key(&enc).unwrap(), (key, Ts(ts)));
        }

        // Internal order: pehle user key (bytewise), phir ts bada = pehle.
        #[test]
        fn internal_order_is_user_key_then_newest_first(
            k1 in proptest::collection::vec(0u8..3, 0..5),
            k2 in proptest::collection::vec(0u8..3, 0..5),
            t1 in any::<u64>(),
            t2 in any::<u64>(),
        ) {
            let a = encode_key(&k1, Ts(t1));
            let c = encode_key(&k2, Ts(t2));
            let expected = k1.cmp(&k2).then(t2.cmp(&t1));
            prop_assert_eq!(a.cmp(&c), expected);
            // Bounds: first_version <= har version < after_versions.
            prop_assert!(first_version(&k1) <= a && a < after_versions(&k1));
            if k1 < k2 {
                prop_assert!(after_versions(&k1) <= first_version(&k2));
            }
        }
    }

    #[derive(Clone, Debug)]
    enum Op {
        Put(u8, u8),
        Delete(u8),
        Flush,
        Compact,
        Reopen,
    }

    fn op_strategy() -> impl Strategy<Value = Op> {
        prop_oneof![
            8 => (0u8..8, any::<u8>()).prop_map(|(k, v)| Op::Put(k, v)),
            3 => (0u8..8).prop_map(Op::Delete),
            1 => Just(Op::Flush),
            1 => Just(Op::Compact),
            1 => Just(Op::Reopen),
        ]
    }

    // Keys mein 0x00 bhi (key 0 = "\0"), taaki escaping test ho.
    fn user_key(k: u8) -> Vec<u8> {
        match k % 4 {
            0 => vec![0],
            1 => vec![0, 0, k],
            2 => vec![b'a', k],
            _ => vec![k],
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        // Model: har key ke (ts -> Option<value>). Har ts par get_at/scan_at model se milna chahiye.
        #[test]
        fn matches_versioned_model(ops in proptest::collection::vec(op_strategy(), 0..60)) {
            let dir = tempdir().unwrap();
            let mut db = Some(open(&dir));
            let mut model: BTreeMap<Vec<u8>, BTreeMap<u64, Option<Vec<u8>>>> = BTreeMap::new();
            let mut ts = 0u64;
            for op in ops {
                match op {
                    Op::Put(k, v) => {
                        ts += 2;
                        let key = user_key(k);
                        let mut batch = WriteBatch::new();
                        batch.put(Bytes::from(key.clone()), Bytes::from(vec![v]));
                        db.as_ref().unwrap().write_batch_at(batch, Ts(ts)).unwrap();
                        model.entry(key).or_default().insert(ts, Some(vec![v]));
                    }
                    Op::Delete(k) => {
                        ts += 2;
                        let key = user_key(k);
                        let mut batch = WriteBatch::new();
                        batch.delete(Bytes::from(key.clone()));
                        db.as_ref().unwrap().write_batch_at(batch, Ts(ts)).unwrap();
                        model.entry(key).or_default().insert(ts, None);
                    }
                    Op::Flush => db.as_ref().unwrap().inner().flush().unwrap(),
                    Op::Compact => db.as_ref().unwrap().inner().compact().unwrap(),
                    Op::Reopen => {
                        drop(db.take());
                        db = Some(open(&dir));
                    }
                }
            }
            let db = db.unwrap();
            // Har ts par (beech ke odd ts bhi) saari keys aur poora scan.
            for read_ts in 0..=ts + 1 {
                let mut expected: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
                for (key, versions) in &model {
                    let visible = versions.range(..=read_ts).next_back().and_then(|(_, v)| v.clone());
                    prop_assert_eq!(
                        db.get_at(key, Ts(read_ts)).unwrap().map(|v| v.to_vec()),
                        visible.clone()
                    );
                    if let Some(v) = visible {
                        expected.push((key.clone(), v));
                    }
                }
                let got: Vec<(Vec<u8>, Vec<u8>)> = db
                    .scan_at(&[], &[0xFF, 0xFF], Ts(read_ts))
                    .unwrap()
                    .map(|r| {
                        let (k, v) = r.unwrap();
                        (k.to_vec(), v.to_vec())
                    })
                    .collect();
                // Sirf-values wala scan: wahi values, wahi kram, bas key khaali.
                let values: Vec<Vec<u8>> = db
                    .scan_values_at_time(&[], &[0xFF, 0xFF], Ts(read_ts), 0)
                    .unwrap()
                    .map(|r| {
                        let (k, v) = r.unwrap();
                        assert!(k.is_empty());
                        v.to_vec()
                    })
                    .collect();
                let want: Vec<_> = expected.iter().map(|(_, v)| v.clone()).collect();
                prop_assert_eq!(values, want);
                prop_assert_eq!(got, expected);
            }
        }
    }
}
