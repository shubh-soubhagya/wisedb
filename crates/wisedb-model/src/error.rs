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
    /// Is primary key ki row pehle se hai (`insert_row`; overwrite ke liye `upsert_row`).
    #[error("row pehle se maujood hai")]
    RowExists,
    /// Unique index mein ye value kisi aur row ke paas pehle se hai.
    #[error("unique index `{0}`: value pehle se maujood hai")]
    UniqueViolation(String),
    /// Is naam ka index / column nahi mila.
    #[error("`{0}` nahi mila")]
    NotFound(String),
    /// Ye operation is table ke model ke liye nahi hai.
    #[error("galat model: {0}")]
    WrongModel(String),
    /// Query ke buffers `work_mem` se bade (Day 44).
    #[error(transparent)]
    WorkMem(#[from] wisedb_storage::WorkMemOverflow),
    /// Vector graph ki checkpoint file likhne/padhne ka error (data par asar nahi: graph dobara ban sakta hai).
    #[error("ann graph file: {0}")]
    GraphFile(#[from] std::io::Error),
}

/// Model layer ka `Result`.
pub type Result<T> = std::result::Result<T, ModelError>;
