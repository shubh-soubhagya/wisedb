//! Table -> column family (Day 49-50). Jis table ne compaction strategy maangi uski apni column family banti hai
//! (rows / cells / docs, vectors, aur baad ke secondary indexes); baaki sab default family mein, jaise pehle.
//!
//! Ye jaankari schema mein nahi, alag catalog key par hai: value `format version (1B) + JSON`. Purane schema waise hi.

use serde::{Deserialize, Serialize};
use wisedb_storage::CompactionStrategy;
use wisedb_txn::Txn;

use crate::error::{ModelError, Result};
use crate::keys::{compaction_key, doc_prefix, row_prefix, vector_prefix, wide_prefix};
use crate::schema::{DataModel, TableSchema};

/// Stored entry ka format version.
const FORMAT_V1: u8 = 1;

/// Ek table ki column family: strategy aur uske (user key) prefixes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableFamilySpec {
    /// Compaction strategy.
    pub strategy: CompactionStrategy,
    /// Is family mein jaane wale key prefixes.
    pub prefixes: Vec<Vec<u8>>,
}

fn encode(spec: &TableFamilySpec) -> Result<Vec<u8>> {
    let mut out = vec![FORMAT_V1];
    serde_json::to_writer(&mut out, spec)
        .map_err(|e| ModelError::Decode(format!("column family encode: {e}")))?;
    Ok(out)
}

/// Stored bytes se entry. Anjaana version ya kharab JSON par `Decode`.
pub(crate) fn decode(bytes: &[u8]) -> Result<TableFamilySpec> {
    match bytes.split_first() {
        Some((&FORMAT_V1, json)) => serde_json::from_slice(json)
            .map_err(|e| ModelError::Decode(format!("column family decode: {e}"))),
        _ => Err(ModelError::Decode(
            "anjaana column family format".to_string(),
        )),
    }
}

/// Nayi table (id mil chuka ho) ko apni column family do; family commit par banti hai.
pub(crate) fn declare(
    txn: &mut Txn,
    schema: &TableSchema,
    strategy: CompactionStrategy,
) -> Result<()> {
    let data = match schema.model {
        DataModel::Relational => row_prefix(schema.id),
        DataModel::WideColumn => wide_prefix(schema.id),
        DataModel::Document => doc_prefix(schema.id),
    };
    let mut prefixes = vec![data];
    prefixes.extend(schema.vector_cols.iter().map(|v| vector_prefix(v.index_id)));
    txn.put(
        &compaction_key(&schema.name),
        &encode(&TableFamilySpec {
            strategy,
            prefixes: prefixes.clone(),
        })?,
    )?;
    txn.declare_family(prefixes, strategy);
    Ok(())
}

/// Table ki column family entry (`None` = default family).
pub(crate) fn get(txn: &Txn, table: &str) -> Result<Option<TableFamilySpec>> {
    txn.get(&compaction_key(table))?
        .map(|bytes| decode(&bytes))
        .transpose()
}

/// Naye prefix (jaise index) ko table ki family mein jodo; table default family mein ho to kuch nahi.
pub(crate) fn add_prefix(txn: &mut Txn, table: &str, prefix: Vec<u8>) -> Result<()> {
    let Some(mut spec) = get(txn, table)? else {
        return Ok(());
    };
    let Some(member) = spec.prefixes.first().cloned() else {
        return Ok(());
    };
    spec.prefixes.push(prefix.clone());
    txn.put(&compaction_key(table), &encode(&spec)?)?;
    txn.extend_family(member, vec![prefix]);
    Ok(())
}
