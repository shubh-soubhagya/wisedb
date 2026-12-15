//! WiseDB storage engine.

// MemTable module private rakha hai; bahar wale sirf neeche ke re-exports use karenge.
mod memtable;

// Public API: crate ke bahar se `wisedb_storage::MemTable` aur `Entry` milenge.
pub use memtable::{Entry, MemTable};
