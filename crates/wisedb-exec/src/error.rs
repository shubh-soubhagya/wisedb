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
    /// Nateeja `max_rows` se bada: chupchap kaatne ke bajaye error (client ko pata chale ki nateeja adhura hota).
    #[error("nateeja bahut bada: {0} rows se zyada (seema {1})")]
    TooManyRows(usize, usize),
}

/// Error ki **kism**: client ke liye "ab kya karun" (dobara try / query badlo / server ki galti). Server isse wire ke
/// `ErrorCode` mein badalta hai; Raft ke `CommandResult` mein bhi jaata hai taaki cluster ke writes ka bhi code mile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ErrKind {
    /// Query/data galat: dobara bhejne se wahi hoga (syntax, type, duplicate key, anjaani table...).
    Invalid,
    /// Write conflict: dobara try karo.
    Conflict,
    /// Table/row/cheez nahi mili.
    NotFound,
    /// Deadline nikal gaya.
    Timeout,
    /// Seema paar (bahut rows).
    ResourceExhausted,
    /// Server ki apni galti (storage/corruption/anjaana).
    Internal,
}

impl ExecError {
    /// Is error ki kism. `match` mein `_` nahi: naya `ExecError` variant aaye to yahan compile error aayega aur kism
    /// socchni padegi (bhoolna mushkil). Doosri crates ke `non_exhaustive` errors (`ModelError`, `TxnError`) mein
    /// wildcard zaroori hai: anjaana variant `Internal` maana jaata hai (surakshit default: client dobara try na kare).
    pub fn kind(&self) -> ErrKind {
        use wisedb_model::ModelError;
        use wisedb_txn::TxnError;
        fn txn(e: &TxnError) -> ErrKind {
            match e {
                TxnError::Conflict => ErrKind::Conflict,
                TxnError::ReservedKey => ErrKind::Invalid,
                TxnError::DeadlineExceeded => ErrKind::Timeout,
                TxnError::Storage(_) => ErrKind::Internal,
                _ => ErrKind::Internal,
            }
        }
        match self {
            Self::Model(m) => match m {
                ModelError::Txn(t) => txn(t),
                ModelError::NotFound(_) => ErrKind::NotFound,
                ModelError::NotKeyable(_)
                | ModelError::InvalidSchema(_)
                | ModelError::TableExists(_)
                | ModelError::TypeMismatch(_)
                | ModelError::RowExists
                | ModelError::WrongModel(_) => ErrKind::Invalid,
                // Disk par rakha data decode nahi hua: server ki taraf ki kharabi.
                ModelError::Decode(_) => ErrKind::Internal,
                _ => ErrKind::Internal,
            },
            Self::Txn(t) => txn(t),
            Self::Lang(_)
            | Self::NoSuchColumn { .. }
            | Self::BadValue(_)
            | Self::Unsupported(_)
            | Self::NoTransaction
            | Self::TransactionOpen => ErrKind::Invalid,
            Self::NoSuchTable(_) => ErrKind::NotFound,
            Self::TooManyRows(..) => ErrKind::ResourceExhausted,
        }
    }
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
            Self::Txn(TxnError::Storage(_) | TxnError::Conflict | TxnError::Poisoned(_))
            | Self::Model(ModelError::Txn(
                TxnError::Storage(_) | TxnError::Conflict | TxnError::Poisoned(_),
            )) => true,
            _ => false,
        }
    }
}

/// Executor ka `Result`.
pub type Result<T> = std::result::Result<T, ExecError>;
