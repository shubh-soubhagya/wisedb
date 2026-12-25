//! Row locks (Day 42) ka model roop: relational row aur document. Lock table aur niyam `wisedb-txn` mein.
//!
//! Lock sirf row/doc ki key par liya jaata hai. Us row ke derived keys (index entries, vector) likhte waqt
//! `store` khud lock kar leta hai, taaki unka conflict check bhi "abhi ke data" se ho.
//!
//! Wide-column yahan nahi: uski row kai cell keys hai, aur naya cell lock se bahar reh jaata.

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use serde_json::Value;

use crate::ann::ModelTxn;
use crate::datum::Datum;
use crate::error::{ModelError, Result};
use crate::keys::{doc_key, row_key};
use crate::schema::{DataModel, TableSchema};
use crate::store::{require, ModelStore};

/// `pk` wali row (document mein `[id]`) ki lock key. Kai rows lock karte waqt isi order mein lo: deadlock nahi banta.
pub fn row_lock_key(schema: &TableSchema, pk: &[Datum]) -> Result<Vec<u8>> {
    match (schema.model, pk) {
        (DataModel::Relational, _) => row_key(schema.id, pk),
        (DataModel::Document, [id]) => doc_key(schema.id, id),
        _ => Err(ModelError::WrongModel(format!(
            "`{}`: row lock sirf relational aur document par",
            schema.name
        ))),
    }
}

impl ModelTxn {
    /// Raw key ka row lock (dekho `Txn::lock_key`). Executor auto-commit statement dobara chalate waqt use karta hai.
    pub fn lock_key(&mut self, key: &[u8]) -> Result<()> {
        Ok(self.txn.lock_key(key)?)
    }

    /// Ab tak ke reads (dekho [`wisedb_txn::Txn::read_set`]).
    pub fn read_set(&self) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        self.txn.read_set()
    }

    /// Key / range ke content ka hash (dekho [`wisedb_txn::Txn::digest`]).
    pub fn digest(
        &self,
        start: &[u8],
        end: Option<&[u8]>,
        max: usize,
    ) -> Result<([u8; 16], usize)> {
        Ok(self.txn.digest(start, end, max)?)
    }

    /// Lock ke waqt fsync ka intezaar talo (dekho [`wisedb_txn::Txn::defer_lock_durability`], shart wahi).
    pub fn defer_lock_durability(&mut self, barrier: Option<Arc<AtomicU64>>) {
        self.txn.defer_lock_durability(barrier);
    }

    /// Kya koi row lock mere paas hai?
    pub fn has_locks(&self) -> bool {
        self.txn.has_locks()
    }

    /// Relational row lock karo aur uski **abhi ki** committed row padho (`None` = ab row nahi hai).
    pub fn lock_row(&mut self, schema: &TableSchema, pk: &[Datum]) -> Result<Option<Vec<Datum>>> {
        require(schema, DataModel::Relational)?;
        let key = row_lock_key(schema, pk)?;
        self.txn.lock_key(&key)?;
        ModelStore::get_row(&self.txn, schema, pk)
    }

    /// Document lock karo aur uska **abhi ka** committed roop padho.
    pub fn lock_doc(&mut self, schema: &TableSchema, id: &Datum) -> Result<Option<Value>> {
        require(schema, DataModel::Document)?;
        let key = doc_key(schema.id, id)?;
        self.txn.lock_key(&key)?;
        ModelStore::get_doc(&self.txn, schema, id)
    }
}
