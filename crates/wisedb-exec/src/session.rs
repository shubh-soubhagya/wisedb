//! Session: ek client ka halat (khuli transaction, consistency level) aur `QueryResult`.

use wisedb_lang::{Consistency, PreparedCache};
use wisedb_model::{Datum, Durability, ModelTxn};
use wisedb_storage::Reservation;

use crate::stream::Cursor;

/// Ek client ka session. Executor stateless hai; transaction yahan rehti hai.
#[derive(Default)]
pub struct Session {
    /// `Some` = `Begin` ho chuka, `Commit`/`Rollback` baaki. `None` = har statement auto-commit.
    pub(crate) txn: Option<ModelTxn>,
    /// Abhi ka consistency level (single-node mein sirf yaad rakha jaata hai, sab strong hai; cluster mein asli asar server ke `ClusterBackend` mein).
    pub consistency: Option<Consistency>,
    /// Session ka durability level (`SetDurability`); `None` = kuch nahi (table / default tay kare).
    pub durability: Option<Durability>,
    /// Sirf abhi wali request ka level (server har request par lagata aur hatata hai); session wale par bhaari.
    pub request_durability: Option<Durability>,
    // Khuli txn ke write set ke bytes memory accountant mein (Day 44); txn jaate hi `None`.
    pub(crate) txn_mem: Option<Reservation>,
    // `Begin` kab hua (txn khuli ho tabhi maayne rakhta hai).
    pub(crate) txn_started: Option<std::time::Instant>,
    /// Is session ke statements par seemayein (server har request par lagata hai).
    pub limits: ExecLimits,
    /// Is session ke prepared statements (`Prepare` RPC). Session girne par saath girte hain.
    pub prepared: PreparedCache,
    // Khule cursors (id -> cursor). Session girne (idle TTL) par saare cursors saath girte hain: snapshot chhoot jaate hain.
    cursors: std::collections::HashMap<u64, Cursor>,
    // Agla cursor id (is session ke andar unique).
    next_cursor: u64,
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
    /// Ek statement ke buffers (result, sort, hybrid candidates) ki seema; paar ho to `WorkMemExceeded`.
    pub work_mem: Option<usize>,
    /// Transaction ke write set ki seema; paar ho to `TxnTooLarge` aur rollback.
    pub max_txn_bytes: Option<usize>,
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
        self.txn_mem = None;
    }

    /// Cursor ko session mein rakho. Pehle se `max` khule hon to `None`: cursor gira diya jaata hai (snapshot chhootta
    /// hai), caller error de.
    pub fn add_cursor(&mut self, cursor: Cursor, max: usize) -> Option<u64> {
        if self.cursors.len() >= max {
            return None;
        }
        self.next_cursor += 1;
        self.cursors.insert(self.next_cursor, cursor);
        Some(self.next_cursor)
    }

    /// Khula cursor (`None` = id galat, band ho chuka, ya expire).
    pub fn cursor_mut(&mut self, id: u64) -> Option<&mut Cursor> {
        self.cursors.get_mut(&id)
    }

    /// Cursor band karo; tha to `true`. Snapshot chhoot jaata hai.
    pub fn close_cursor(&mut self, id: u64) -> bool {
        self.cursors.remove(&id).is_some()
    }

    /// Khule cursors ki ginti.
    pub fn cursor_count(&self) -> usize {
        self.cursors.len()
    }

    /// Jo cursor `idle` se zyada der se use nahi hua ya `max_age` se purana hai use hatao (snapshot chhootte hain, GC
    /// watermark aage badh sakta hai). Kitne hate wo ginti.
    pub fn reap_cursors(
        &mut self,
        idle: std::time::Duration,
        max_age: std::time::Duration,
    ) -> usize {
        let before = self.cursors.len();
        self.cursors
            .retain(|_, c| c.last_used.elapsed() < idle && c.created.elapsed() < max_age);
        before - self.cursors.len()
    }

    // Is waqt ke commit par client ka maanga level: request > session.
    pub(crate) fn requested_durability(&self) -> Option<Durability> {
        self.request_durability.or(self.durability)
    }

    /// Khuli transaction ke paas row lock hai? (Server aisi request ko admission queue mein nahi lagata.)
    pub fn holds_row_locks(&self) -> bool {
        self.txn.as_ref().is_some_and(ModelTxn::has_locks)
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
