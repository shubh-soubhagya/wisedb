//! `ModelStore`: teeno data models (relational, wide-column, document) ke operations, **transaction ke andar**.
//!
//! Store khud state nahi rakhta: har function ko `&mut Txn` (ya `&Txn`) aur `&TableSchema` milta hai. Isliye ek
//! transaction mein alag models ke kai writes (row + uske secondary index entries) ek saath atomic commit hote hain.

use std::collections::BTreeSet;

use bytes::Bytes;
use serde_json::Value;
use wisedb_txn::Txn;

use crate::catalog::Catalog;
use crate::datum::Datum;
use crate::encoding::{
    decode_datum, decode_datum_desc, decode_key, encode_datum, encode_key, encode_key_datum,
    skip_datum, SortOrder,
};
use crate::error::{ModelError, Result};
use crate::inverted::{normalize, InvertedIndex};
use crate::json_path::JsonPath;
use crate::keys::{
    catalog_key, compaction_key, doc_key, doc_prefix, index_prefix, inverted_prefix, prefix_end,
    row_key, row_prefix, vector_key, vector_prefix, wide_cell_key, wide_partition_prefix,
    wide_prefix,
};
use crate::merge::{check_merge, encode_operand, MergeKind};
use crate::range::{index_entry, KeyRange};
use crate::schema::{ConflictMode, DataModel, IndexDef, TableSchema};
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

// Cells ke lazy stream ko "ek clustering = ek WideRow" mein jodta hai. Agla cell dekhne ke liye `peekable`.
type CellDecoder<'a> = Box<dyn Fn(&Bytes, &Bytes) -> Result<(Vec<Datum>, (String, Datum))> + 'a>;

struct WideGroups<'a, I: Iterator<Item = Result<(Bytes, Bytes)>>> {
    inner: std::iter::Peekable<I>,
    decode: CellDecoder<'a>,
}

impl<I: Iterator<Item = Result<(Bytes, Bytes)>>> Iterator for WideGroups<'_, I> {
    type Item = Result<(Vec<u8>, WideRow)>;

    fn next(&mut self) -> Option<Self::Item> {
        // Pehla cell nayi row shuru karta hai.
        let (key, value) = match self.inner.next()? {
            Ok(kv) => kv,
            Err(e) => return Some(Err(e)),
        };
        let (clustering, cell) = match (self.decode)(&key, &value) {
            Ok(x) => x,
            Err(e) => return Some(Err(e)),
        };
        let mut row = WideRow {
            clustering,
            cells: vec![cell],
        };
        let mut last_key = key.to_vec();
        // Jab tak agla cell isi clustering ka ho, usse row mein jodo.
        loop {
            let same = match self.inner.peek() {
                Some(Ok((k, v))) => match (self.decode)(k, v) {
                    Ok((c, _)) => c == row.clustering,
                    Err(_) => false,
                },
                _ => false,
            };
            if !same {
                break;
            }
            match self.inner.next() {
                Some(Ok((k, v))) => match (self.decode)(&k, &v) {
                    Ok((_, cell)) => {
                        row.cells.push(cell);
                        last_key = k.to_vec();
                    }
                    Err(e) => return Some(Err(e)),
                },
                _ => break,
            }
        }
        Some(Ok((last_key, row)))
    }
}

/// Teeno models ke operations (stateless; sab kuch `Txn` ke zariye).
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelStore;

