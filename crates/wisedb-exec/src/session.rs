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
    // `Begin` kab hua (txn khuli ho tabhi maayne rakhta hai).
    pub(crate) txn_started: Option<std::time::Instant>,
    /// Is session ke statements par seemayein (server har request par lagata hai).
    pub limits: ExecLimits,
}

/// Ek request ki seemayein. `Default` = koi seema nahi (local/embedded use, aur Raft apply: wahan deterministic hona
/// zaroori hai, deadline se alag-alag nodes par alag nateeja nahi aana chahiye).
#[derive(Clone, Copy, Debug, Default)]
pub struct ExecLimits {
    /// Isse baad scan beech mein ruk kar `Timeout` deta hai. Kisi statement ke ADHURE rukne par khuli transaction
    /// khuli hi rehti hai (har fail hue statement ki tarah, user `Rollback` kare ya server ka txn-age timeout hataye).
    pub deadline: Option<std::time::Instant>,
    /// Nateeje mein isse zyada rows ho to `TooManyRows` (kaatna nahi).
    pub max_rows: Option<usize>,
}

impl Session {
    /// Naya khaali session (auto-commit).
    pub fn new() -> Self {
        Self::default()
    }

    /// Khuli transaction kitni purani hai (`None` = koi transaction nahi). Server isse bhaage hue clients ki
    /// transactions pakadta hai: khuli txn GC watermark rokti hai, purane versions nahi hatte.
    pub fn txn_age(&self) -> Option<std::time::Duration> {
        self.txn.as_ref()?;
        self.txn_started.map(|t| t.elapsed())
    }

    /// Khuli transaction (agar hai) rollback karo, user ke bina. Server ka timeout isse chalata hai.
    pub fn abort_transaction(&mut self) {
        if let Some(txn) = self.txn.take() {
            txn.rollback();
        }
        self.txn_started = None;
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
