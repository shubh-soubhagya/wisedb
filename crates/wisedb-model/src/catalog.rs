//! Catalog: table schemas ko storage mein rakhna, **transaction ke andar**.
//!
//! Schema `01 "tbl" enc(name)` key par rakha jaata hai. Value: `format version (1B)` + JSON bytes. (Plan ne bincode kaha
//! tha; bincode project band ho chuka hai, aur schema chhota hai, to debug karne layak JSON chuna. Version byte se
//! baad mein format badla ja sakta hai.)
//!
//! Table id ek counter key se aate hain. Do transactions ek saath table banayein to dono counter likhte hain, to
//! Snapshot Isolation ka write conflict ek ko rok deta hai (retry par naya id): koi id dohrata nahi.

use bytes::Bytes;
use wisedb_txn::Txn;

use crate::error::{ModelError, Result};
use crate::keys::{catalog_key, table_id_seq_key};
use crate::schema::TableSchema;

/// Stored schema ka format version: durability ke bina wala (purana; aaj bhi isi mein likhte hain jab level na ho).
const SCHEMA_FORMAT_V1: u8 = 1;
/// Day 40: `durability` wala schema. Alag version isliye ki purana binary ise chupchaap padh kar table ka `Strict` wada
/// gira na de, balki saaf error de.
const SCHEMA_FORMAT_V2: u8 = 2;

/// Catalog operations (state nahi: sab kuch transaction ke zariye storage mein).
#[derive(Debug, Clone, Copy, Default)]
pub struct Catalog;

impl Catalog {
    /// Nayi table banata hai: schema validate, naam unique check, id baanto, schema likho. Id samet schema lautata hai.
    ///
    /// Transaction commit hone par hi table dikhti hai. Naam pehle se ho to `TableExists`.
    pub fn create_table(txn: &mut Txn, mut schema: TableSchema) -> Result<TableSchema> {
        schema.validate()?;
        if txn.get(&catalog_key(&schema.name))?.is_some() {
            return Err(ModelError::TableExists(schema.name));
        }
        schema.id = Self::next_id(txn)?;
        for vc in &mut schema.vector_cols {
            vc.index_id = Self::next_id(txn)?;
        }
        Self::put_schema(txn, &schema)?;
        Ok(schema)
    }

    /// Agla id (table ya index ke liye): counter padho aur badhao. Conflict par SI ek ko rok deta hai.
    pub(crate) fn next_id(txn: &mut Txn) -> Result<u32> {
        let seq_key = table_id_seq_key();
        let current = match txn.get(&seq_key)? {
            None => 0,
            Some(bytes) => {
                let raw: [u8; 4] = bytes[..]
                    .try_into()
                    .map_err(|_| ModelError::Decode("id counter 4 bytes ka nahi".into()))?;
                u32::from_be_bytes(raw)
            }
        };
        let id = current
            .checked_add(1)
            .ok_or_else(|| ModelError::InvalidSchema("ids khatam".into()))?;
        txn.put(&seq_key, &id.to_be_bytes())?;
        Ok(id)
    }

    /// Schema (naya ya badla hua) likho.
    pub(crate) fn put_schema(txn: &mut Txn, schema: &TableSchema) -> Result<()> {
        txn.put(&catalog_key(&schema.name), &encode_schema(schema)?)?;
        Ok(())
    }

    /// `name` ka schema (transaction ke snapshot + apni likhi hui se).
    pub fn get_table(txn: &Txn, name: &str) -> Result<Option<TableSchema>> {
        txn.get(&catalog_key(name))?
            .map(|bytes| decode_schema(&bytes))
            .transpose()
    }
}

/// Schema ko stored bytes mein (version + JSON).
pub fn encode_schema(schema: &TableSchema) -> Result<Vec<u8>> {
    // Level na ho to bytes pehle jaise hi (v1).
    let format = if schema.durability.is_some() {
        SCHEMA_FORMAT_V2
    } else {
        SCHEMA_FORMAT_V1
    };
    let mut out = vec![format];
    serde_json::to_writer(&mut out, schema)
        .map_err(|e| ModelError::Decode(format!("schema encode: {e}")))?;
    Ok(out)
}

/// Stored bytes se schema. Anjaana version ya kharab JSON par `Decode`.
pub fn decode_schema(bytes: &Bytes) -> Result<TableSchema> {
    match bytes.first() {
        Some(&SCHEMA_FORMAT_V1 | &SCHEMA_FORMAT_V2) => serde_json::from_slice(&bytes[1..])
            .map_err(|e| ModelError::Decode(format!("schema decode: {e}"))),
        Some(v) => Err(ModelError::Decode(format!(
            "anjaana schema format version {v}"
        ))),
        None => Err(ModelError::Decode("schema bytes khaali".into())),
    }
}
