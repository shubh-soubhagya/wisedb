//! `Applier`: likhe hue transaction ko "pakka" karne ka tarika.
//!
//! Abhi sirf `LocalApplier` (seedha commit). Raft wale din yahi trait replicated version se badla jayega:
//! executor ka code nahi badlega, sirf commit ka raasta.

use wisedb_model::ModelTxn;
use wisedb_storage::Ts;

use crate::error::Result;

/// Transaction commit karne wala.
pub trait Applier: Send + Sync {
    /// `txn` ko commit karo (conflict par `Err`).
    fn commit(&self, txn: ModelTxn) -> Result<Ts>;
}

/// Isi process mein seedha commit.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalApplier;

impl Applier for LocalApplier {
    fn commit(&self, txn: ModelTxn) -> Result<Ts> {
        Ok(txn.commit()?)
    }
}
