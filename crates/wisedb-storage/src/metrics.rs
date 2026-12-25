//! Simple counters: engine ke andar kya ho raha hai, bina kisi metrics library ke.
//!
//! Counters `AtomicU64` hain (`Relaxed`: sirf ginti, kisi aur data ka order inpar nirbhar nahi). `Db::metrics()` ek
//! `MetricsSnapshot` deta hai jo plain numbers hai; do snapshots ka farq "is dauran kya hua" batata hai.

use std::sync::atomic::{AtomicU64, Ordering};

/// `tombstones_skipped_per_scan` histogram ke buckets ki ginti.
pub const SCAN_SKIP_BUCKETS: usize = 5;
/// Har bucket ki upar wali seema (shaamil); aakhri bucket ki koi seema nahi.
pub const SCAN_SKIP_BOUNDS: [u64; SCAN_SKIP_BUCKETS - 1] = [0, 10, 100, 1000];

/// Live counters (andar ke).
#[derive(Debug, Default)]
pub(crate) struct Metrics {
    pub puts: AtomicU64,
    pub deletes: AtomicU64,
    pub batches: AtomicU64,
    pub batch_ops: AtomicU64,
    pub gets: AtomicU64,
    pub get_hits: AtomicU64,
    pub scans: AtomicU64,
    pub flushes: AtomicU64,
    pub compactions: AtomicU64,
    pub bloom_checks: AtomicU64,
    pub bloom_skips: AtomicU64,
    pub write_slowdowns: AtomicU64,
    pub write_stops: AtomicU64,
    pub stall_micros: AtomicU64,
    pub checkpoint_rotations: AtomicU64,
    pub compaction_bytes: AtomicU64,
    pub flush_bytes_written: AtomicU64,
    pub compaction_bytes_written: AtomicU64,
    pub trivial_moves: AtomicU64,
    pub compaction_throttle_micros: AtomicU64,
    pub manifest_rewrites: AtomicU64,
    pub strict_writes: AtomicU64,
    pub async_writes: AtomicU64,
    pub async_backpressure: AtomicU64,
    pub expired_dropped: AtomicU64,
    pub expired_files_dropped: AtomicU64,
    pub tombstone_compactions: AtomicU64,
    pub tombstones_skipped: AtomicU64,
    pub scan_skips: [AtomicU64; SCAN_SKIP_BUCKETS],
}

impl Metrics {
    // Ek counter badhao.
    pub(crate) fn inc(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add(counter: &AtomicU64, n: u64) {
        counter.fetch_add(n, Ordering::Relaxed);
    }

    // Ek MVCC scan ne `n` deleted / expired keys laanghi.
    pub(crate) fn record_scan_skips(&self, n: u64) {
        let bucket = SCAN_SKIP_BOUNDS.partition_point(|&bound| bound < n);
        Self::inc(&self.scan_skips[bucket]);
        Self::add(&self.tombstones_skipped, n);
    }

    fn load(counter: &AtomicU64) -> u64 {
        counter.load(Ordering::Relaxed)
    }

    // Snapshot; cache aur group commit ke numbers `Db` bharta hai.
    pub(crate) fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            puts: Self::load(&self.puts),
            deletes: Self::load(&self.deletes),
            batches: Self::load(&self.batches),
            batch_ops: Self::load(&self.batch_ops),
            gets: Self::load(&self.gets),
            get_hits: Self::load(&self.get_hits),
            scans: Self::load(&self.scans),
            flushes: Self::load(&self.flushes),
            compactions: Self::load(&self.compactions),
            bloom_checks: Self::load(&self.bloom_checks),
            bloom_skips: Self::load(&self.bloom_skips),
            block_cache_hits: 0,
            block_cache_misses: 0,
            block_cache_evictions: 0,
            block_cache_insert_retries: 0,
            group_syncs: 0,
            write_slowdowns: Self::load(&self.write_slowdowns),
            write_stops: Self::load(&self.write_stops),
            stall_micros: Self::load(&self.stall_micros),
            checkpoint_rotations: Self::load(&self.checkpoint_rotations),
            compaction_bytes: Self::load(&self.compaction_bytes),
            flush_bytes_written: Self::load(&self.flush_bytes_written),
            compaction_bytes_written: Self::load(&self.compaction_bytes_written),
            trivial_moves: Self::load(&self.trivial_moves),
            compaction_throttle_micros: Self::load(&self.compaction_throttle_micros),
            manifest_rewrites: Self::load(&self.manifest_rewrites),
            strict_writes: Self::load(&self.strict_writes),
            async_writes: Self::load(&self.async_writes),
            async_backpressure: Self::load(&self.async_backpressure),
            async_lag_ms: 0,
            async_lag_max_ms: 0,
            expired_dropped: Self::load(&self.expired_dropped),
            expired_files_dropped: Self::load(&self.expired_files_dropped),
            tombstone_compactions: Self::load(&self.tombstone_compactions),
            tombstones_skipped: Self::load(&self.tombstones_skipped),
            tombstones_skipped_per_scan: std::array::from_fn(|i| Self::load(&self.scan_skips[i])),
        }
    }
}