pub(crate) fn require(schema: &TableSchema, model: DataModel) -> Result<()> {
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

/// Padhi ja chuki row ka buffer wapas scan ko: jo row turant khatam ho gayi (filter mein giri, aggregate mein jud gayi) uska
/// `Vec` agli row ke liye chal jaata hai. Khaali rahe to scan naya buffer banata hai.
pub type Spare = std::rc::Rc<std::cell::Cell<Vec<Datum>>>;

/// Lazy scan ka ek item: `(resume_key, value)`. `resume_key` wo raw storage key hai jiske BAAD se scan dobara shuru ho
/// sakta hai (cursor ka "kahan tak padha" nishaan).
pub type Keyed<'a, T> = Box<dyn Iterator<Item = Result<(Vec<u8>, T)>> + 'a>;

// `[prefix, prefix_end)` ka lazy scan. `after = Some(k)` ho to key `k` ke BAAD se (k khud nahi): `k ++ 0x00` sabse chhoti
// key hai jo `k` se badi ho. Ek bhi row pehle se padhi nahi jaati: iterator sirf maangne par aage badhta hai.
fn scan_prefix_lazy<'a>(
    txn: &'a Txn,
    prefix: &[u8],
    after: Option<&[u8]>,
    // `false`: item ki key khaali ho sakti hai (dekho `Txn::scan_values`).
    keys: bool,
) -> Result<impl Iterator<Item = Result<(Bytes, Bytes)>> + 'a> {
    let end = prefix_end(prefix)
        .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
    let start = match after {
        Some(a) => {
            let mut s = a.to_vec();
            s.push(0);
            // Resume key prefix ke andar hi honi chahiye; baahar ki key se shuru karna cursor ki galti hai.
            if s.as_slice() < prefix {
                prefix.to_vec()
            } else {
                s
            }
        }
        None => prefix.to_vec(),
    };
    let scan = if keys {
        txn.scan(&start, &end)?
    } else {
        txn.scan_values(&start, &end)?
    };
    Ok(scan.map(|item| item.map_err(ModelError::from)))
}

fn encode_row(row: &[Datum]) -> Vec<u8> {
    let mut out = Vec::new();
    for d in row {
        encode_datum(&mut out, d);
    }
    out
}

