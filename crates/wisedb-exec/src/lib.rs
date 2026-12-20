//! `wisedb-exec`: `Op` (parser ka nateeja) ko chalane wala executor. Text se yahan koi lena-dena nahi.

pub mod applier;
pub mod error;
pub mod eval;
pub mod executor;
pub mod session;

pub use applier::{Applier, LocalApplier};
pub use error::{ExecError, Result};
pub use executor::Executor;
pub use session::{QueryResult, Session};
