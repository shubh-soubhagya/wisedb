//! Saare data models ke liye ek key scheme. Pehla byte batata hai ye kis tarah ki key hai, phir order-preserving
//! encoded hisse, taaki ek table/collection/index ki keys ek saath padi hon aur prefix range scan se mil jaayein.
//!
//! | Kind | Key | Value |
//! |---|---|---|
//! | Catalog | `01 "tbl" enc(name)` | TableSchema |
//! | Table stats | `01 "stat" table_id` | version + JSON TableStats |
//! | Catalog seq | `01 "seq" enc("table_id")` | next table id (u32 BE) |
//! | Row | `02 table_id(u32 BE) enc(pk...)` | encoded row |
//! | Wide cell | `03 table_id enc(partition...) enc(clustering...) enc(col)` | datum |
//! | Document | `04 coll_id enc(doc_id)` | JSON bytes |
//! | Secondary index | `05 index_id enc(col_val) enc(pk...)` | (khaali) |
//! | Vector | `06 index_id enc(pk...)` | f32 bytes |
//! | HNSW graph | `07 index_id node_id(u64 BE) layer(u16 BE)` | neighbour list |
//! | Inverted index | `08 index_id enc(path) enc(value) enc(pk...)` | (khaali) |
//!
//! Ids fixed-width big-endian hain (order bachta hai, aur prefix-free).

use crate::datum::Datum;
use crate::encoding::{encode_datum, encode_key, encode_key_datum, SortOrder};
use crate::error::Result;

/// Key ka pehla byte.
pub mod kind {
    /// Catalog (schemas, id counters).
    pub const CATALOG: u8 = 0x01;
    /// Relational row.
    pub const ROW: u8 = 0x02;
    /// Wide-column cell.
    pub const WIDE_CELL: u8 = 0x03;
    /// Document.
    pub const DOCUMENT: u8 = 0x04;
    /// Secondary index entry.
    pub const SECONDARY_INDEX: u8 = 0x05;
    /// Vector.
    pub const VECTOR: u8 = 0x06;
    /// HNSW graph node.
    pub const HNSW: u8 = 0x07;
    /// Inverted index entry (Day 55, JSON ke andar ki values).
    pub const INVERTED: u8 = 0x08;
    /// Raw key-value (user ke seedhe get/put; model keys se alag namespace).
    pub const KV: u8 = 0x10;
}

fn start(kind: u8, id: u32) -> Vec<u8> {
    let mut out = vec![kind];
    out.extend_from_slice(&id.to_be_bytes());
    out
}

/// Sabhi schemas ka prefix (catalog scan ke liye).
pub fn catalog_prefix() -> Vec<u8> {
    let mut out = vec![kind::CATALOG];
    out.extend_from_slice(b"tbl");
    out
}

/// `name` naam ki table ka schema-key.
pub fn catalog_key(name: &str) -> Vec<u8> {
    let mut out = catalog_prefix();
    // Naam ko text datum ki tarah encode: boundary saaf, order bachta hai.
    encode_datum(&mut out, &Datum::Text(name.to_string()));
    out
}

/// Column family wali table ki entry ka prefix (Day 49): `01 "cmp" enc(name)`. Catalog ke data range mein, to Raft
/// snapshot mein bhi jaata hai.
pub fn compaction_prefix() -> Vec<u8> {
    let mut out = vec![kind::CATALOG];
    out.extend_from_slice(b"cmp");
    out
}

/// `name` naam ki table ki column family entry.
pub fn compaction_key(name: &str) -> Vec<u8> {
    let mut out = compaction_prefix();
    encode_datum(&mut out, &Datum::Text(name.to_string()));
    out
}

/// Table id counter ki key.
pub fn table_id_seq_key() -> Vec<u8> {
    let mut out = vec![kind::CATALOG];
    out.extend_from_slice(b"seq");
    encode_datum(&mut out, &Datum::Text("table_id".into()));
    out
}

/// Table ke statistics ki key (Day 56): `01 "stat" table_id`. Catalog ke range mein, to Raft snapshot mein bhi.
pub fn stats_key(table_id: u32) -> Vec<u8> {
    let mut out = vec![kind::CATALOG];
    out.extend_from_slice(b"stat");
    out.extend_from_slice(&table_id.to_be_bytes());
    out
}

/// Table ki saari rows ka prefix.
pub fn row_prefix(table_id: u32) -> Vec<u8> {
    start(kind::ROW, table_id)
}

/// Ek row ki key (`pk` datums key-able hone chahiye).
pub fn row_key(table_id: u32, pk: &[Datum]) -> Result<Vec<u8>> {
    let mut out = row_prefix(table_id);
    out.extend_from_slice(&encode_key(pk)?);
    Ok(out)
}

/// Table ki saari wide cells ka prefix.
pub fn wide_prefix(table_id: u32) -> Vec<u8> {
    start(kind::WIDE_CELL, table_id)
}

/// Ek partition ki saari cells ka prefix.
pub fn wide_partition_prefix(table_id: u32, partition: &[Datum]) -> Result<Vec<u8>> {
    let mut out = wide_prefix(table_id);
    out.extend_from_slice(&encode_key(partition)?);
    Ok(out)
}

