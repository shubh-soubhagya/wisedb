//! WiseDB storage engine.

// Saare modules private; bahar wale sirf neeche ke re-exports use karenge.
mod batch;
mod db;
mod engine;
mod error;
mod memtable;
mod sstable;
mod wal;

// Public API: crate ke bahar se `wisedb_storage::MemTable`, `Db`, `Wal`, ... milenge.
pub use batch::{BatchOp, WriteBatch};
pub use db::{Db, WAL_FILE_NAME};
pub use engine::{Engine, Key, Value};
pub use error::{Result, StorageError};
pub use memtable::{Entry, MemTable};
pub use sstable::{
    write_memtable, BlockMeta, SsTableBuilder, SsTableInfo, BLOCK_SIZE, FOOTER_LEN, MAGIC,
};
pub use wal::{
    decode_record, encode_record, replay, replay_prefix, Decoded, ReplayOutcome, SyncMode, Wal,
    WalRecord,
};
