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
use crate::schema::{ConflictMode, TableSchema};

/// Stored schema ka purana format version (durability, composite/unique index jaise naye fields ke bina).
const SCHEMA_FORMAT_V1: u8 = 1;
/// Version 2: naye fields wala schema (Day 40 `durability`, Day 41 `conflict_mode`, Day 52 index `more`/`desc`/`unique`). Alag version isliye ki
/// purana binary inhe chupchaap ignore na kare, saaf error de.
const SCHEMA_FORMAT_V2: u8 = 2;
/// Version 3 (Day 55): inverted index wala schema. Purana binary entries maintain nahi karta, to use saaf error mile.
const SCHEMA_FORMAT_V3: u8 = 3;
/// Version 4 (Day 60): vector index ka recall target. Purana binary ise ignore karke galat `ef` na chalaye.
const SCHEMA_FORMAT_V4: u8 = 4;
/// Version 5 (Day 62): vector index par quantization. Purana binary ise ignore karke poore f32 RAM mein na rakhe.
const SCHEMA_FORMAT_V5: u8 = 5;
/// Version 6 (Day 63): vector index ka partition column. Purana binary index log mein partition value nahi likhta.
const SCHEMA_FORMAT_V6: u8 = 6;
/// Version 7 (Day 64): IVF vector index. Purana binary iski jagah HNSW graph na bana le.
const SCHEMA_FORMAT_V7: u8 = 7;
/// Version 8 (Day 65): DiskANN vector index. Wahi wajah: purana binary saare vectors RAM mein na le aaye.
const SCHEMA_FORMAT_V8: u8 = 8;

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
        let key = catalog_key(&schema.name);
        // Schema badla: purane snapshot se is table mein likhne wale commit par Conflict paayen (decision 0042).
        txn.guard_update(&key);
        txn.put(&key, &encode_schema(schema)?)?;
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
    // v2 sirf tab jab naya feature ho: baaki schemas purane binary bhi padh sakein.
    let v2 = schema.durability.is_some()
        || schema.conflict_mode == ConflictMode::LastWriterWins
        || schema
            .indexes
            .iter()
            .any(|ix| ix.unique || !ix.more.is_empty() || !ix.desc.is_empty());
    let v4 = schema
        .vector_cols
        .iter()
        .any(|v| v.hnsw.is_some_and(|h| h.recall.is_some()));
    let v5 = schema
        .vector_cols
        .iter()
        .any(|v| v.hnsw.is_some_and(|h| !h.quantization.is_none()));
    let v6 = schema.vector_cols.iter().any(|v| v.partition().is_some());
    let v7 = schema.vector_cols.iter().any(|v| v.ivf().is_some());
    let v8 = schema.vector_cols.iter().any(|v| v.is_disk_ann());
    let mut out = vec![if v8 {
        SCHEMA_FORMAT_V8
    } else if v7 {
        SCHEMA_FORMAT_V7
    } else if v6 {
        SCHEMA_FORMAT_V6
    } else if v5 {
        SCHEMA_FORMAT_V5
    } else if v4 {
        SCHEMA_FORMAT_V4
    } else if !schema.inverted.is_empty() {
        SCHEMA_FORMAT_V3
    } else if v2 {
        SCHEMA_FORMAT_V2
    } else {
        SCHEMA_FORMAT_V1
    }];
    serde_json::to_writer(&mut out, schema)
        .map_err(|e| ModelError::Decode(format!("schema encode: {e}")))?;
    Ok(out)
}

/// Stored bytes se schema. Anjaana version ya kharab JSON par `Decode`.
pub fn decode_schema(bytes: &Bytes) -> Result<TableSchema> {
    match bytes.first() {
        // saare versions ka JSON ek hi struct mein: v1 mein naye fields default ho jaate hain
        Some(&(SCHEMA_FORMAT_V1..=SCHEMA_FORMAT_V8)) => serde_json::from_slice(&bytes[1..])
            .map_err(|e| ModelError::Decode(format!("schema decode: {e}"))),
        Some(v) => Err(ModelError::Decode(format!(
            "anjaana schema format version {v}"
        ))),
        None => Err(ModelError::Decode("schema bytes khaali".into())),
    }
}
