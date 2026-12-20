//! `ModelStore`: teeno data models (relational, wide-column, document) ke operations, **transaction ke andar**.
//!
//! Store khud state nahi rakhta: har function ko `&mut Txn` (ya `&Txn`) aur `&TableSchema` milta hai. Isliye ek
//! transaction mein alag models ke kai writes (row + uske secondary index entries) ek saath atomic commit hote hain.

use bytes::Bytes;
use serde_json::Value;
use wisedb_txn::Txn;

use crate::catalog::Catalog;
use crate::datum::Datum;
use crate::encoding::{
    decode_datum, decode_datum_desc, decode_key, encode_datum, encode_key_datum, SortOrder,
};
use crate::error::{ModelError, Result};
use crate::keys::{
    doc_key, doc_prefix, index_key, index_prefix, index_value_prefix, prefix_end, row_key,
    row_prefix, vector_key, vector_prefix, wide_cell_key, wide_partition_prefix, wide_prefix,
};
use crate::schema::{DataModel, IndexDef, TableSchema};
use crate::vector::{decode_vector, distance, encode_vector, is_finite};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Wide-column ki ek logical row: clustering key aur uske cells (naam, value), cell-naam ke order mein.
#[derive(Clone, Debug, PartialEq)]
pub struct WideRow {
    /// Clustering key ki values.
    pub clustering: Vec<Datum>,
    /// (column ka naam, value).
    pub cells: Vec<(String, Datum)>,
}

/// Vector search ka ek nateeja.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorHit {
    /// Row ka primary key.
    pub pk: Vec<Datum>,
    /// Query se distance (chhota = nazdeek).
    pub distance: f32,
}

// Max-heap ka item: (distance, pk bytes) ke hisaab se order. pk bytes order-preserving hain, to tie-break wahi hai jo pk order.
struct HeapItem {
    distance: f32,
    pk_bytes: Vec<u8>,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for HeapItem {}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.distance
            .total_cmp(&other.distance)
            .then_with(|| self.pk_bytes.cmp(&other.pk_bytes))
    }
}

/// Teeno models ke operations (stateless; sab kuch `Txn` ke zariye).
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelStore;

fn require(schema: &TableSchema, model: DataModel) -> Result<()> {
    if schema.model == model {
        Ok(())
    } else {
        Err(ModelError::WrongModel(format!(
            "`{}` {:?} hai, {:?} chahiye",
            schema.name, schema.model, model
        )))
    }
}

// `[prefix, prefix_end)` ke saare (key, value), sorted (transaction ki apni likhi hui samet). `limit` tak.
fn scan_prefix(txn: &Txn, prefix: &[u8], limit: Option<usize>) -> Result<Vec<(Bytes, Bytes)>> {
    let end = prefix_end(prefix)
        .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
    let mut out = Vec::new();
    for item in txn.scan(prefix, &end)? {
        if limit.is_some_and(|l| out.len() >= l) {
            break;
        }
        out.push(item?);
    }
    Ok(out)
}

fn encode_row(row: &[Datum]) -> Vec<u8> {
    let mut out = Vec::new();
    for d in row {
        encode_datum(&mut out, d);
    }
    out
}

fn decode_row(bytes: &[u8], n: usize) -> Result<Vec<Datum>> {
    let mut input = bytes;
    let mut row = Vec::with_capacity(n);
    for _ in 0..n {
        row.push(decode_datum(&mut input)?);
    }
    if !input.is_empty() {
        return Err(ModelError::Decode("row ke baad extra bytes".into()));
    }
    Ok(row)
}

// Key columns ke liye values type-check karo (naam `what` error message ke liye).
fn check_key_values(
    schema: &TableSchema,
    cols: &[usize],
    vals: &[Datum],
    what: &str,
) -> Result<()> {
    if cols.len() != vals.len() {
        return Err(ModelError::TypeMismatch(format!(
            "{what}: {} values chahiye, {} mile",
            cols.len(),
            vals.len()
        )));
    }
    for (&c, v) in cols.iter().zip(vals) {
        let col = &schema.columns[c];
        if !col.ty.accepts(v) {
            return Err(ModelError::TypeMismatch(format!(
                "{what}: `{}` ko {:?} chahiye, {} mila",
                col.name,
                col.ty,
                v.type_name()
            )));
        }
    }
    Ok(())
}