pub(crate) fn decode_row(bytes: &[u8], n: usize) -> Result<Vec<Datum>> {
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

// `decode_row`, par sirf `wanted[i] == true` wale columns banate hain; baaki `Null` rehte hain (jagah wahi, taaki column
// ka index na badle).
fn decode_row_projected(bytes: &[u8], wanted: &[bool], mut row: Vec<Datum>) -> Result<Vec<Datum>> {
    let mut input = bytes;
    // Purana buffer ho to uski jagah dobara istemal, warna theek utni nayi.
    row.clear();
    row.reserve_exact(wanted.len());
    for &want in wanted {
        row.push(if want {
            decode_datum(&mut input)?
        } else {
            skip_datum(&mut input)?;
            Datum::Null
        });
    }
    // Aakhri columns na bhi chahiye hon tab bhi poori row ka dhancha jaancho (`decode_row` jaisa).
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

// Har write raaste ka pehla kaam: (1) ye commit is table ke schema par nirbhar hai, (2) last-writer-wins table ho to
// is transaction ki is table wali writes par write-write conflict check nahi.
fn prepare_write(txn: &mut Txn, schema: &TableSchema) {
    // Schema mere snapshot ke baad badla (naya index, drop...) to commit Conflict dega. Writers aapas mein nahi takraate.
    txn.guard_shared(&catalog_key(&schema.name));
    if schema.conflict_mode != ConflictMode::LastWriterWins {
        return;
    }
    for prefix in [
        row_prefix(schema.id),
        wide_prefix(schema.id),
        doc_prefix(schema.id),
    ] {
        txn.skip_conflict_check(&prefix);
    }
    for vc in &schema.vector_cols {
        txn.skip_conflict_check(&vector_prefix(vc.index_id));
    }
}

/// Nayi write ki `expire_at`: apna `ttl`, na ho to table ka default; dono na hon to `0` (kabhi nahi). Waqt
/// transaction ka "abhi" hai, taaki Raft ke saare nodes wahi number nikalein.
pub(crate) fn fresh_expiry(txn: &Txn, schema: &TableSchema, ttl: Option<u64>) -> u64 {
    ttl.or(schema.default_ttl_secs)
        .map_or(0, |secs| txn.now().saturating_add(secs))
}

// Partial write (modify) mein key ki expiry: maujooda key apni TTL rakhti hai, nayi key table ka default paati hai.
fn kept_expiry(txn: &Txn, schema: &TableSchema, key: &[u8]) -> Result<u64> {
    Ok(match txn.get_with_expiry(key)? {
        Some((_, expire_at)) => expire_at,
        None => fresh_expiry(txn, schema, None),
    })
}

// Ek row ki saari inverted index keys (JSON column NULL / non-JSON = koi entry nahi).
fn row_inverted_keys(
    schema: &TableSchema,
    row: &[Datum],
    pk: &[Datum],
) -> Result<BTreeSet<Vec<u8>>> {
    let mut out = BTreeSet::new();
    if schema.inverted.is_empty() {
        return Ok(out);
    }
    let pk = encode_key(pk)?;
    for ix in &schema.inverted {
        if let Some(Datum::Json(v)) = ix.col.and_then(|c| row.get(c)) {
            ix.keys_into(v, &pk, &mut out);
        }
    }
    Ok(out)
}

// Ek document ki saari inverted index keys.
fn doc_inverted_keys(schema: &TableSchema, id: &Datum, doc: &Value) -> Result<BTreeSet<Vec<u8>>> {
    let pk = encode_key(std::slice::from_ref(id))?;
    let mut out = BTreeSet::new();
    for ix in &schema.inverted {
        ix.keys_into(doc, &pk, &mut out);
    }
    Ok(out)
}

// Sirf farq likho: jo entries gayi wo delete, jo nayi wo put; jo wahi rahi unhe chhua tak nahi (`rewrite`: TTL badli to
// wahi wali bhi dobara, nayi `expire_at` ke saath). Row ka write khud doc /
// row key par hota hai, to ek row ke do writers wahin takraate hain. Locked row ki entries bhi lock karke (Day 42).
fn write_inverted(
    txn: &mut Txn,
    old: &BTreeSet<Vec<u8>>,
    new: &BTreeSet<Vec<u8>>,
    locked: bool,
    expire_at: u64,
    rewrite: bool,
) -> Result<()> {
    for key in old.difference(new) {
        if locked {
            txn.lock_key(key)?;
        }
        txn.delete(key)?;
    }
    for key in new.iter().filter(|k| rewrite || !old.contains(*k)) {
        if locked {
            txn.lock_key(key)?;
        }
        txn.put_with_expiry(key, &[], expire_at)?;
    }
    Ok(())
}

impl ModelStore {
    // ---------------------------------------------------------------- merge (Day 41)

    /// Relational row par merge changes `(column, op, value)` (bina row padhe). Indexed/key column mana; type schema se
    /// jaancha jaata hai. Row na ho to commit par koi asar nahi.
    pub fn merge_row(
        txn: &mut Txn,
        schema: &TableSchema,
        pk: &[Datum],
        changes: &[(usize, MergeKind, Datum)],
    ) -> Result<()> {
        require(schema, DataModel::Relational)?;
        check_key_values(schema, &schema.primary_key, pk, "primary key")?;
        for (col, kind, value) in changes {
            check_merge(schema, *col, *kind, value)?;
        }
        prepare_write(txn, schema);
        txn.merge(&row_key(schema.id, pk)?, &encode_operand(changes)?)?;
        Ok(())
    }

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
        prefixes.extend(schema.inverted.iter().map(|ix| inverted_prefix(ix.id)));
        for prefix in prefixes {
            for (key, _) in scan_prefix(txn, &prefix, None)? {
                txn.delete(&key)?;
            }
        }
        let key = catalog_key(&schema.name);
        // Drop: jo writer mere snapshot ke baad commit ho gaya uski rows maine nahi dekhi (anaath reh jaati), aur jo
        // baad mein commit kare wo gayab table mein likhta: dono taraf Conflict.
        txn.guard_exclusive(&key);
        txn.delete(&key)?;
        // Column family entry bhi (family khud khaali reh jaati hai; ids dobara use nahi hote).
        let family = compaction_key(&schema.name);
        if txn.get(&family)?.is_some() {
            txn.delete(&family)?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- relational

    /// Nayi row. Primary key pehle se ho to `RowExists`. Secondary indexes usi transaction mein likhe jaate hain.
    pub fn insert_row(txn: &mut Txn, schema: &TableSchema, row: Vec<Datum>) -> Result<()> {
        Self::write_row(txn, schema, row, false, None)
    }

    /// `insert_row`, `ttl` seconds baad expire (`None` = table ka default). Row, secondary / inverted index entries aur
    /// vector sab ek saath expire hote hain.
    pub fn insert_row_with_ttl(
        txn: &mut Txn,
        schema: &TableSchema,
        row: Vec<Datum>,
        ttl: Option<u64>,
    ) -> Result<()> {
        Self::write_row(txn, schema, row, false, ttl)
    }

    /// Row likho: pehle se ho to badal do (purane index entries hat jaate hain). Maujooda row ki TTL bani rehti hai.
    pub fn upsert_row(txn: &mut Txn, schema: &TableSchema, row: Vec<Datum>) -> Result<()> {
        Self::write_row(txn, schema, row, true, None)
    }

    // `ttl` sirf nayi row ke liye (upsert ke saath hamesha `None`).
    fn write_row(
        txn: &mut Txn,
        schema: &TableSchema,
        row: Vec<Datum>,
        upsert: bool,
        ttl: Option<u64>,
    ) -> Result<()> {
        require(schema, DataModel::Relational)?;
        schema.check_row(&row)?;
        prepare_write(txn, schema);
        let pk: Vec<Datum> = schema.primary_key.iter().map(|&i| row[i].clone()).collect();
        let key = row_key(schema.id, &pk)?;
        let old = txn.get_with_expiry(&key)?;
        // Badli gayi row apni TTL rakhti hai; nayi row ko `ttl` / default.
        let expire_at = match &old {
            Some((_, expire_at)) => *expire_at,
            None => fresh_expiry(txn, schema, ttl),
        };
        // Day 42: locked row ke index / vector keys bhi lock karke likho, warna unka conflict check purane snapshot se hota.
        let locked = txn.holds_lock(&key);
        if old.is_some() && !upsert {
            return Err(ModelError::RowExists);
        }
        // Nayi index entries pehle bana lo aur unique jaanch KUCH LIKHNE SE PEHLE: khuli transaction mein fail
        // statement row ko bina unique entry ke adhoora na chhode.
        let mut entries = Vec::with_capacity(schema.indexes.len());
        for ix in &schema.indexes {
            let entry = index_entry(ix, &row, &pk)?;
            // Unique jaanch se PEHLE lock: jaanch abhi ke maalik ko dekhe.
            if locked {
                txn.lock_key(&entry.0)?;
            }
            // unique key mein pk nahi hota: kisi aur pk ki value mili = duplicate. Do concurrent txns yahi key
            // likhte hain, to MVCC write-write conflict doosre ko rok deta hai.
            if ix.unique && !entry.1.is_empty() {
                if let Some(owner) = txn.get(&entry.0)? {
                    if owner != entry.1 {
                        return Err(ModelError::UniqueViolation(ix.name.clone()));
                    }
                }
            }
            entries.push(entry);
        }
        let mut old_terms = BTreeSet::new();
        let new_terms = row_inverted_keys(schema, &row, &pk)?;
        // Row ki TTL badli (purani expire ho chuki thi) to wahi rahi inverted entries bhi dobara likhni hain.
        let mut ttl_changed = false;
        if let Some((old, old_expiry)) = old {
            ttl_changed = old_expiry != expire_at;
            let old_row = decode_row(&old, schema.columns.len())?;
            old_terms = row_inverted_keys(schema, &old_row, &pk)?;
            for ix in &schema.indexes {
                let entry = index_entry(ix, &old_row, &pk)?.0;
                if locked {
                    txn.lock_key(&entry)?;
                }
                txn.delete(&entry)?;
            }
            // Purana vector bhi hatao (naya Null ho sakta hai).
            for vc in &schema.vector_cols {
                let vkey = vector_key(vc.index_id, &pk)?;
                if locked {
                    txn.lock_key(&vkey)?;
                }
                txn.delete(&vkey)?;
            }
        }
        txn.put_with_expiry(&key, &encode_row(&row), expire_at)?;
        write_inverted(txn, &old_terms, &new_terms, locked, expire_at, ttl_changed)?;
        for (k, v) in entries {
            txn.put_with_expiry(&k, &v, expire_at)?;
        }
        for vc in &schema.vector_cols {
            if let Datum::Vector(v) = &row[vc.col] {
                let vkey = vector_key(vc.index_id, &pk)?;
                txn.put_with_expiry(&vkey, &encode_vector(v), expire_at)?;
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
        prepare_write(txn, schema);
        let key = row_key(schema.id, pk)?;
        let Some(old) = txn.get(&key)? else {
            return Ok(false);
        };
        let old_row = decode_row(&old, schema.columns.len())?;
        let locked = txn.holds_lock(&key);
        for ix in &schema.indexes {
            let entry = index_entry(ix, &old_row, pk)?.0;
            if locked {
                txn.lock_key(&entry)?;
            }
            txn.delete(&entry)?;
        }
        for vc in &schema.vector_cols {
            let vkey = vector_key(vc.index_id, pk)?;
            if locked {
                txn.lock_key(&vkey)?;
            }
            txn.delete(&vkey)?;
        }
        let old_terms = row_inverted_keys(schema, &old_row, pk)?;
        write_inverted(txn, &old_terms, &BTreeSet::new(), locked, 0, false)?;
        txn.delete(&key)?;
        Ok(true)
    }

    /// `scan_rows` ka lazy roop: row tabhi decode hoti hai jab iterator se maangi jaaye, to `take(10)` sirf 10 rows
    /// (aur unke blocks) padhta hai. `after` = pichhli row ki resume key (cursor ke liye).
    pub fn scan_rows_iter<'a>(
        txn: &'a Txn,
        schema: &'a TableSchema,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        require(schema, DataModel::Relational)?;
        let rows = Self::scan_rows_projected(txn, schema, after, None, true, Spare::default())?;
        Ok(Box::new(rows))
    }

    /// `scan_rows_iter`, par sirf zaroori kaam: `wanted` ho to jin columns par `false` hai wo decode nahi hote (`Null` aate
    /// hain, jagah wahi). `keys = false` par resume key khaali hoti hai (jise cursor nahi chahiye).
    pub fn scan_rows_projected<'a>(
        txn: &'a Txn,
        schema: &'a TableSchema,
        after: Option<&[u8]>,
        wanted: Option<Vec<bool>>,
        keys: bool,
        spare: Spare,
    ) -> Result<impl Iterator<Item = Result<(Vec<u8>, Vec<Datum>)>> + 'a> {
        require(schema, DataModel::Relational)?;
        let n = schema.columns.len();
        // Mask schema se mel na khaye to galat column `Null` dikhta: pehle hi roko.
        if wanted.as_ref().is_some_and(|w| w.len() != n) {
            return Err(ModelError::Decode("projection mask ki lambai galat".into()));
        }
        let it = scan_prefix_lazy(txn, &row_prefix(schema.id), after, keys)?;
        Ok(it.map(move |item| {
            let (k, v) = item?;
            let row = match &wanted {
                Some(wanted) => decode_row_projected(&v, wanted, spare.take())?,
                None => decode_row(&v, n)?,
            };
            let k = match keys {
                true => k.into(),
                false => Vec::new(),
            };
            Ok((k, row))
        }))
    }

    /// Day 57: rows / documents ki sahi ginti **values decode kiye bina** (relational aur document; `count(*)` ke liye).
    pub fn count_rows(txn: &Txn, schema: &TableSchema) -> Result<usize> {
        let prefix = match schema.model {
            DataModel::Relational => row_prefix(schema.id),
            DataModel::Document => doc_prefix(schema.id),
            // wide-column mein ek row kai cells hai: keys gin-na kaafi nahi
            DataModel::WideColumn => return require(schema, DataModel::Relational).map(|()| 0),
        };
        let mut n = 0;
        for item in scan_prefix_lazy(txn, &prefix, None, false)? {
            item?;
            n += 1;
        }
        Ok(n)
    }

    /// Index se `column == value` (leading column) wali rows, lazy. Resume key = index entry ki key.
    pub fn find_by_index_iter<'a>(
        txn: &'a Txn,
        schema: &'a TableSchema,
        index_name: &str,
        value: &Datum,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        // barabari = ek-value wali range
        let range = KeyRange::equal(vec![value.clone()]);
        Self::scan_index_range_iter(txn, schema, index_name, &range, after)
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

    /// Naya single-column ascending secondary index (dekho `create_index_with`).
    pub fn create_index(
        txn: &mut Txn,
        table: &str,
        index_name: &str,
        column: &str,
    ) -> Result<TableSchema> {
        // purana API: composite wale raste par hi chalta hai
        Self::create_index_with(txn, table, index_name, &[(column, false)], false)
    }

    /// Naya secondary index, ek ya zyada columns par: `columns` = (naam, descending?). Schema update hota hai aur
    /// maujooda rows ka backfill bhi, usi transaction mein. `unique` par maujooda data mein duplicate ho to
    /// `UniqueViolation` aur kuch nahi likha jaata. Naya schema lautata hai (use aage ke calls mein istemal karo).
    pub fn create_index_with(
        txn: &mut Txn,
        table: &str,
        index_name: &str,
        columns: &[(&str, bool)],
        unique: bool,
    ) -> Result<TableSchema> {
        let mut schema = Catalog::get_table(txn, table)?
            .ok_or_else(|| ModelError::NotFound(format!("table `{table}`")))?;
        require(&schema, DataModel::Relational)?;
        // Backfill sirf mere snapshot ki rows dekhta hai: beech mein koi writer commit ho gaya to mera commit Conflict
        // (decision 0042). Ulti disha (writer baad mein) `put_schema` sambhalta hai.
        txn.guard_exclusive(&catalog_key(table));
        if schema.indexes.iter().any(|ix| ix.name == index_name) {
            return Err(ModelError::InvalidSchema(format!(
                "index `{index_name}` pehle se hai"
            )));
        }
        // column naamon ko indices mein
        let mut cols = Vec::with_capacity(columns.len());
        for (column, _) in columns {
            let col = schema
                .columns
                .iter()
                .position(|c| c.name == *column)
                .ok_or_else(|| ModelError::NotFound(format!("column `{column}`")))?;
            cols.push(col);
        }
        let Some((&first, more)) = cols.split_first() else {
            return Err(ModelError::InvalidSchema("index ko column chahiye".into()));
        };
        // sab ascending ho to list khaali rakho (schema purane format mein hi rahe)
        let desc = if columns.iter().any(|(_, d)| *d) {
            columns.iter().map(|(_, d)| *d).collect()
        } else {
            Vec::new()
        };
        let mut ix = IndexDef {
            name: index_name.to_string(),
            col: first,
            id: 0,
            more: more.to_vec(),
            desc,
            unique,
        };
        let rows = Self::scan_rows(txn, &schema, None)?;
        // unique: duplicates ko kuch likhne se pehle dhoondo (null wali entries ki value alag nahi, wo chhoot jaati hain)
        if unique {
            let mut seen = std::collections::HashSet::new();
            for row in &rows {
                let pk: Vec<Datum> = schema.primary_key.iter().map(|&i| row[i].clone()).collect();
                if !seen.insert(index_entry(&ix, row, &pk)?.0) {
                    return Err(ModelError::UniqueViolation(index_name.to_string()));
                }
            }
        }
        ix.id = Catalog::next_id(txn)?;
        schema.indexes.push(ix.clone());
        schema.validate()?;
        // Backfill: har maujooda row ki entry, row wali TTL ke saath.
        for row in rows {
            let pk: Vec<Datum> = schema.primary_key.iter().map(|&i| row[i].clone()).collect();
            let (k, v) = index_entry(&ix, &row, &pk)?;
            let expire_at = kept_expiry(txn, &schema, &row_key(schema.id, &pk)?)?;
            txn.put_with_expiry(&k, &v, expire_at)?;
        }
        Catalog::put_schema(txn, &schema)?;
        // Table ki apni column family ho to index bhi usi mein.
        crate::family::add_prefix(txn, table, index_prefix(ix.id))?;
        Ok(schema)
    }

    /// Naya inverted index (Day 55) aur maujooda data ka backfill, usi transaction mein. Relational table par `column`
    /// (JSON type) zaroori; document collection par `None`. `path` column / document ke andar ka; `None` = saare paths.
    pub fn create_inverted_index(
        txn: &mut Txn,
        table: &str,
        column: Option<&str>,
        path: Option<&JsonPath>,
    ) -> Result<TableSchema> {
        let mut schema = Catalog::get_table(txn, table)?
            .ok_or_else(|| ModelError::NotFound(format!("table `{table}`")))?;
        // Backfill sirf mere snapshot ko dekhta hai (decision 0042, `create_index_with` jaisa).
        txn.guard_exclusive(&catalog_key(table));
        let col = match column {
            Some(name) => Some(
                schema
                    .columns
                    .iter()
                    .position(|c| c.name == name)
                    .ok_or_else(|| ModelError::NotFound(format!("column `{name}`")))?,
            ),
            None => None,
        };
        let ix = InvertedIndex {
            id: Catalog::next_id(txn)?,
            col,
            path: path.map(|p| JsonPath {
                segs: normalize(&p.segs),
            }),
        };
        schema.inverted.push(ix.clone());
        schema.validate()?;
        // Sirf index keys memory mein (poore rows nahi), har row / doc ki apni key ke saath: scan khatam hone ke baad
        // uski TTL padh kar likho.
        let mut entries = Vec::new();
        if schema.model == DataModel::Document {
            for item in Self::scan_docs_iter(txn, &schema, None)? {
                let (key, (id, doc)) = item?;
                let mut keys = BTreeSet::new();
                ix.keys_into(&doc, &encode_key(std::slice::from_ref(&id))?, &mut keys);
                entries.push((key, keys));
            }
        } else {
            for item in Self::scan_rows_iter(txn, &schema, None)? {
                let (key, row) = item?;
                let pk: Vec<Datum> = schema.primary_key.iter().map(|&i| row[i].clone()).collect();
                if let Some(Datum::Json(v)) = ix.col.and_then(|c| row.get(c)) {
                    let mut keys = BTreeSet::new();
                    ix.keys_into(v, &encode_key(&pk)?, &mut keys);
                    entries.push((key, keys));
                }
            }
        }
        for (key, keys) in entries {
            let expire_at = kept_expiry(txn, &schema, &key)?;
            write_inverted(txn, &BTreeSet::new(), &keys, false, expire_at, false)?;
        }
        Catalog::put_schema(txn, &schema)?;
        // Table ki apni column family ho to inverted index bhi usi mein (secondary index jaisa).
        crate::family::add_prefix(txn, table, inverted_prefix(ix.id))?;
        Ok(schema)
    }

    /// Index se: `column == value` wali saari rows ke **primary keys** (pk order mein). Rows nahi padhta.
    pub fn index_lookup_pks(
        txn: &Txn,
        schema: &TableSchema,
        index_name: &str,
        value: &Datum,
    ) -> Result<Vec<Vec<Datum>>> {
        let range = KeyRange::equal(vec![value.clone()]);
        let mut pks = Self::index_range_pks(txn, schema, index_name, &range)?;
        // composite index ka order (col2, ..., pk) hota hai: wada pk order ka hai, to sort
        pks.sort();
        Ok(pks)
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
        Self::write_cells(txn, schema, partition, clustering, cells, None)
    }

    /// `put_cells` ka insert roop: diye gaye har cell ki TTL dobara `ttl` (`None` = table ka default) se tay hoti hai.
    pub fn put_cells_with_ttl(
        txn: &mut Txn,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
        cells: &[(&str, Datum)],
        ttl: Option<u64>,
    ) -> Result<()> {
        Self::write_cells(txn, schema, partition, clustering, cells, Some(ttl))
    }

    // `fresh = None`: partial write, maujooda cell apni TTL rakhta hai.
    fn write_cells(
        txn: &mut Txn,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
        cells: &[(&str, Datum)],
        fresh: Option<Option<u64>>,
    ) -> Result<()> {
        Self::wide_row_prefix(schema, partition, clustering)?;
        prepare_write(txn, schema);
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
            let expire_at = match fresh {
                Some(ttl) => fresh_expiry(txn, schema, ttl),
                None => kept_expiry(txn, schema, &key)?,
            };
            txn.put_with_expiry(&key, &v, expire_at)?;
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

    /// `scan_partition` ka lazy roop: ek partition ki rows clustering order mein, ek-ek karke. Resume key = us row ke
    /// AAKHRI cell ki key (agli row ka pehla cell uske baad hi aata hai). `after` ke baad se shuru karne par adhoori
    /// row nahi milti, kyunki resume key hamesha poori row ke baad ki hoti hai.
    pub fn scan_partition_iter<'a>(
        txn: &'a Txn,
        schema: &'a TableSchema,
        partition: &[Datum],
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, WideRow>> {
        require(schema, DataModel::WideColumn)?;
        check_key_values(schema, &schema.partition_key, partition, "partition key")?;
        let prefix = wide_partition_prefix(schema.id, partition)?;
        let order = clustering_order(schema);
        let plen = prefix.len();
        let inner = scan_prefix_lazy(txn, &prefix, after, true)?;
        // Ek cell ki key/value ko (clustering, (naam, value)) mein todne wala.
        let decode = move |key: &Bytes, value: &Bytes| -> Result<(Vec<Datum>, (String, Datum))> {
            let mut rest = &key[plen..];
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
            Ok((clustering, (name, decode_datum(&mut v)?)))
        };
        Ok(Box::new(WideGroups {
            inner: inner.peekable(),
            decode: Box::new(decode),
        }))
    }

    /// Ek wide row ke saare cells hatao. Kitne cells hate wo ginti.
    pub fn delete_wide_row(
        txn: &mut Txn,
        schema: &TableSchema,
        partition: &[Datum],
        clustering: &[Datum],
    ) -> Result<usize> {
        prepare_write(txn, schema);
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
        Self::write_doc(txn, schema, id, doc, None)
    }

    /// `put_doc` ka insert roop: TTL dobara `ttl` (`None` = table ka default) se tay hoti hai, pehle doc tha ya nahi.
    pub fn put_doc_with_ttl(
        txn: &mut Txn,
        schema: &TableSchema,
        id: &Datum,
        doc: &Value,
        ttl: Option<u64>,
    ) -> Result<()> {
        Self::write_doc(txn, schema, id, doc, Some(ttl))
    }

    // `fresh = None`: badlav, maujooda doc apni TTL rakhta hai.
    fn write_doc(
        txn: &mut Txn,
        schema: &TableSchema,
        id: &Datum,
        doc: &Value,
        fresh: Option<Option<u64>>,
    ) -> Result<()> {
        prepare_write(txn, schema);
        require(schema, DataModel::Document)?;
        if !doc.is_object() {
            return Err(ModelError::TypeMismatch(
                "document JSON object hona chahiye".into(),
            ));
        }
        let bytes =
            serde_json::to_vec(doc).map_err(|e| ModelError::Decode(format!("doc encode: {e}")))?;
        let key = doc_key(schema.id, id)?;
        let expire_at = match fresh {
            Some(ttl) => fresh_expiry(txn, schema, ttl),
            None => kept_expiry(txn, schema, &key)?,
        };
        // Index ho tabhi purana doc padho (bina index write pehle jaisa blind put).
        if !schema.inverted.is_empty() {
            let old = match Self::get_doc(txn, schema, id)? {
                Some(old) => doc_inverted_keys(schema, id, &old)?,
                None => BTreeSet::new(),
            };
            let new = doc_inverted_keys(schema, id, doc)?;
            // TTL badli to wahi rahi entries bhi nayi `expire_at` ke saath.
            let ttl_changed = txn
                .get_with_expiry(&key)?
                .is_some_and(|(_, old)| old != expire_at);
            write_inverted(
                txn,
                &old,
                &new,
                txn.holds_lock(&key),
                expire_at,
                ttl_changed,
            )?;
        }
        txn.put_with_expiry(&key, &bytes, expire_at)?;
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
        prepare_write(txn, schema);
        require(schema, DataModel::Document)?;
        let key = doc_key(schema.id, id)?;
        if txn.get(&key)?.is_none() {
            return Ok(false);
        }
        if !schema.inverted.is_empty() {
            if let Some(old) = Self::get_doc(txn, schema, id)? {
                let old = doc_inverted_keys(schema, id, &old)?;
                write_inverted(txn, &old, &BTreeSet::new(), txn.holds_lock(&key), 0, false)?;
            }
        }
        txn.delete(&key)?;
        Ok(true)
    }

    /// `scan_docs` ka lazy roop (dekho `scan_rows_iter`).
    pub fn scan_docs_iter<'a>(
        txn: &'a Txn,
        schema: &'a TableSchema,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, (Datum, Value)>> {
        require(schema, DataModel::Document)?;
        let prefix = doc_prefix(schema.id);
        let plen = prefix.len();
        let it = scan_prefix_lazy(txn, &prefix, after, true)?;
        Ok(Box::new(it.map(move |item| {
            let (k, v) = item?;
            let ids = decode_key(&k[plen..])?;
            let id = match <[Datum; 1]>::try_from(ids) {
                Ok([id]) => id,
                Err(_) => return Err(ModelError::Decode("doc key mein ek id honi chahiye".into())),
            };
            let doc = serde_json::from_slice(&v)
                .map_err(|e| ModelError::Decode(format!("doc decode: {e}")))?;
            Ok((k.to_vec(), (id, doc)))
        })))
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
