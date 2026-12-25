//! `wisedb-exec`: `Op` (parser ka nateeja) ko chalane wala executor. Text se yahan koi lena-dena nahi.

mod agg;
pub mod applier;
mod cost;
pub mod error;
pub mod eval;
pub mod executor;
mod plan;
pub mod session;
pub mod stream;

pub use applier::{Applier, LocalApplier, PendingCommit};
pub use error::{ErrKind, ExecError, Result};
pub use executor::Executor;
pub use session::{ExecLimits, QueryResult, Session};
pub use stream::{Chunk, Cursor, StreamOpts};