fn clustering_order(schema: &TableSchema) -> Vec<SortOrder> {
    (0..schema.clustering_key.len())
        .map(|i| {
            if schema.clustering_desc.get(i).copied().unwrap_or(false) {
                SortOrder::Desc
            } else {
                SortOrder::Asc
            }
        })
        .collect()
}

impl ModelStore {
    // ---------------------------------------------------------------- drop

    /// Table ka sab kuch hatao: rows / wide cells / docs, secondary index entries, vectors, aur schema.
    /// (Bahut badi table par ye ek bada transaction hai: abhi seedha saari keys delete.)
    pub fn drop_table(txn: &mut Txn, schema: &TableSchema) -> Result<()> {
        let mut prefixes = vec![
            row_prefix(schema.id),
            wide_prefix(schema.id),
            doc_prefix(schema.id),
        ];
        prefixes.extend(schema.indexes.iter().map(|ix| index_prefix(ix.id)));
        prefixes.extend(schema.vector_cols.iter().map(|v| vector_prefix(v.index_id)));
        for prefix in prefixes {
            for (key, _) in scan_prefix(txn, &prefix, None)? {
                txn.delete(&key)?;
            }
        }
        txn.delete(&crate::keys::catalog_key(&schema.name))?;
        Ok(())
    }

    // ---------------------------------------------------------------- relational

    /// Nayi row. Primary key pehle se ho to `RowExists`. Secondary indexes usi transaction mein likhe jaate hain.
    pub fn insert_row(txn: &mut Txn, schema: &TableSchema, row: Vec<Datum>) -> Result<()> {
        Self::write_row(txn, schema, row, false)
    }

    /// Row likho: pehle se ho to badal do (purane index entries hat jaate hain).
    pub fn upsert_row(txn: &mut Txn, schema: &TableSchema, row: Vec<Datum>) -> Result<()> {
        Self::write_row(txn, schema, row, true)
    }

    fn write_row(txn: &mut Txn, schema: &TableSchema, row: Vec<Datum>, upsert: bool) -> Result<()> {
        require(schema, DataModel::Relational)?;
        schema.check_row(&row)?;
        let pk: Vec<Datum> = schema.primary_key.iter().map(|&i| row[i].clone()).collect();
        let key = row_key(schema.id, &pk)?;
        if let Some(old) = txn.get(&key)? {
            if !upsert {
                return Err(ModelError::RowExists);
            }
            let old_row = decode_row(&old, schema.columns.len())?;
            for ix in &schema.indexes {
                txn.delete(&index_key(ix.id, &old_row[ix.col], &pk)?)?;
            }
            // Purana vector bhi hatao (naya Null ho sakta hai).
            for vc in &schema.vector_cols {
                txn.delete(&vector_key(vc.index_id, &pk)?)?;
            }
        }
        txn.put(&key, &encode_row(&row))?;
        for ix in &schema.indexes {
            txn.put(&index_key(ix.id, &row[ix.col], &pk)?, b"")?;
        }
        for vc in &schema.vector_cols {
            if let Datum::Vector(v) = &row[vc.col] {
                txn.put(&vector_key(vc.index_id, &pk)?, &encode_vector(v))?;
            }
        }
        Ok(())
    }

    /// Primary key se row.
    pub fn get_row(txn: &Txn, schema: &TableSchema, pk: &[Datum]) -> Result<Option<Vec<Datum>>> {
        require(schema, DataModel::Relational)?;
        check_key_values(schema, &schema.primary_key, pk, "primary key")?;
        txn.get(&row_key(schema.id, pk)?)?
            .map(|bytes| decode_row(&bytes, schema.columns.len()))
            .transpose()
    }

    /// Row hatao (index entries samet). Row thi to `true`.
    pub fn delete_row(txn: &mut Txn, schema: &TableSchema, pk: &[Datum]) -> Result<bool> {
        require(schema, DataModel::Relational)?;
        check_key_values(schema, &schema.primary_key, pk, "primary key")?;
        let key = row_key(schema.id, pk)?;
        let Some(old) = txn.get(&key)? else {
            return Ok(false);
        };
        let old_row = decode_row(&old, schema.columns.len())?;
        for ix in &schema.indexes {
            txn.delete(&index_key(ix.id, &old_row[ix.col], pk)?)?;
        }
        for vc in &schema.vector_cols {
            txn.delete(&vector_key(vc.index_id, pk)?)?;
        }
        txn.delete(&key)?;
        Ok(true)
    }