/// Ek cell ki key. `clustering_order` har clustering column ki disha (khaali = sab ascending).
pub fn wide_cell_key(
    table_id: u32,
    partition: &[Datum],
    clustering: &[Datum],
    clustering_order: &[SortOrder],
    col: &str,
) -> Result<Vec<u8>> {
    let mut out = wide_partition_prefix(table_id, partition)?;
    for (i, d) in clustering.iter().enumerate() {
        let order = clustering_order.get(i).copied().unwrap_or(SortOrder::Asc);
        encode_key_datum(&mut out, d, order)?;
    }
    encode_datum(&mut out, &Datum::Text(col.to_string()));
    Ok(out)
}

/// Collection ke saare documents ka prefix.
pub fn doc_prefix(coll_id: u32) -> Vec<u8> {
    start(kind::DOCUMENT, coll_id)
}

/// Ek document ki key.
pub fn doc_key(coll_id: u32, id: &Datum) -> Result<Vec<u8>> {
    let mut out = doc_prefix(coll_id);
    encode_key_datum(&mut out, id, SortOrder::Asc)?;
    Ok(out)
}

/// Index ki saari entries ka prefix.
pub fn index_prefix(index_id: u32) -> Vec<u8> {
    start(kind::SECONDARY_INDEX, index_id)
}

/// Index entry: `col_val` ke baad `pk`, taaki ek value ki saari rows ek saath aayein aur har entry alag key ho.
pub fn index_key(index_id: u32, col_val: &Datum, pk: &[Datum]) -> Result<Vec<u8>> {
    let mut out = index_prefix(index_id);
    encode_key_datum(&mut out, col_val, SortOrder::Asc)?;
    out.extend_from_slice(&encode_key(pk)?);
    Ok(out)
}

/// Ek `col_val` wali saari index entries ka prefix.
pub fn index_value_prefix(index_id: u32, col_val: &Datum) -> Result<Vec<u8>> {
    let mut out = index_prefix(index_id);
    encode_key_datum(&mut out, col_val, SortOrder::Asc)?;
    Ok(out)
}

/// Composite index ka prefix: `index_prefix ++ enc(v1) ++ enc(v2) ...`, har value apne column ki disha mein.
/// `values` index ke pehle `values.len()` columns ke liye hain (poori key ya sirf prefix).
pub fn index_values_prefix(index_id: u32, values: &[(&Datum, SortOrder)]) -> Result<Vec<u8>> {
    // pehle index ka apna namespace
    let mut out = index_prefix(index_id);
    for (d, order) in values {
        // har datum prefix-free hai, to jodne se tuple ka order bachta hai
        encode_key_datum(&mut out, d, *order)?;
    }
    Ok(out)
}

/// Inverted index ki saari entries ka prefix.
pub fn inverted_prefix(index_id: u32) -> Vec<u8> {
    start(kind::INVERTED, index_id)
}

/// Vector index ki saari entries ka prefix.
pub fn vector_prefix(index_id: u32) -> Vec<u8> {
    start(kind::VECTOR, index_id)
}

/// Ek vector ki key.
pub fn vector_key(index_id: u32, pk: &[Datum]) -> Result<Vec<u8>> {
    let mut out = vector_prefix(index_id);
    out.extend_from_slice(&encode_key(pk)?);
    Ok(out)
}

/// HNSW graph ke node (aur layer) ki key.
pub fn hnsw_key(index_id: u32, node_id: u64, layer: u16) -> Vec<u8> {
    let mut out = start(kind::HNSW, index_id);
    out.extend_from_slice(&node_id.to_be_bytes());
    out.extend_from_slice(&layer.to_be_bytes());
    out
}

/// `prefix` se shuru hone wali saari keys ke baad ki sabse chhoti key (range scan ka exclusive end).
/// Prefix poora `0xFF...` ho to `None` (koi upper bound nahi).
pub fn prefix_end(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut end = prefix.to_vec();
    while let Some(last) = end.pop() {
        if last != 0xFF {
            end.push(last + 1);
            return Some(end);
        }
    }
    None
}

/// Model data ke key range ka (exclusive) ant: `0x00..DATA_END`. Isse upar ke prefixes (Raft meta wagairah) data nahi hain.
pub const DATA_END: u8 = 0x20;

/// ANN index log ka prefix (`0xF1 ++ index_id`): asli key `prefix ++ commit_ts (8 BE) ++ enc(pk)`. Model data ke range
/// (`0x00..DATA_END`) se bahar hai: ye har node ka apna kaam-chalau log hai, Raft snapshot mein nahi jaata.
pub fn ann_log_prefix(index_id: u32) -> Vec<u8> {
    let mut k = vec![0xF1];
    k.extend_from_slice(&index_id.to_be_bytes());
    k
}

/// Meta key (`0xF2 ++ name`): model data ke range se bahar, atomic commit mein model ke saath likhi ja sakti hai.
pub fn meta_key(name: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(1 + name.len());
    k.push(0xF2);
    k.extend_from_slice(name);
    k
}

/// Raw key-value ki key: `10 ++ user_key`.
pub fn kv_key(user_key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + user_key.len());
    out.push(kind::KV);
    out.extend_from_slice(user_key);
    out
}
