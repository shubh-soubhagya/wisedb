//! Commit pipeline ke counters (bina kisi metrics library ke; `Relaxed`: sirf ginti).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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