    /// Table ki rows primary-key ke order mein, `limit` tak.
    pub fn scan_rows(
        txn: &Txn,
        schema: &TableSchema,
        limit: Option<usize>,
    ) -> Result<Vec<Vec<Datum>>> {
        require(schema, DataModel::Relational)?;
        scan_prefix(txn, &row_prefix(schema.id), limit)?
            .into_iter()
            .map(|(_, v)| decode_row(&v, schema.columns.len()))
            .collect()
    }

    /// Naya secondary index: schema update hota hai aur maujooda rows ka backfill bhi, usi transaction mein.
    /// Naya schema lautata hai (use aage ke calls mein istemal karo).
    pub fn create_index(
        txn: &mut Txn,
        table: &str,
        index_name: &str,
        column: &str,
    ) -> Result<TableSchema> {
        let mut schema = Catalog::get_table(txn, table)?
            .ok_or_else(|| ModelError::NotFound(format!("table `{table}`")))?;
        require(&schema, DataModel::Relational)?;
        if schema.indexes.iter().any(|ix| ix.name == index_name) {
            return Err(ModelError::InvalidSchema(format!(
                "index `{index_name}` pehle se hai"
            )));
        }
        let col = schema
            .columns
            .iter()
            .position(|c| c.name == column)
            .ok_or_else(|| ModelError::NotFound(format!("column `{column}`")))?;
        let id = Catalog::next_id(txn)?;
        schema.indexes.push(IndexDef {
            name: index_name.to_string(),
            col,
            id,
        });
        schema.validate()?;
        // Backfill: har maujooda row ki entry.
        for row in Self::scan_rows(txn, &schema, None)? {
            let pk: Vec<Datum> = schema.primary_key.iter().map(|&i| row[i].clone()).collect();
            txn.put(&index_key(id, &row[col], &pk)?, b"")?;
        }
        Catalog::put_schema(txn, &schema)?;
        Ok(schema)
    }

    /// Index se: `column == value` wali saari rows ke **primary keys** (pk order mein). Rows nahi padhta.
    pub fn index_lookup_pks(
        txn: &Txn,
        schema: &TableSchema,
        index_name: &str,
        value: &Datum,
    ) -> Result<Vec<Vec<Datum>>> {
        require(schema, DataModel::Relational)?;
        let ix = schema
            .indexes
            .iter()
            .find(|ix| ix.name == index_name)
            .ok_or_else(|| ModelError::NotFound(format!("index `{index_name}`")))?;
        if !schema.columns[ix.col].ty.accepts(value) && *value != Datum::Null {
            return Err(ModelError::TypeMismatch(format!(
                "index `{index_name}` ke type se value mel nahi khaati"
            )));
        }
        let prefix = index_value_prefix(ix.id, value)?;
        scan_prefix(txn, &prefix, None)?
            .into_iter()
            // key = prefix + enc(pk...)
            .map(|(key, _)| decode_key(&key[prefix.len()..]))
            .collect()
    }

    /// Index se: `column == value` wali saari rows (primary-key order mein).
    pub fn find_by_index(
        txn: &Txn,
        schema: &TableSchema,
        index_name: &str,
        value: &Datum,
    ) -> Result<Vec<Vec<Datum>>> {
        Self::index_lookup_pks(txn, schema, index_name, value)?
            .into_iter()
            .map(|pk| {
                Self::get_row(txn, schema, &pk)?
                    .ok_or_else(|| ModelError::Decode("index entry ki row nahi mili".into()))
            })
            .collect()
    }

    /// Index ka poora key space (sirf testing/inspection ke liye): entries ki ginti.
    #[doc(hidden)]
    pub fn index_entry_count(txn: &Txn, schema: &TableSchema, index_name: &str) -> Result<usize> {
        let ix = schema
            .indexes
            .iter()
            .find(|ix| ix.name == index_name)
            .ok_or_else(|| ModelError::NotFound(format!("index `{index_name}`")))?;
        Ok(scan_prefix(txn, &index_prefix(ix.id), None)?.len())
    }

    // ---------------------------------------------------------------- vector

