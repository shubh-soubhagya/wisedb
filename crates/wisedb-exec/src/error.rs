//! Executor ke errors.

use thiserror::Error;

/// `Executor::execute` ke errors.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ExecError {
    /// Model layer ka error (schema, type, table pehle se hai, ...).
    #[error(transparent)]
    Model(#[from] wisedb_model::ModelError),
    /// Transaction / storage ka error (conflict samet).
    #[error(transparent)]
    Txn(#[from] wisedb_txn::TxnError),
    /// Text parse nahi hua.
    #[error(transparent)]
    Lang(#[from] wisedb_lang::LangError),
    /// Is naam ki table nahi hai.
    #[error("table `{0}` nahi hai")]
    NoSuchTable(String),
    /// Table mein ye column nahi hai.
    #[error("table `{table}` mein column `{column}` nahi hai")]
    NoSuchColumn {
        /// Table.
        table: String,
        /// Column.
        column: String,
    },
    /// Value ya expression galat (type mismatch, galat shape).
    #[error("bad value: {0}")]
    BadValue(String),
    /// Ye abhi supported nahi.
    #[error("abhi supported nahi: {0}")]
    Unsupported(String),
    /// Commit / rollback par koi transaction khuli nahi.
    #[error("koi transaction khuli nahi hai")]
    NoTransaction,
    /// Begin par transaction pehle se khuli hai.
    #[error("transaction pehle se khuli hai")]
    TransactionOpen,
}

impl ExecError {
    /// Kya ye error **is node ke apne mahaul** ka hai (disk/IO/corruption, ya node-local conflict) na ki command ka
    /// deterministic galat hona? Replicated apply mein ye fark jaan-leva hai: command ki galti (row exists, type
    /// mismatch) har node par wahi hogi, isliye entry "apply" maani ja sakti hai; par disk error sirf ek node par
    /// hota hai, use "command fail" maan lene se wo node write chhod deta aur replicas hamesha ke liye alag ho jaate.
    /// Aise error par node ko ruk jaana chahiye (fail-stop).
    pub fn is_node_local(&self) -> bool {
        use wisedb_model::ModelError;
        use wisedb_txn::TxnError;
        match self {
            // Storage (IO/corruption) ya conflict: dono node-local.
            Self::Txn(TxnError::Storage(_) | TxnError::Conflict)
            | Self::Model(ModelError::Txn(TxnError::Storage(_) | TxnError::Conflict)) => true,
            _ => false,
        }
    }
}

/// Executor ka `Result`.
pub type Result<T> = std::result::Result<T, ExecError>;
