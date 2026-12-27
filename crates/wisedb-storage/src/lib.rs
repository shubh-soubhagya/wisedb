//! WiseDB storage engine.

// Saare modules private; bahar wale sirf neeche ke re-exports use karenge.
mod batch;
mod bloom;
mod cache;
// Day 45: lock-free clock cache (default); `cache-lru` feature par sirf purana LRU banta hai.
#[cfg(not(feature = "cache-lru"))]
mod clock_cache;
mod codec;
mod compaction;
mod config;
mod db;
mod engine;
mod error;
mod family;
mod filter;
mod fsutil;
#[cfg(feature = "cache-lru")]
mod lru_cache;
mod manifest;
mod memory;
mod memtable;
mod merge;
mod metrics;
mod mvcc;
mod rate_limiter;
mod sstable;
mod sstable_reader;
#[doc(hidden)]
pub mod timers;
mod wal;

#[cfg(test)]
mod db_tests;
#[cfg(test)]
mod family_tests;
#[cfg(test)]
mod leveled_tests;
#[cfg(test)]
mod ttl_tests;

// Public API.
//
// **Stable** (Day 14 se freeze: sirf bug fix, signature/behaviour nahi badlega; dekho docs/decisions/0012-api-freeze.md):
// `Db`, `DbOptions`, `DbStats`, `MetricsSnapshot`, `SyncMode`, `SsTableOptions`, `Engine`, `Key`, `Value`, `ScanIter`,
// `WriteBatch`, `BatchOp`, `Entry`, `Result`, `StorageError`, `MvccDb`, `MvccEngine`, `Ts`, `encode_key`, `decode_key`,
// `CompactionFilter`, `CompactionSession`, `Durability` (Day 40), `CompactionStrategy`, `FamilyStats` (Day 49-50).
//
// **Internal** (`#[doc(hidden)]`): neeche ke building blocks (WAL, SSTable, MemTable, Bloom, cache, merge). Tools aur
// tests ke liye pub hain, par bina soochna badal sakte hain.
pub use batch::{BatchOp, WriteBatch};
#[doc(hidden)]
pub use bloom::Bloom;
#[doc(hidden)]
pub use cache::BlockCache;
pub use db::{Db, DbOptions, DbStats, StorageMemory};
// Day 68: checkpoint banana aur chalte Db mein laana.
pub use db::{Checkpoint, CheckpointCut, CheckpointFile, PreparedInstall, StagedCheckpoint};
pub use engine::{Engine, Key, ScanIter, Value};
pub use error::{Result, StorageError};
// Day 49-50: column families.
pub use family::{CompactionStrategy, FamilyStats};
pub use filter::{CompactionFilter, CompactionSession, EntryClass};
#[doc(hidden)]
pub use fsutil::sync_dir;
// Day 44: memory budget ka bahi-khata (upar ki layers register karti hain).
pub use memory::{Component, MemoryAccountant, MemoryUsage, Reservation, WorkMem, WorkMemOverflow};
pub use memtable::Entry;
#[doc(hidden)]
pub use memtable::{MemTable, MemTableCursor};
#[doc(hidden)]
pub use merge::{EntryResult, MergeIterator};
pub use metrics::{MetricsSnapshot, SCAN_SKIP_BOUNDS, SCAN_SKIP_BUCKETS};
pub use mvcc::{
    decode_key, encode_key, ExpiryClock, MergeOperator, MvccDb, MvccEngine, Ts,
    MAX_SUCCESSIVE_MERGES,
};
#[doc(hidden)]
pub use sstable::{
    write_memtable, write_memtable_with, BlockMeta, SsTableBuilder, SsTableInfo, BLOCK_SIZE,
    CRC_LEN, DEFAULT_BLOOM_BITS_PER_KEY, FOOTER_LEN, MAGIC,
};
pub use sstable::{SsTableOptions, TableProperties};
#[doc(hidden)]
pub use sstable_reader::{SsTable, SsTableIter};
#[doc(hidden)]
pub use wal::{
    decode_record, encode_record, replay, replay_prefix, Decoded, ReplayOutcome, Wal, WalRecord,
};
pub use wal::{Durability, SyncMode};
