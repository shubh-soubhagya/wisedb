//! Table statistics (Day 56) aur catalog cache: planner inse andaaza lagata hai ki kaun sa rasta sasta hai.
//!
//! - **`ANALYZE`** stats ko `01 "stat" table_id` key par likhta hai: `version (1B) + JSON`.
//! - **Auto-analyze**: table ke ~10% badalne par background thread stats dobara banata hai, par **sirf memory mein**
//!   (storage mein likhne se chal rahe DDL / Raft apply se write conflict ban sakta tha).
//! - Stats sirf **hint** hain: purane ya gayab hon to plan dheema ho sakta hai, nateeja galat nahi.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use wisedb_storage::{MvccEngine, Ts};
use wisedb_txn::Txn;

use crate::ann::{ModelDb, ModelTxn};
use crate::catalog::Catalog;
use crate::datum::Datum;
use crate::encoding::{decode_datum, decode_datum_desc, encode_datum};
use crate::error::{ModelError, Result};
use crate::keys::{catalog_key, inverted_prefix, prefix_end, stats_key, wide_prefix};
use crate::schema::{DataModel, TableSchema};
use crate::store::ModelStore;

// Stored stats ka format version.
const STATS_FORMAT_V1: u8 = 1;

// Histogram ke buckets (equi-depth).
const BUCKETS: usize = 64;

// Histogram / common values ke liye har column ka sample (reservoir).
const SAMPLE: usize = 30_000;

// Kitni sabse aam values alag se yaad rakhni hain.
const MAX_COMMON: usize = 64;

// Lambi value ke itne hi bytes: stats chhote rahein (sirf andaaza hai).
const MAX_VALUE_BYTES: usize = 128;

// Auto-analyze se pehle kam se kam itne badlav (chhoti table par baar-baar scan bekaar).
const DEFAULT_MIN_CHANGES: u64 = 1000;

/// Kisi value ka stats wala roop: order-preserving bytes (bytes ka order = value ka order), lambi ho to kaati hui.
pub fn stat_value(value: &Datum) -> Vec<u8> {
    let mut out = Vec::new();
    encode_datum(&mut out, value);
    out.truncate(MAX_VALUE_BYTES);
    out
}

/// Ek column ke stats. Saari values [`stat_value`] roop mein; `Null` alag gine jaate hain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColumnStats {
    /// Alag-alag non-null values (HyperLogLog ka andaaza).
    pub ndv: u64,
    /// `Null` wali rows.
    pub nulls: u64,
    /// Sabse chhoti non-null value.
    pub min: Vec<u8>,
    /// Sabse badi non-null value.
    pub max: Vec<u8>,
    /// Equi-depth histogram: har bucket ki upar wali seema.
    pub bounds: Vec<Vec<u8>>,
    /// Sabse aam values aur unki (andaazan) rows: skewed data ke liye.
    pub common: Vec<(Vec<u8>, u64)>,
}

impl ColumnStats {
    /// `column == value` wali rows ka hissa (0..=1). `rows` = table ki rows.
    pub fn eq_fraction(&self, value: &Datum, rows: u64) -> f64 {
        let total = rows.max(1) as f64;
        if *value == Datum::Null {
            return self.nulls as f64 / total;
        }
        let v = stat_value(value);
        // aam value: uski apni ginti
        if let Some((_, n)) = self.common.iter().find(|(c, _)| *c == v) {
            return *n as f64 / total;
        }
        // seema ke bahar: (stats purane ho sakte hain, isliye 0 nahi) lagbhag ek row
        if v < self.min || v > self.max {
            return 1.0 / total;
        }
        // baaki rows baaki alag values mein barabar bati hui
        let common: u64 = self.common.iter().map(|(_, n)| n).sum();
        let rest = rows.saturating_sub(self.nulls + common) as f64;
        let distinct = self.ndv.saturating_sub(self.common.len() as u64).max(1) as f64;
        (rest / distinct).max(1.0) / total
    }

    // `v` se pehle histogram ka kitna hissa hai (0..=1).
    fn position(&self, v: &[u8]) -> f64 {
        let below = self.bounds.iter().filter(|b| b.as_slice() < v).count();
        ((below as f64 + 0.5) / self.bounds.len().max(1) as f64).min(1.0)
    }

