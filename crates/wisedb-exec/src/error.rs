//! Executor ke errors.

use thiserror::Error;

/// `Executor::execute` ke errors.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ExecError {
    /// Model layer ka error (schema, type, table pehle se hai, ...).
    #[error(transparent)]
    Model(wisedb_model::ModelError),
    /// Transaction / storage ka error (conflict samet).
    #[error(transparent)]
    Txn(wisedb_txn::TxnError),
    /// Query ke buffers (result, sort, hybrid candidates) `work_mem` se bade. Disk spill abhi nahi.
    #[error(transparent)]
    WorkMemExceeded(wisedb_storage::WorkMemOverflow),
    /// Transaction ka write set `max_txn_bytes` se bada: transaction rollback ho chuki.
    #[error("transaction bahut badi: {used} bytes, seema {limit} (rollback ho gayi)")]
    TxnTooLarge {
        /// Itne bytes hote.
        used: usize,
        /// Seema.
        limit: usize,
    },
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
    /// Transaction ne jo padha tha wo commit se pehle badal gaya (cluster transaction, decision 0057): dobara chalao.
    /// Ye command ki deterministic "fail" hai (har replica par wahi), node-local conflict nahi.
    #[error("transaction ka padha data commit se pehle badal gaya: dobara try karo")]
    StaleRead,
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

// `#[from]` ki jagah haath se: neeche ke layers ke "seema paar" errors ko ek hi jagah apne variants mein badlo,
// chahe wo statement se aayein ya commit (index log append) se.
impl From<wisedb_txn::TxnError> for ExecError {
    fn from(e: wisedb_txn::TxnError) -> Self {
        match e {
            wisedb_txn::TxnError::TooLarge { used, limit } => Self::TxnTooLarge { used, limit },
            other => Self::Txn(other),
        }
    }
}

impl From<wisedb_model::ModelError> for ExecError {
    fn from(e: wisedb_model::ModelError) -> Self {
        match e {
            wisedb_model::ModelError::Txn(t) => match Self::from(t) {
                // Model ke andar se aaya txn error pehle jaisa `Model(Txn)` hi rahe.
                Self::Txn(t) => Self::Model(wisedb_model::ModelError::Txn(t)),
                mapped => mapped,
            },
            wisedb_model::ModelError::WorkMem(w) => Self::WorkMemExceeded(w),
            other => Self::Model(other),
        }
    }
}

impl From<wisedb_storage::WorkMemOverflow> for ExecError {
    fn from(e: wisedb_storage::WorkMemOverflow) -> Self {
        Self::WorkMemExceeded(e)
    }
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
                // `Replaced` (Day 68): Raft snapshot ne data badal diya, naye data par dobara chalao.
                // Day 42: deadlock victim / lock wait timeout / locked row badal gayi: sab "dobara try karo".
                TxnError::Conflict
                | TxnError::Deadlock
                | TxnError::LockTimeout
                | TxnError::Replaced
                | TxnError::LockedConflict { .. } => ErrKind::Conflict,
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
                | ModelError::UniqueViolation(_)
                | ModelError::WrongModel(_) => ErrKind::Invalid,
                // Disk par rakha data decode nahi hua: server ki taraf ki kharabi.
                ModelError::Decode(_) => ErrKind::Internal,
                _ => ErrKind::Internal,
            },
            Self::Txn(t) => txn(t),
            Self::StaleRead => ErrKind::Conflict,
            Self::Lang(_)
            | Self::NoSuchColumn { .. }
            | Self::BadValue(_)
            | Self::Unsupported(_)
            | Self::NoTransaction
            | Self::TransactionOpen => ErrKind::Invalid,
            Self::NoSuchTable(_) => ErrKind::NotFound,
            Self::TooManyRows(..) | Self::WorkMemExceeded(_) | Self::TxnTooLarge { .. } => {
                ErrKind::ResourceExhausted
            }
        }
    }
}

impl ExecError {
    /// Row lock nahi mila (deadlock victim ya wait timeout)? Aisi transaction rollback honi chahiye.
    pub(crate) fn is_lock_abort(&self) -> bool {
        use wisedb_model::ModelError;
        use wisedb_txn::TxnError;
        matches!(
            self,
            Self::Txn(TxnError::Deadlock | TxnError::LockTimeout)
                | Self::Model(ModelError::Txn(TxnError::Deadlock | TxnError::LockTimeout))
        )
    }

    /// Commit locked row par ruk kar fail hua? To wo key, jise pehle lock karke dobara chalana hai.
    pub(crate) fn locked_key(&self) -> Option<&[u8]> {
        use wisedb_model::ModelError;
        use wisedb_txn::TxnError;
        match self {
            Self::Txn(TxnError::LockedConflict { key })
            | Self::Model(ModelError::Txn(TxnError::LockedConflict { key })) => Some(key),
            _ => None,
        }
    }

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
            Self::Txn(
                TxnError::Storage(_)
                | TxnError::Conflict
                | TxnError::Replaced
                | TxnError::Poisoned(_),
            )
            | Self::Model(ModelError::Txn(
                TxnError::Storage(_)
                | TxnError::Conflict
                | TxnError::Replaced
                | TxnError::Poisoned(_),
            )) => true,
            _ => false,
        }
    }
}

/// Executor ka `Result`.
pub type Result<T> = std::result::Result<T, ExecError>;