    /// Brute-force nearest neighbours: `column` ke saare vectors scan karke sabse nazdeek `k`.
    ///
    /// Distance chhota = nazdeek (`vector::distance`). Barabari par primary key ka order. Transaction ki apni
    /// likhi hui rows bhi shaamil. `Null` vectors skip. Query ka dim/finiteness check hota hai.
    /// Memory O(k): max-heap jisme sabse door wala upar rehta hai.
    pub fn vector_search(
        txn: &Txn,
        schema: &TableSchema,
        column: &str,
        query: &[f32],
        k: usize,
    ) -> Result<Vec<VectorHit>> {
        require(schema, DataModel::Relational)?;
        let col = schema
            .columns
            .iter()
            .position(|c| c.name == column)
            .ok_or_else(|| ModelError::NotFound(format!("column `{column}`")))?;
        let vc = schema
            .vector_cols
            .iter()
            .find(|v| v.col == col)
            .ok_or_else(|| ModelError::NotFound(format!("vector column `{column}`")))?;
        if query.len() != usize::from(vc.dim) {
            return Err(ModelError::TypeMismatch(format!(
                "query dim {} hai, {} chahiye",
                query.len(),
                vc.dim
            )));
        }
        if !is_finite(query) {
            return Err(ModelError::TypeMismatch("query mein NaN/infinity".into()));
        }
        if k == 0 {
            return Ok(Vec::new());
        }
        let prefix = vector_prefix(vc.index_id);
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        let mut heap: BinaryHeap<HeapItem> = BinaryHeap::with_capacity(k + 1);
        for item in txn.scan(&prefix, &end)? {
            let (key, value) = item?;
            let v = decode_vector(&value, usize::from(vc.dim))?;
            let cand = HeapItem {
                distance: distance(vc.metric, query, &v),
                pk_bytes: key[prefix.len()..].to_vec(),
            };
            if heap.len() < k {
                heap.push(cand);
            } else if heap.peek().is_some_and(|worst| cand < *worst) {
                heap.pop();
                heap.push(cand);
            }
        }
        // `into_sorted_vec`: ascending = sabse nazdeek pehle.
        heap.into_sorted_vec()
            .into_iter()
            .map(|h| {
                Ok(VectorHit {
                    pk: decode_key(&h.pk_bytes)?,
                    distance: h.distance,
                })
            })
            .collect()
    }

    // ---------------------------------------------------------------- wide column

    // Check karo aur partition + clustering ka key-prefix banao.
    fn wide_row_prefix(
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
    ) -> Result<Vec<u8>> {
        require(schema, DataModel::WideColumn)?;
        check_key_values(schema, &schema.partition_key, partition, "partition key")?;
        check_key_values(schema, &schema.clustering_key, clustering, "clustering key")?;
        let mut out = wide_partition_prefix(schema.id, partition)?;
        for (d, order) in clustering.iter().zip(clustering_order(schema)) {
            encode_key_datum(&mut out, d, order)?;
        }
        Ok(out)
    }

    /// Ek wide row ke cells likho (naam, value). Cell column key column nahi ho sakta; `Null` mana hai (hatane ke liye `delete_wide_row`).
    pub fn put_cells(
        txn: &mut Txn,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
        cells: &[(&str, Datum)],
    ) -> Result<()> {
        Self::wide_row_prefix(schema, partition, clustering)?;
        let order = clustering_order(schema);
        for (name, value) in cells {
            let idx = schema
                .columns
                .iter()
                .position(|c| c.name == *name)
                .ok_or_else(|| ModelError::NotFound(format!("column `{name}`")))?;
            if schema.partition_key.contains(&idx) || schema.clustering_key.contains(&idx) {
                return Err(ModelError::TypeMismatch(format!(
                    "`{name}` key column hai, cell nahi"
                )));
            }
            if !schema.columns[idx].ty.accepts(value) {
                return Err(ModelError::TypeMismatch(format!(
                    "cell `{name}`: {} mila",
                    value.type_name()
                )));
            }
            let key = wide_cell_key(schema.id, partition, clustering, &order, name)?;
            let mut v = Vec::new();
            encode_datum(&mut v, value);
            txn.put(&key, &v)?;
        }
        Ok(())
    }

    /// Ek wide row ke saare cells (cell-naam ke order mein). Khaali = row nahi.
    pub fn get_cells(
        txn: &Txn,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
    ) -> Result<Vec<(String, Datum)>> {
        let prefix = Self::wide_row_prefix(schema, partition, clustering)?;
        let mut cells = Vec::new();
        for (key, value) in scan_prefix(txn, &prefix, None)? {
            let mut rest = &key[prefix.len()..];
            let name = match decode_datum(&mut rest)? {
                Datum::Text(t) if rest.is_empty() => t,
                _ => return Err(ModelError::Decode("cell key ka naam kharab".into())),
            };
            let mut v = &value[..];
            cells.push((name, decode_datum(&mut v)?));
        }
        Ok(cells)
    }

