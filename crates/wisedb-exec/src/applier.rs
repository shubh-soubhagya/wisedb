//! `Applier`: likhe hue transaction ko "pakka" karne ka tarika.
//!
//! Abhi sirf `LocalApplier` (seedha commit). Raft wale din yahi trait replicated version se badla jayega:
//! executor ka code nahi badlega, sirf commit ka raasta.

use wisedb_model::{ModelCommitHandle, ModelTxn};
use wisedb_storage::Ts;

use crate::error::Result;

/// Transaction commit karne wala.
pub trait Applier: Send + Sync {
    /// `txn` ko commit karo (conflict par `Err`).
    fn commit(&self, txn: ModelTxn) -> Result<Ts>;

    /// Pipelined commit (ek request mein kai txns). Default: poora `commit` (koi pipeline nahi), isliye purane `Applier`
    /// bina badlav ke sahi hain.
    fn commit_async(&self, txn: ModelTxn) -> Result<PendingCommit> {
        Ok(PendingCommit::Done(self.commit(txn)?))
    }
}

/// [`Applier::commit_async`] ka nateeja.
#[derive(Debug)]
pub enum PendingCommit {
    /// Durable ho chuka.
    Done(Ts),
    /// Faisla ho chuka, fsync ka intezaar baaki.
    Pipelined(ModelCommitHandle),
}

impl PendingCommit {
    /// Commit ka ts.
    pub fn ts(&self) -> Ts {
        match self {
            Self::Done(ts) => *ts,
            Self::Pipelined(handle) => handle.ts(),
        }
    }

    /// Durable hone tak ruko.
    pub fn wait(self) -> Result<Ts> {
        match self {
            Self::Done(ts) => Ok(ts),
            Self::Pipelined(handle) => Ok(handle.wait()?),
        }
    }
}

/// Isi process mein seedha commit.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalApplier;

impl Applier for LocalApplier {
    fn commit(&self, txn: ModelTxn) -> Result<Ts> {
        Ok(txn.commit()?)
    }

    fn commit_async(&self, txn: ModelTxn) -> Result<PendingCommit> {
        Ok(PendingCommit::Pipelined(txn.commit_async()?))
    }
}
