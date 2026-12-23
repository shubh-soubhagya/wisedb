//! Commit pipeline ke counters (bina kisi metrics library ke; `Relaxed`: sirf ginti).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use bytes::Bytes;

use crate::lock;

/// Sabse garam keys ki list ka size.
pub const TOP_KEYS: usize = 10;
// Count-min sketch: `ROWS` alag hash, har ek `WIDTH` counters. Andaaza asli ginti se kabhi kam nahi hota.
const ROWS: usize = 4;
const WIDTH: usize = 1024;

/// Conflicts ki tasveer (`TxnManager::conflict_stats`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConflictStats {
    /// (group, conflicts): group wo jo `set_conflict_grouper` ne diya (table id); `None` = kisi group ki nahi.
    pub by_group: Vec<(Option<u32>, u64)>,
    /// Sabse garam keys (key, andaazan conflicts), zyada pehle; adhiktam [`TOP_KEYS`].
    pub hot_keys: Vec<(Bytes, u64)>,
}

#[derive(Debug)]
struct HotState {
    // ROWS * WIDTH counters.
    sketch: Vec<u64>,
    top: Vec<(Bytes, u64)>,
    by_group: HashMap<Option<u32>, u64>,
}

impl Default for HotState {
    fn default() -> Self {
        Self {
            sketch: vec![0; ROWS * WIDTH],
            top: Vec::new(),
            by_group: HashMap::new(),
        }
    }
}

// Conflict wali key ko group mein daalne ka niyam.
type Grouper = fn(&[u8]) -> Option<u32>;

// Hot-key hisaab. Sirf conflict hone par lock hota hai, to aam commit par koi kharcha nahi.
#[derive(Debug, Default)]
pub(crate) struct Hot {
    state: Mutex<HotState>,
    grouper: OnceLock<Grouper>,
}

impl Hot {
    pub(crate) fn set_grouper(&self, grouper: Grouper) {
        let _ = self.grouper.set(grouper);
    }

    // Ek conflict `key` par.
    pub(crate) fn record(&self, key: &Bytes) {
        let group = self.grouper.get().and_then(|g| g(key));
        let mut s = lock(&self.state);
        *s.by_group.entry(group).or_insert(0) += 1;
        // Har row mein ek counter badhao; sabse chhota hi andaaza hai (collision sirf badhata hai).
        let mut estimate = u64::MAX;
        for row in 0..ROWS {
            let mut hasher = DefaultHasher::new();
            (row, &key[..]).hash(&mut hasher);
            let slot = &mut s.sketch[row * WIDTH + (hasher.finish() as usize % WIDTH)];
            *slot += 1;
            estimate = estimate.min(*slot);
        }
        // Top list: pehle se ho to update; jagah ho to jodo; warna sabse chhote ki jagah lo agar isse bada ho.
        if let Some(entry) = s.top.iter_mut().find(|(k, _)| k == key) {
            entry.1 = estimate;
        } else if s.top.len() < TOP_KEYS {
            s.top.push((key.clone(), estimate));
        } else if let Some(min) = s.top.iter_mut().min_by_key(|(_, n)| *n) {
            if estimate > min.1 {
                *min = (key.clone(), estimate);
            }
        }
    }

    pub(crate) fn snapshot(&self) -> ConflictStats {
        let s = lock(&self.state);
        let mut hot_keys = s.top.clone();
        hot_keys.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut by_group: Vec<_> = s.by_group.iter().map(|(g, n)| (*g, *n)).collect();
        by_group.sort();
        ConflictStats { by_group, hot_keys }
    }
}

/// Commit pipeline ki tasveer (`TxnManager::commit_metrics`). Do tasveeron ka farq "is dauran kya hua" batata hai.
/// Times microseconds mein.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommitMetrics {
    /// Phase 1 (conflict check + ts) poora karne wale commits.
    pub phase1_count: u64,
    /// Phase 1 ka kul waqt (shard lock intezaar samet).
    pub phase1_micros: u64,
    /// Sabse lamba phase 1.
    pub phase1_max_micros: u64,
    /// Kitni baar kisi ne fsync ka intezaar kiya (khud leader banna bhi shaamil).
    pub sync_waits: u64,
    /// Fsync intezaar ka kul waqt.
    pub sync_wait_micros: u64,
    /// Sabse lamba fsync intezaar.
    pub sync_wait_max_micros: u64,
    /// Kul shard locks liye gaye.
    pub shard_locks: u64,
    /// Un mein se kitni baar lock kisi aur ke paas tha (contention).
    pub shard_contended: u64,
    /// In-flight commits ki seema bharne par kitni baar commit ko rukna pada.
    pub window_stalls: u64,
}

// Live counters.
#[derive(Debug, Default)]
pub(crate) struct Meters {
    phase1_count: AtomicU64,
    phase1_micros: AtomicU64,
    phase1_max_micros: AtomicU64,
    sync_waits: AtomicU64,
    sync_wait_micros: AtomicU64,
    sync_wait_max_micros: AtomicU64,
    shard_locks: AtomicU64,
    shard_contended: AtomicU64,
    window_stalls: AtomicU64,
}

// Ek timing ko ginti, jod aur max mein daalo.
fn record(count: &AtomicU64, total: &AtomicU64, max: &AtomicU64, took: Duration) {
    let micros = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
    count.fetch_add(1, Ordering::Relaxed);
    total.fetch_add(micros, Ordering::Relaxed);
    max.fetch_max(micros, Ordering::Relaxed);
}

impl Meters {
    // Phase 1 ka waqt.
    pub(crate) fn phase1(&self, took: Duration) {
        record(
            &self.phase1_count,
            &self.phase1_micros,
            &self.phase1_max_micros,
            took,
        );
    }

    // Fsync intezaar ka waqt.
    pub(crate) fn sync_wait(&self, took: Duration) {
        record(
            &self.sync_waits,
            &self.sync_wait_micros,
            &self.sync_wait_max_micros,
            took,
        );
    }

    // Ek shard lock liya gaya.
    pub(crate) fn shard_lock(&self, contended: bool) {
        self.shard_locks.fetch_add(1, Ordering::Relaxed);
        if contended {
            self.shard_contended.fetch_add(1, Ordering::Relaxed);
        }
    }

    // Ring bhari thi, commit ruka.
    pub(crate) fn window_stall(&self) {
        self.window_stalls.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> CommitMetrics {
        let load = |c: &AtomicU64| c.load(Ordering::Relaxed);
        CommitMetrics {
            phase1_count: load(&self.phase1_count),
            phase1_micros: load(&self.phase1_micros),
            phase1_max_micros: load(&self.phase1_max_micros),
            sync_waits: load(&self.sync_waits),
            sync_wait_micros: load(&self.sync_wait_micros),
            sync_wait_max_micros: load(&self.sync_wait_max_micros),
            shard_locks: load(&self.shard_locks),
            shard_contended: load(&self.shard_contended),
            window_stalls: load(&self.window_stalls),
        }
    }
}
