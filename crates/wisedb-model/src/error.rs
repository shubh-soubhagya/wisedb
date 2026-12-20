//! Model layer ke errors.

use thiserror::Error;
use wisedb_txn::TxnError;

/// Model layer ke errors.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ModelError {
    /// Neeche ke transaction / storage layer ka error (conflict samet).
    #[error(transparent)]
    Txn(#[from] TxnError),
    /// Bytes decode nahi hue (kharab ya kata hua data).
    #[error("decode error: {0}")]
    Decode(String),
    /// Ye type key mein nahi aa sakta (Json, Vector order-preserving nahi hain).
    #[error("{0} key mein use nahi ho sakta")]
    NotKeyable(&'static str),
    /// Schema galat hai.
    #[error("invalid schema: {0}")]
    InvalidSchema(String),
    /// Is naam ki table pehle se hai.
    #[error("table `{0}` pehle se maujood hai")]
    TableExists(String),
    /// Datum column ke type se mel nahi khaata.
    #[error("type mismatch: {0}")]
    TypeMismatch(String),
}

/// Model layer ka `Result`.
pub type Result<T> = std::result::Result<T, ModelError>;
