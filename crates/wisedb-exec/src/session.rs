//! Session: ek client ka halat (khuli transaction, consistency level) aur `QueryResult`.

use wisedb_lang::Consistency;
use wisedb_model::{Datum, ModelTxn};

/// Ek client ka session. Executor stateless hai; transaction yahan rehti hai.
#[derive(Default)]
pub struct Session {
    /// `Some` = `Begin` ho chuka, `Commit`/`Rollback` baaki. `None` = har statement auto-commit.
    pub(crate) txn: Option<ModelTxn>,
    /// Abhi ka consistency level (single-node mein sirf yaad rakha jaata hai, sab strong hai; cluster mein asli asar server ke `ClusterBackend` mein).
    pub consistency: Option<Consistency>,
}

impl Session {
    /// Naya khaali session (auto-commit).
    pub fn new() -> Self {
        Self::default()
    }

    /// Kya transaction khuli hai?
    pub fn in_transaction(&self) -> bool {
        self.txn.is_some()
    }
}

/// Ek statement ka nateeja.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum QueryResult {
    /// Kaam ho gaya, lautane ko kuch nahi.
    Ok,
    /// Kitni rows par asar hua (insert / remove / modify).
    Affected(usize),
    /// Rows: `cols` ke order mein.
    Rows {
        /// Column naam.
        cols: Vec<String>,
        /// Rows.
        rows: Vec<Vec<Datum>>,
    },
    /// Nearest-neighbour nateeje: (row, distance), nazdeek se door.
    Scored {
        /// Column naam.
        cols: Vec<String>,
        /// (row, distance).
        rows: Vec<(Vec<Datum>, f32)>,
    },
    /// `GetKv` ka nateeja (`None` = key nahi).
    Value(Option<Vec<u8>>),
}
