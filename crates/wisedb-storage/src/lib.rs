//! WiseDB storage engine.

// Saare modules private; bahar wale sirf neeche ke re-exports use karenge.
mod batch;
mod bloom;
mod cache;
mod codec;
mod config;
mod db;
mod engine;
mod error;
mod filter;
mod fsutil;
mod manifest;
mod memtable;
mod merge;
mod metrics;
mod mvcc;
mod sstable;
mod sstable_reader;
mod wal;

#[cfg(test)]
mod db_tests;

// Public API: crate ke bahar se `wisedb_storage::MemTable`, `Db`, `Wal`, ... milenge.
pub use batch::{BatchOp, WriteBatch};
pub use bloom::Bloom;
pub use cache::BlockCache;
pub use db::{Db, DbOptions, DbStats};
pub use engine::{Engine, Key, ScanIter, Value};
pub use error::{Result, StorageError};
pub use filter::{CompactionFilter, CompactionSession};
pub use memtable::{Entry, MemTable, MemTableCursor};
pub use merge::{EntryResult, MergeIterator};
pub use metrics::MetricsSnapshot;
pub use mvcc::{decode_key, encode_key, MvccDb, MvccEngine, Ts};
pub use sstable::{
    write_memtable, write_memtable_with, BlockMeta, SsTableBuilder, SsTableInfo, SsTableOptions,
    BLOCK_SIZE, CRC_LEN, DEFAULT_BLOOM_BITS_PER_KEY, FOOTER_LEN, MAGIC,
};
pub use sstable_reader::{SsTable, SsTableIter};
pub use wal::{
    decode_record, encode_record, replay, replay_prefix, Decoded, ReplayOutcome, SyncMode, Wal,
    WalRecord,
};