/// Ek waqt par counters ki tasveer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricsSnapshot {
    /// `put` calls.
    pub puts: u64,
    /// `delete` calls.
    pub deletes: u64,
    /// `write_batch` calls (khaali batch nahi gine jaate).
    pub batches: u64,
    /// Batches ke andar kul operations.
    pub batch_ops: u64,
    /// `get` calls.
    pub gets: u64,
    /// `get` jinhe value mili.
    pub get_hits: u64,
    /// `scan` calls.
    pub scans: u64,
    /// MemTable se SSTable flush kitne hue.
    pub flushes: u64,
    /// Compactions kitne hue.
    pub compactions: u64,
    /// SSTable `get` mein Bloom filter kitni baar dekha gaya.
    pub bloom_checks: u64,
    /// Un mein se kitni baar filter ne "is table mein nahi hai" kaha (disk read bacha).
    pub bloom_skips: u64,
    /// Block cache hits.
    pub block_cache_hits: u64,
    /// Block cache misses (disk se padhna pada).
    pub block_cache_misses: u64,
    /// Block cache se jagah banane ke liye nikli entries.
    pub block_cache_evictions: u64,
    /// Block cache insert mein jhagde (haare CAS aur chhode gaye inserts).
    pub block_cache_insert_retries: u64,
    /// Group commit ke `sync_all` kitne chale.
    pub group_syncs: u64,
    /// L0 slowdown trigger ki wajah se kitne writes ko chhota delay mila.
    pub write_slowdowns: u64,
    /// L0 stop trigger par kitne writes ruke.
    pub write_stops: u64,
    /// Writes kul kitni der ruke (slowdown + L0 stop + flush backpressure), microseconds.
    pub stall_micros: u64,
    /// WAL ki umar ya size ki wajah se kitni baar MemTable freeze hua.
    pub checkpoint_rotations: u64,
    /// Compaction ne kitne key+value bytes padhe aur likhe.
    pub compaction_bytes: u64,
    /// Flush ne L0 SSTables mein disk par kitne bytes likhe (file size).
    pub flush_bytes_written: u64,
    /// Compaction ki output SSTables ke disk bytes. (flush + ye) / user bytes = write amplification (WAL alag).
    pub compaction_bytes_written: u64,
    /// Kitni baar table bina dobara likhe agli level mein khiskaayi gayi.
    pub trivial_moves: u64,
    /// Rate limiter ki wajah se compaction kitni der ruki, microseconds.
    pub compaction_throttle_micros: u64,
    /// Manifest kitni baar naya (chhota) likha gaya.
    pub manifest_rewrites: u64,
    /// `Durability::Strict` level par WAL mein likhe records (put/delete/batch).
    pub strict_writes: u64,
    /// `Durability::Async` level par WAL mein likhe records.
    pub async_writes: u64,
    /// Kitni Async writes ko fsync bahut late hone ki wajah se khud durable hone tak rukna pada.
    pub async_backpressure: u64,
    /// Abhi sabse purani bina-fsync Async write kitni purani hai (ms); 0 = koi pending nahi.
    pub async_lag_ms: u64,
    /// Ab tak ka sabse bada "Async append se fsync tak" ka waqt (ms).
    pub async_lag_max_ms: u64,
    /// Compaction ne kitni expired (TTL) entries hataayi / tombstone banayi (file drop wali samet).
    pub expired_dropped: u64,
    /// Kitni poori-expired SSTable files bina padhe hataayi gayi.
    pub expired_files_dropped: u64,
    /// Tombstone ratio ki wajah se kitni compactions chali.
    pub tombstone_compactions: u64,
    /// MVCC scans ne kul kitni deleted / expired keys laanghi.
    pub tombstones_skipped: u64,
    /// Har scan ki laanghi keys ka histogram: `0`, `<=10`, `<=100`, `<=1000`, `>1000` (dekho [`SCAN_SKIP_BOUNDS`]).
    pub tombstones_skipped_per_scan: [u64; SCAN_SKIP_BUCKETS],
}

impl std::fmt::Display for MetricsSnapshot {
    // Ek line mein: logs/CLI ke liye.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "puts={} deletes={} batches={} batch_ops={} gets={} get_hits={} scans={} flushes={} compactions={} \
             bloom_checks={} bloom_skips={} cache_hits={} cache_misses={} cache_evictions={} \
             cache_insert_retries={} group_syncs={} write_slowdowns={} write_stops={} stall_micros={} \
             checkpoint_rotations={} compaction_bytes={} compaction_throttle_micros={} manifest_rewrites={} \
             strict_writes={} async_writes={} async_backpressure={} async_lag_ms={} async_lag_max_ms={} flush_bytes_written={} \
             compaction_bytes_written={} trivial_moves={} expired_dropped={} expired_files_dropped={} \
             tombstone_compactions={} tombstones_skipped={} tombstones_skipped_per_scan={:?}",
            self.puts,
            self.deletes,
            self.batches,
            self.batch_ops,
            self.gets,
            self.get_hits,
            self.scans,
            self.flushes,
            self.compactions,
            self.bloom_checks,
            self.bloom_skips,
            self.block_cache_hits,
            self.block_cache_misses,
            self.block_cache_evictions,
            self.block_cache_insert_retries,
            self.group_syncs,
            self.write_slowdowns,
            self.write_stops,
            self.stall_micros,
            self.checkpoint_rotations,
            self.compaction_bytes,
            self.compaction_throttle_micros,
            self.manifest_rewrites,
            self.strict_writes,
            self.async_writes,
            self.async_backpressure,
            self.async_lag_ms,
            self.async_lag_max_ms,
            self.flush_bytes_written,
            self.compaction_bytes_written,
            self.trivial_moves,
            self.expired_dropped,
            self.expired_files_dropped,
            self.tombstone_compactions,
            self.tombstones_skipped,
            self.tombstones_skipped_per_scan,
        )
    }
}