    /// Ek partition ki saari wide rows, clustering order mein (clustering_desc ka dhyan rakhte hue), `limit` rows tak.
    pub fn scan_partition(
        txn: &Txn,
        schema: &TableSchema,
        partition: &[Datum],
        limit: Option<usize>,
    ) -> Result<Vec<WideRow>> {
        require(schema, DataModel::WideColumn)?;
        check_key_values(schema, &schema.partition_key, partition, "partition key")?;
        let prefix = wide_partition_prefix(schema.id, partition)?;
        let order = clustering_order(schema);
        let mut rows: Vec<WideRow> = Vec::new();
        for (key, value) in scan_prefix(txn, &prefix, None)? {
            let mut rest = &key[prefix.len()..];
            let mut clustering = Vec::with_capacity(order.len());
            for o in &order {
                clustering.push(match o {
                    SortOrder::Asc => decode_datum(&mut rest)?,
                    SortOrder::Desc => decode_datum_desc(&mut rest)?,
                });
            }
            let name = match decode_datum(&mut rest)? {
                Datum::Text(t) if rest.is_empty() => t,
                _ => return Err(ModelError::Decode("cell key ka naam kharab".into())),
            };
            let mut v = &value[..];
            let cell = (name, decode_datum(&mut v)?);
            match rows.last_mut() {
                Some(last) if last.clustering == clustering => last.cells.push(cell),
                _ => {
                    // Nayi row: limit ho chuki ho to ruk jao.
                    if limit.is_some_and(|l| rows.len() >= l) {
                        break;
                    }
                    rows.push(WideRow {
                        clustering,
                        cells: vec![cell],
                    });
                }
            }
        }
        Ok(rows)
    }

    /// Ek wide row ke saare cells hatao. Kitne cells hate wo ginti.
    pub fn delete_wide_row(
        txn: &mut Txn,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
    ) -> Result<usize> {
        let prefix = Self::wide_row_prefix(schema, partition, clustering)?;
        let keys: Vec<Bytes> = scan_prefix(txn, &prefix, None)?
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        for k in &keys {
            txn.delete(k)?;
        }
        Ok(keys.len())
    }

    // ---------------------------------------------------------------- document

    /// Document likho (JSON object). `id` key-able hona chahiye. Pehle se ho to badal jaata hai.
    pub fn put_doc(txn: &mut Txn, schema: &TableSchema, id: &Datum, doc: &Value) -> Result<()> {
        require(schema, DataModel::Document)?;
        if !doc.is_object() {
            return Err(ModelError::TypeMismatch(
                "document JSON object hona chahiye".into(),
            ));
        }
        let bytes =
            serde_json::to_vec(doc).map_err(|e| ModelError::Decode(format!("doc encode: {e}")))?;
        txn.put(&doc_key(schema.id, id)?, &bytes)?;
        Ok(())
    }

    /// Document padho.
    pub fn get_doc(txn: &Txn, schema: &TableSchema, id: &Datum) -> Result<Option<Value>> {
        require(schema, DataModel::Document)?;
        txn.get(&doc_key(schema.id, id)?)?
            .map(|b| {
                serde_json::from_slice(&b)
                    .map_err(|e| ModelError::Decode(format!("doc decode: {e}")))
            })
            .transpose()
    }

    /// Document hatao; tha to `true`.
    pub fn delete_doc(txn: &mut Txn, schema: &TableSchema, id: &Datum) -> Result<bool> {
        require(schema, DataModel::Document)?;
        let key = doc_key(schema.id, id)?;
        if txn.get(&key)?.is_none() {
            return Ok(false);
        }
        txn.delete(&key)?;
        Ok(true)
    }

    /// Collection ke documents (id ke order mein), `limit` tak.
    pub fn scan_docs(
        txn: &Txn,
        schema: &TableSchema,
        limit: Option<usize>,
    ) -> Result<Vec<(Datum, Value)>> {
        require(schema, DataModel::Document)?;
        let prefix = doc_prefix(schema.id);
        scan_prefix(txn, &prefix, limit)?
            .into_iter()
            .map(|(k, v)| {
                let ids = decode_key(&k[prefix.len()..])?;
                let id = match <[Datum; 1]>::try_from(ids) {
                    Ok([id]) => id,
                    Err(_) => {
                        return Err(ModelError::Decode("doc key mein ek id honi chahiye".into()))
                    }
                };
                let doc = serde_json::from_slice(&v)
                    .map_err(|e| ModelError::Decode(format!("doc decode: {e}")))?;
                Ok((id, doc))
            })
            .collect()
    }
}