    /// `lower .. upper` range wali rows ka hissa (0..=1). `None` = us taraf seema nahi.
    pub fn range_fraction(&self, lower: Option<&Datum>, upper: Option<&Datum>, rows: u64) -> f64 {
        let total = rows.max(1) as f64;
        let lo = lower.map(stat_value);
        let hi = upper.map(stat_value);
        // range data ke bahar
        if lo.as_ref().is_some_and(|l| *l > self.max) || hi.as_ref().is_some_and(|h| *h < self.min)
        {
            return 1.0 / total;
        }
        let from = lo.map_or(0.0, |l| self.position(&l));
        let to = hi.map_or(1.0, |h| self.position(&h));
        let non_null = rows.saturating_sub(self.nulls) as f64 / total;
        // ek bucket se patli range histogram mein nahi dikhti: aadha bucket maano
        ((to - from).max(0.5 / BUCKETS as f64) * non_null).max(1.0 / total)
    }
}

/// Ek inverted index ke stats: kis term (path + value) ki kitni entries.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TermStats {
    /// Kul entries.
    pub entries: u64,
    /// Alag terms.
    pub terms: u64,
    /// Sabse aam terms (key prefix, entries).
    pub common: Vec<(Vec<u8>, u64)>,
}

impl TermStats {
    /// Is term prefix ki andaazan entries (= matching rows).
    pub fn matches(&self, prefix: &[u8]) -> f64 {
        if let Some((_, n)) = self.common.iter().find(|(c, _)| c == prefix) {
            return *n as f64;
        }
        let common: u64 = self.common.iter().map(|(_, n)| n).sum();
        let distinct = self.terms.saturating_sub(self.common.len() as u64).max(1);
        (self.entries.saturating_sub(common) as f64 / distinct as f64).max(1.0)
    }
}

/// Ek table / collection ke stats.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableStats {
    /// Jis snapshot par bane (do stats mein se naya chunne ke liye).
    pub analyzed_ts: u64,
    /// Rows / documents.
    pub rows: u64,
    /// Ek row ka average size (bytes).
    pub avg_row_bytes: f64,
    /// Indexed columns (primary key + secondary index + vector partition) ke stats, column number se.
    pub columns: BTreeMap<usize, ColumnStats>,
    /// Inverted indexes ke stats, index id se.
    #[serde(default)]
    pub inverted: BTreeMap<u32, TermStats>,
}

/// Stats ko stored bytes mein (version + JSON).
pub fn encode_stats(stats: &TableStats) -> Result<Vec<u8>> {
    let mut out = vec![STATS_FORMAT_V1];
    serde_json::to_writer(&mut out, stats)
        .map_err(|e| ModelError::Decode(format!("stats encode: {e}")))?;
    Ok(out)
}

/// Stored bytes se stats. Anjaana version ya kharab JSON par `Decode`.
pub fn decode_stats(bytes: &[u8]) -> Result<TableStats> {
    match bytes.split_first() {
        Some((&STATS_FORMAT_V1, json)) => serde_json::from_slice(json)
            .map_err(|e| ModelError::Decode(format!("stats decode: {e}"))),
        _ => Err(ModelError::Decode("anjaana stats format".into())),
    }
}

// HyperLogLog: 4096 registers (~1.6% galti), bina kitni bhi values yaad rakhe distinct ginti.
struct Hll(Vec<u8>);

impl Hll {
    const BITS: u32 = 12;

    fn new() -> Self {
        Self(vec![0; 1 << Self::BITS])
    }

    // FNV-1a + finalizer: har process / node par ek jaisa hash.
    fn hash(bytes: &[u8]) -> u64 {
        let mut h = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        h = (h ^ (h >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
        h = (h ^ (h >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        h ^ (h >> 33)
    }

    fn add(&mut self, bytes: &[u8]) {
        let h = Self::hash(bytes);
        // upar ke bits = register, baaki mein pehle 1 ki jagah
        let index = (h >> (64 - Self::BITS)) as usize;
        let rank = ((h << Self::BITS).leading_zeros() + 1).min(64 - Self::BITS + 1) as u8;
        if let Some(r) = self.0.get_mut(index) {
            *r = (*r).max(rank);
        }
    }

    fn estimate(&self) -> u64 {
        let m = self.0.len() as f64;
        let sum: f64 = self.0.iter().map(|&r| (-f64::from(r)).exp2()).sum();
        let raw = 0.7213 / (1.0 + 1.079 / m) * m * m / sum;
        let zeros = self.0.iter().filter(|&&r| r == 0).count() as f64;
        // chhoti ginti: linear counting zyada sahi
        let est = if raw <= 2.5 * m && zeros > 0.0 {
            m * (m / zeros).ln()
        } else {
            raw
        };
        est.round() as u64
    }
}

// Ek column ki jama ho rahi jaankari.
struct ColumnBuilder {
    hll: Hll,
    stats: ColumnStats,
    sample: Vec<Vec<u8>>,
    seen: u64,
    random: u64,
}

impl ColumnBuilder {
    fn new() -> Self {
        Self {
            hll: Hll::new(),
            stats: ColumnStats::default(),
            sample: Vec::new(),
            seen: 0,
            // fixed seed: har node par wahi sample
            random: 0x9E37_79B9_7F4A_7C15,
        }
    }

    fn add(&mut self, value: &Datum) {
        if *value == Datum::Null {
            self.stats.nulls += 1;
            return;
        }
        let v = stat_value(value);
        self.hll.add(&v);
        if self.seen == 0 || v < self.stats.min {
            self.stats.min.clone_from(&v);
        }
        if self.seen == 0 || v > self.stats.max {
            self.stats.max.clone_from(&v);
        }
        self.seen += 1;
        // reservoir sampling: har value ke sample mein hone ka barabar mauka
        if self.sample.len() < SAMPLE {
            self.sample.push(v);
            return;
        }
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        let slot = (self.random % self.seen) as usize;
        if let Some(s) = self.sample.get_mut(slot) {
            *s = v;
        }
    }

    fn finish(mut self) -> ColumnStats {
        self.sample.sort();
        let n = self.sample.len();
        self.stats.ndv = self.hll.estimate().min(self.seen);
        let buckets = BUCKETS.min(n);
        self.stats.bounds = (1..=buckets)
            .filter_map(|i| self.sample.get(i * n / buckets - 1).cloned())
            .collect();
        // sample mein har value kitni baar (sorted hai, to lagataar)
        let mut runs: Vec<(&Vec<u8>, u64)> = Vec::new();
        for v in &self.sample {
            match runs.last_mut() {
                Some((last, count)) if *last == v => *count += 1,
                _ => runs.push((v, 1)),
            }
        }
        // aam = ek baar se zyada aur ausat se upar; sample ki ginti ko poori table par phailao
        let average = n as f64 / runs.len().max(1) as f64;
        runs.retain(|(_, c)| *c > 1 && *c as f64 > average);
        runs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let scale = self.seen as f64 / n.max(1) as f64;
        self.stats.common = runs
            .into_iter()
            .take(MAX_COMMON)
            .map(|(v, c)| (v.clone(), (c as f64 * scale).round() as u64))
            .collect();
        self.stats
    }
}

// Index key mein `prefix ++ path ++ value` kahan khatam hota hai (uske baad pk).
fn term_len(key: &[u8], skip: usize) -> Result<usize> {
    let short = || ModelError::Decode("inverted key chhoti hai".into());
    let mut rest = key.get(skip..).ok_or_else(short)?;
    loop {
        let (&tag, tail) = rest.split_first().ok_or_else(short)?;
        rest = tail;
        match tag {
            // path khatam
            0 => break,
            // key segment: uske baad naam
            1 => {
                decode_datum(&mut rest)?;
            }
            // "koi bhi element"
            _ => {}
        }
    }
    decode_datum(&mut rest)?;
    Ok(key.len() - rest.len())
}

fn term_stats(txn: &Txn, index_id: u32) -> Result<TermStats> {
    let prefix = inverted_prefix(index_id);
    let end = prefix_end(&prefix)
        .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
    let mut out = TermStats::default();
    let mut current: Option<(Vec<u8>, u64)> = None;
    // sabse aam terms: list do guni hote hi chhaant do (memory bandhi)
    let close = |out: &mut TermStats, run: Option<(Vec<u8>, u64)>| {
        let Some(run) = run else { return };
        out.terms += 1;
        out.common.push(run);
        if out.common.len() >= MAX_COMMON * 2 {
            out.common.sort_by_key(|a| std::cmp::Reverse(a.1));
            out.common.truncate(MAX_COMMON);
        }
    };
    for item in txn.scan(&prefix, &end)? {
        let (key, _) = item?;
        let len = term_len(&key, prefix.len())?;
        let term = key.get(..len).unwrap_or_default();
        out.entries += 1;
        match current.as_mut() {
            Some((t, n)) if t == term => *n += 1,
            _ => {
                let done = current.replace((term.to_vec(), 1));
                close(&mut out, done);
            }
        }
    }
    close(&mut out, current);
    out.common.sort_by_key(|a| std::cmp::Reverse(a.1));
    out.common.truncate(MAX_COMMON);
    Ok(out)
}

// Wide-column: cells se rows ki ginti. Row ki pehchaan = partition + clustering (cell ka naam chhod kar).
fn wide_rows(txn: &Txn, schema: &TableSchema) -> Result<(u64, u64)> {
    let prefix = wide_prefix(schema.id);
    let end = prefix_end(&prefix)
        .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
    let (mut rows, mut bytes) = (0u64, 0u64);
    let mut last: Vec<u8> = Vec::new();
    for item in txn.scan(&prefix, &end)? {
        let (key, value) = item?;
        let mut rest = key.get(prefix.len()..).unwrap_or_default();
        for _ in &schema.partition_key {
            decode_datum(&mut rest)?;
        }
        for i in 0..schema.clustering_key.len() {
            if schema.clustering_desc.get(i).copied().unwrap_or(false) {
                decode_datum_desc(&mut rest)?;
            } else {
                decode_datum(&mut rest)?;
            }
        }
        let row = key.get(..key.len() - rest.len()).unwrap_or_default();
        if last != row {
            rows += 1;
            last = row.to_vec();
        }
        bytes += (key.len() + value.len()) as u64;
    }
    Ok((rows, bytes))
}

fn collect(txn: &Txn, schema: &TableSchema) -> Result<TableStats> {
    let mut stats = TableStats {
        analyzed_ts: txn.read_ts().0,
        ..TableStats::default()
    };
    let mut bytes = 0u64;
    match schema.model {
        DataModel::Relational => {
            let mut builders: BTreeMap<usize, ColumnBuilder> = schema
                .primary_key
                .iter()
                .copied()
                .chain(schema.indexes.iter().flat_map(|ix| ix.columns()))
                // vector index ka partition column (Day 63)
                .chain(schema.vector_cols.iter().filter_map(|v| v.partition()))
                .map(|c| (c, ColumnBuilder::new()))
                .collect();
            for item in ModelStore::scan_rows_iter(txn, schema, None)? {
                let (_, row) = item?;
                stats.rows += 1;
                bytes += Datum::row_mem_bytes(&row) as u64;
                for (&c, b) in &mut builders {
                    if let Some(v) = row.get(c) {
                        b.add(v);
                    }
                }
            }
            stats.columns = builders.into_iter().map(|(c, b)| (c, b.finish())).collect();
        }
        DataModel::Document => {
            for item in ModelStore::scan_docs_iter(txn, schema, None)? {
                let (_, (_, doc)) = item?;
                stats.rows += 1;
                bytes += doc.to_string().len() as u64;
            }
        }
        DataModel::WideColumn => (stats.rows, bytes) = wide_rows(txn, schema)?,
    }
    stats.avg_row_bytes = bytes as f64 / stats.rows.max(1) as f64;
    for ix in &schema.inverted {
        stats.inverted.insert(ix.id, term_stats(txn, ix.id)?);
    }
    Ok(stats)
}

// Poisoned lock: andar sirf cache / ginti hai, aadha likha bhi nuksaan nahi karta.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `ModelDb` ki catalog cache: decode hue schemas aur stats, badlav ki ginti, aur auto-analyze thread.
///
/// Schema / stats ki entry tabhi use hoti hai jab storage ke **bytes wahi** hon jinse wo bani thi: DDL / `ANALYZE` bytes
/// badalte hain, to cache apne aap bekaar; purana snapshot apne purane bytes hi dekhta hai.
#[derive(Debug)]
pub(crate) struct CatalogCache {
    schemas: Mutex<HashMap<String, (Bytes, TableSchema)>>,
    stored: Mutex<HashMap<u32, (Bytes, Arc<TableStats>)>>,
    // auto-analyze ke (sirf memory wale) stats
    auto: Mutex<HashMap<u32, Arc<TableStats>>>,
    // table -> (pichhle analyze ke baad badli rows, pata rows)
    changes: Mutex<HashMap<String, (u64, u64)>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    min_changes: AtomicU64,
}

impl Default for CatalogCache {
    fn default() -> Self {
        Self {
            schemas: Mutex::default(),
            stored: Mutex::default(),
            auto: Mutex::default(),
            changes: Mutex::default(),
            worker: Mutex::default(),
            min_changes: AtomicU64::new(DEFAULT_MIN_CHANGES),
        }
    }
}

impl CatalogCache {
    // Poora data badal gaya (Day 68): wo sab bhoolo jo storage ke bytes se nahi jaancha jaata (auto stats, ginti). Table id
    // wahi ho kar bhi table koi aur ho sakti hai.
    pub(crate) fn forget_data(&self) {
        lock(&self.auto).clear();
        lock(&self.changes).clear();
    }

    // `name` ka schema, `txn` ke snapshot se; JSON decode sirf bytes badalne par.
    pub(crate) fn schema(&self, txn: &Txn, name: &str) -> Result<Option<TableSchema>> {
        let Some(bytes) = txn.get(&catalog_key(name))? else {
            return Ok(None);
        };
        if let Some((cached, schema)) = lock(&self.schemas).get(name) {
            if *cached == bytes {
                return Ok(Some(schema.clone()));
            }
        }
        let schema = crate::catalog::decode_schema(&bytes)?;
        lock(&self.schemas).insert(name.to_string(), (bytes, schema.clone()));
        Ok(Some(schema))
    }
}

impl ModelDb {
    /// Table ke sabse taaze committed stats (`ANALYZE` wale ya auto wale). `None` = kabhi bane hi nahi, ya padh nahi
    /// sakte: planner tab niyam wale raste par chalta hai.
    pub fn table_stats(self: &Arc<Self>, schema: &TableSchema) -> Option<Arc<TableStats>> {
        // engine se seedha sabse naya version: user ki transaction ke read set mein stats key nahi aati (ANALYZE se
        // conflict na ho), aur har planning par ek nakli transaction txn metrics mein nahi ginti
        let bytes = self
            .manager()
            .engine()
            .get_at(&stats_key(schema.id), Ts(u64::MAX))
            .ok()
            .flatten();
        let cache = &self.catalog;
        let stored = bytes.and_then(|bytes| {
            if let Some((cached, stats)) = lock(&cache.stored).get(&schema.id) {
                if *cached == bytes {
                    return Some(Arc::clone(stats));
                }
            }
            let stats = Arc::new(decode_stats(&bytes).ok()?);
            lock(&cache.stored).insert(schema.id, (bytes, Arc::clone(&stats)));
            Some(stats)
        });
        let auto = lock(&cache.auto).get(&schema.id).cloned();
        match (stored, auto) {
            (Some(s), Some(a)) if a.analyzed_ts > s.analyzed_ts => Some(a),
            (stored, auto) => stored.or(auto),
        }
    }

    /// `table` mein `rows` rows badli (insert / modify / remove): auto-analyze ki ginti.
    pub fn note_changes(&self, table: &str, rows: usize) {
        let mut changes = lock(&self.catalog.changes);
        changes.entry(table.to_string()).or_default().0 += rows as u64;
    }

    /// Auto-analyze kam se kam kitne badlav par (default 1000; `u64::MAX` = band).
    pub fn set_auto_analyze_min(&self, changes: u64) {
        self.catalog.min_changes.store(changes, Ordering::Relaxed);
    }

    /// Kisi table ka 10% (aur kam se kam `set_auto_analyze_min` rows) badal chuka ho to background mein uske stats banao.
    /// Ek waqt mein ek hi thread; query path kabhi nahi rukta.
    pub fn maybe_auto_analyze(self: &Arc<Self>) {
        let min = self.catalog.min_changes.load(Ordering::Relaxed);
        let due = lock(&self.catalog.changes)
            .iter()
            .find(|(_, (changed, rows))| *changed >= min.max(rows / 10))
            .map(|(name, (changed, _))| (name.clone(), *changed));
        let Some((name, changed)) = due else {
            return;
        };
        let mut worker = lock(&self.catalog.worker);
        if worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return;
        }
        let db = Arc::clone(self);
        *worker = Some(std::thread::spawn(move || db.auto_analyze(&name, changed)));
    }

    // Background thread ka kaam. Fail ho to ginti phir bhi ghata do: har commit par wahi nakaam scan na chale.
    fn auto_analyze(self: Arc<Self>, name: &str, changed: u64) {
        let snapshot = self.begin();
        let found = self
            .catalog
            .schema(&snapshot.txn, name)
            .ok()
            .flatten()
            .and_then(|schema| Some((schema.id, collect(&snapshot.txn, &schema).ok()?)));
        let mut changes = lock(&self.catalog.changes);
        let Some((id, stats)) = found else {
            // table gayab / padhi nahi gayi
            changes.remove(name);
            return;
        };
        let entry = changes.entry(name.to_string()).or_default();
        *entry = (entry.0.saturating_sub(changed), stats.rows);
        lock(&self.catalog.auto).insert(id, Arc::new(stats));
    }

    /// Chal raha auto-analyze (agar hai) khatam hone tak ruko (tests / saaf band karne ke liye).
    pub fn wait_auto_analyze(&self) {
        let worker = lock(&self.catalog.worker).take();
        if let Some(w) = worker {
            // thread panic hua ho to bhi aage badho: stats sirf hint hain
            let _ = w.join();
        }
    }
}

impl ModelTxn {
    /// `ANALYZE`: table ko padhkar stats banao aur isi transaction mein likho.
    pub fn analyze(&mut self, schema: &TableSchema) -> Result<TableStats> {
        // poori table ka scan read set mein na aaye: warna har saath chalta writer is ANALYZE ko Conflict de deta
        self.txn.set_read_tracking(false);
        let stats = collect(&self.txn, schema);
        self.txn.set_read_tracking(true);
        let stats = stats?;
        // table isi dauraan drop na ho jaaye
        Catalog::get_table(&self.txn, &schema.name)?;
        self.txn
            .put(&stats_key(schema.id), &encode_stats(&stats)?)?;
        let mut changes = lock(&self.db.catalog.changes);
        changes.insert(schema.name.clone(), (0, stats.rows));
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hll_is_close_for_small_and_large_counts() {
        for n in [10u64, 1000, 100_000] {
            let mut h = Hll::new();
            for i in 0..n {
                // har value do baar: distinct ginti badalni nahi chahiye
                h.add(&stat_value(&Datum::Int(i as i64)));
                h.add(&stat_value(&Datum::Int(i as i64)));
            }
            let e = h.estimate() as f64;
            assert!((e - n as f64).abs() / (n as f64) < 0.05, "{n} -> {e}");
        }
    }

    #[test]
    fn column_stats_see_skew_and_ranges() {
        let mut b = ColumnBuilder::new();
        // 9000 rows 7 wali, 1000 alag-alag
        for i in 0..10_000i64 {
            b.add(&Datum::Int(if i < 9000 { 7 } else { i }));
        }
        let s = b.finish();
        let common = s.eq_fraction(&Datum::Int(7), 10_000);
        assert!((common - 0.9).abs() < 0.02, "{common}");
        let rare = s.eq_fraction(&Datum::Int(9500), 10_000);
        assert!(rare < 0.001, "{rare}");
        let high = s.range_fraction(Some(&Datum::Int(9000)), None, 10_000);
        assert!(high > 0.05 && high < 0.15, "{high}");
        assert!(s.range_fraction(Some(&Datum::Int(20_000)), None, 10_000) < 0.001);
    }

    #[test]
    fn stats_bytes_round_trip_and_unknown_version_is_rejected() {
        let stats = TableStats {
            rows: 5,
            ..TableStats::default()
        };
        let mut bytes = encode_stats(&stats).unwrap();
        assert_eq!(bytes[0], STATS_FORMAT_V1);
        assert_eq!(decode_stats(&bytes).unwrap(), stats);
        // v1 ke bytes (haath se likhe): aage ke versions mein bhi padhe jaane chahiye
        let old = b"\x01{\"analyzed_ts\":1,\"rows\":2,\"avg_row_bytes\":3.0,\"columns\":{}}";
        assert_eq!(decode_stats(old).unwrap().rows, 2);
        bytes[0] = 9;
        assert!(decode_stats(&bytes).is_err());
    }
}
