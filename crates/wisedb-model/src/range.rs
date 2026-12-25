//! Ordered key space (primary key ya secondary index) par **range scan** (Day 52).
//!
//! Key = `prefix ++ enc(col1) ++ enc(col2) ++ ...`, aur har encoding order-preserving + prefix-free hai. Isliye "pehle
//! kuch columns barabar, agle column par range" hamesha keys ka **ek lagataar tukda** `[start, end)` hota hai:
//! Descending column ke bytes ulte hain, to uski value ki lower bound bytes ki upper bound ban jaati hai.

use wisedb_txn::Txn;

use crate::datum::Datum;
use crate::encoding::{decode_datum, decode_datum_desc, decode_key, encode_key, SortOrder};
use crate::error::{ModelError, Result};
use crate::keys::{index_values_prefix, prefix_end, row_key, row_prefix};
use crate::schema::{DataModel, IndexDef, TableSchema};
use crate::store::{decode_row, require, Keyed, ModelStore};

/// Range ki ek seema: value aur "value khud shaamil hai?".
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    /// Seema ki value.
    pub value: Datum,
    /// `true` = `<=` / `>=`, `false` = `<` / `>`.
    pub inclusive: bool,
}

/// Key columns par seema: pehle `eq.len()` columns barabar, aur (chahe to) **agle** column par `lower` / `upper`.
/// Bounds hamesha **value** ke hisaab se hain (column descending ho tab bhi); bytes mein palatna andar hota hai.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyRange {
    /// Leading columns ki barabar values.
    pub eq: Vec<Datum>,
    /// Agle column ki neeche wali seema.
    pub lower: Option<Bound>,
    /// Agle column ki upar wali seema.
    pub upper: Option<Bound>,
}

impl KeyRange {
    /// Sirf barabari (prefix scan); khaali list = poora key space.
    pub fn equal(eq: Vec<Datum>) -> Self {
        Self {
            eq,
            lower: None,
            upper: None,
        }
    }

    // `[start, end)` bytes. `base` = key space ka prefix, `orders` = uske columns ki dishaayein.
    fn bytes(&self, base: Vec<u8>, orders: &[SortOrder]) -> Result<(Vec<u8>, Vec<u8>)> {
        // prefix ka upper bound (kind byte 0xFF nahi hota, to hamesha milta hai)
        let end_of = |k: &[u8]| {
            prefix_end(k).ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))
        };
        let ranged = usize::from(self.lower.is_some() || self.upper.is_some());
        if self.eq.len() + ranged > orders.len() {
            return Err(ModelError::TypeMismatch(
                "range mein key columns se zyada values".into(),
            ));
        }
        let mut prefix = base;
        for (d, order) in self.eq.iter().zip(orders) {
            crate::encoding::encode_key_datum(&mut prefix, d, *order)?;
        }
        // bina range wale column ke: poora prefix
        let Some(&order) = orders.get(self.eq.len()).filter(|_| ranged == 1) else {
            let end = end_of(&prefix)?;
            return Ok((prefix, end));
        };
        // ascending: value order = byte order; descending: seemayein aapas mein badal jaati hain
        let (low, high) = match order {
            SortOrder::Asc => (&self.lower, &self.upper),
            SortOrder::Desc => (&self.upper, &self.lower),
        };
        let at = |b: &Bound| -> Result<Vec<u8>> {
            let mut k = prefix.clone();
            crate::encoding::encode_key_datum(&mut k, &b.value, order)?;
            Ok(k)
        };
        let start = match low {
            // exclusive: is value se shuru hone wali SAARI keys ke baad
            Some(b) if !b.inclusive => end_of(&at(b)?)?,
            Some(b) => at(b)?,
            None => prefix.clone(),
        };
        let end = match high {
            // inclusive: is value wali saari keys shaamil
            Some(b) if b.inclusive => end_of(&at(b)?)?,
            Some(b) => at(b)?,
            None => end_of(&prefix)?,
        };
        Ok((start, end))
    }
}

// Ek row ki index entry: (key, value). Non-unique: key mein pk, value khaali. Unique: key mein pk NAHI, value = pk
// (isliye duplicate value = wahi key). Unique mein koi column Null ho to non-unique jaisi key (kai Null chalte hain,
// Postgres jaisa), par value phir bhi khaali.
pub(crate) fn index_entry(
    ix: &IndexDef,
    row: &[Datum],
    pk: &[Datum],
) -> Result<(Vec<u8>, Vec<u8>)> {
    let cols = ix.columns();
    let values: Vec<(&Datum, SortOrder)> = cols
        .iter()
        .enumerate()
        .map(|(i, &c)| (&row[c], ix.order(i)))
        .collect();
    let mut key = index_values_prefix(ix.id, &values)?;
    let pk = encode_key(pk)?;
    if ix.unique && values.iter().all(|(d, _)| **d != Datum::Null) {
        return Ok((key, pk));
    }
    key.extend_from_slice(&pk);
    Ok((key, Vec::new()))
}

// Index entry se pk: unique entry ki value mein, baaki mein key ke columns ke baad.
fn entry_pk(ix: &IndexDef, skip: usize, key: &[u8], value: &[u8]) -> Result<Vec<Datum>> {
    if !value.is_empty() {
        return decode_key(value);
    }
    let mut rest = key
        .get(skip..)
        .ok_or_else(|| ModelError::Decode("index key chhoti hai".into()))?;
    // har index column ko uski disha ke hisaab se paar karo
    for i in 0..ix.columns().len() {
        match ix.order(i) {
            SortOrder::Asc => decode_datum(&mut rest)?,
            SortOrder::Desc => decode_datum_desc(&mut rest)?,
        };
    }
    decode_key(rest)
}

// Range ki har value apne column ke type ki ho (Null chalta hai: index mein Null bhi rakha jaata hai).
fn check_range(schema: &TableSchema, cols: &[usize], range: &KeyRange) -> Result<()> {
    let bounds = [&range.lower, &range.upper];
    let values = range.eq.iter().enumerate().chain(
        bounds
            .into_iter()
            .flatten()
            .map(|b| (range.eq.len(), &b.value)),
    );
    for (i, v) in values {
        let col = cols.get(i).and_then(|&c| schema.columns.get(c));
        let Some(col) = col else {
            return Err(ModelError::TypeMismatch(
                "range mein key columns se zyada values".into(),
            ));
        };
        if *v != Datum::Null && !col.ty.accepts(v) {
            return Err(ModelError::TypeMismatch(format!(
                "range: `{}` ko {:?} chahiye, {} mila",
                col.name,
                col.ty,
                v.type_name()
            )));
        }
    }
    Ok(())
}

// Lazy scan `[start, end)`; `after` = pichhli entry ki key, uske BAAD se. Khaali / ulti range = kuch nahi.
type Pairs<'a> = Box<dyn Iterator<Item = Result<(bytes::Bytes, bytes::Bytes)>> + 'a>;

fn scan_bytes<'a>(
    txn: &'a Txn,
    mut start: Vec<u8>,
    end: &[u8],
    after: Option<&[u8]>,
) -> Result<Pairs<'a>> {
    if let Some(a) = after {
        // `a ++ 0x00` = `a` se badi sabse chhoti key
        let mut next = a.to_vec();
        next.push(0);
        start = start.max(next);
    }
    if start.as_slice() >= end {
        return Ok(Box::new(std::iter::empty()));
    }
    Ok(Box::new(
        txn.scan(&start, end)?
            .map(|item| item.map_err(ModelError::from)),
    ))
}

fn find_index<'a>(schema: &'a TableSchema, name: &str) -> Result<&'a IndexDef> {
    schema
        .indexes
        .iter()
        .find(|ix| ix.name == name)
        .ok_or_else(|| ModelError::NotFound(format!("index `{name}`")))
}

// Index range ki (entry key, pk) pairs, lazy. Rows nahi padhta.
fn index_entries<'a>(
    txn: &'a Txn,
    schema: &'a TableSchema,
    index_name: &str,
    range: &KeyRange,
    after: Option<&[u8]>,
) -> Result<Keyed<'a, Vec<Datum>>> {
    require(schema, DataModel::Relational)?;
    let ix = find_index(schema, index_name)?;
    let cols = ix.columns();
    check_range(schema, &cols, range)?;
    let orders: Vec<SortOrder> = (0..cols.len()).map(|i| ix.order(i)).collect();
    let base = index_values_prefix(ix.id, &[])?;
    let skip = base.len();
    let (start, end) = range.bytes(base, &orders)?;
    let locked = locked_entries(txn, schema, ix, &start, &end, after)?;
    let it = scan_bytes(txn, start, &end, after)?;
    let snapshot = it.map(move |item| {
        let (key, value) = item?;
        Ok((key.to_vec(), entry_pk(ix, skip, &key, &value)?))
    });
    let Some(locked) = locked else {
        return Ok(Box::new(snapshot));
    };
    // Locked rows ki snapshot wali entries purani ho sakti hain: unhe chhodo, unki jagah `locked` wali.
    let mut snapshot = snapshot
        .filter(move |item: &Result<(Vec<u8>, Vec<Datum>)>| match item {
            Ok((_, pk)) => !row_key(schema.id, pk).is_ok_and(|k| txn.holds_lock(&k)),
            Err(_) => true,
        })
        .peekable();
    let mut locked = locked.into_iter().peekable();
    // Dono sorted hain: chhoti key pehle, to index order bana rehta hai.
    Ok(Box::new(std::iter::from_fn(move || {
        let take_locked = match (snapshot.peek(), locked.peek()) {
            (Some(Ok((a, _))), Some((b, _))) => b < a,
            (None, Some(_)) => true,
            _ => false,
        };
        if take_locked {
            locked.next().map(Ok)
        } else {
            snapshot.next()
        }
    })))
}

// Meri locked rows ki **abhi ki** value se bani index entries (sirf range ke andar, `after` ke baad), key order mein.
// `None` = is table par koi row lock nahi (aam raasta, koi extra kharch nahi).
#[allow(clippy::type_complexity)]
fn locked_entries(
    txn: &Txn,
    schema: &TableSchema,
    ix: &IndexDef,
    start: &[u8],
    end: &[u8],
    after: Option<&[u8]>,
) -> Result<Option<Vec<(Vec<u8>, Vec<Datum>)>>> {
    let prefix = row_prefix(schema.id);
    let upper = prefix_end(&prefix)
        .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
    let mut keys = txn.locked_keys(&prefix, &upper).peekable();
    if keys.peek().is_none() {
        return Ok(None);
    }
    let mut out = Vec::new();
    for key in keys {
        // Lock ke baad row hat chuki ho (kisi aur ne, ya maine) to uski koi entry nahi.
        let Some(value) = txn.get(key)? else {
            continue;
        };
        let row = decode_row(&value, schema.columns.len())?;
        let pk: Vec<Datum> = schema.primary_key.iter().map(|&i| row[i].clone()).collect();
        let (entry, _) = index_entry(ix, &row, &pk)?;
        if entry.as_slice() >= start
            && entry.as_slice() < end
            && after.is_none_or(|a| entry.as_slice() > a)
        {
            out.push((entry, pk));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Some(out))
}

impl ModelStore {
    /// Primary key range / prefix ki rows, pk order mein, lazy. Resume key = row key.
    pub fn scan_pk_range_iter<'a>(
        txn: &'a Txn,
        schema: &'a TableSchema,
        range: &KeyRange,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        require(schema, DataModel::Relational)?;
        check_range(schema, &schema.primary_key, range)?;
        // primary key columns hamesha ascending
        let orders = vec![SortOrder::Asc; schema.primary_key.len()];
        let (start, end) = range.bytes(row_prefix(schema.id), &orders)?;
        let n = schema.columns.len();
        let it = scan_bytes(txn, start, &end, after)?;
        Ok(Box::new(it.map(move |item| {
            let (k, v) = item?;
            Ok((k.to_vec(), decode_row(&v, n)?))
        })))
    }

    /// Index range ki rows, **index order** mein, lazy: `take(10)` sirf 10 entries (aur unki rows) padhta hai.
    /// Resume key = index entry ki key, to cursor "aage se" shuru hota hai (OFFSET nahi).
    pub fn scan_index_range_iter<'a>(
        txn: &'a Txn,
        schema: &'a TableSchema,
        index_name: &str,
        range: &KeyRange,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        let entries = index_entries(txn, schema, index_name, range, after)?;
        Ok(Box::new(entries.map(move |item| {
            let (key, pk) = item?;
            // entry se pk mila, ab asli row
            let row = Self::get_row(txn, schema, &pk)?
                .ok_or_else(|| ModelError::Decode("index entry ki row nahi mili".into()))?;
            Ok((key, row))
        })))
    }

    /// Index range ke primary keys, index order mein (rows nahi padhta).
    pub fn index_range_pks(
        txn: &Txn,
        schema: &TableSchema,
        index_name: &str,
        range: &KeyRange,
    ) -> Result<Vec<Vec<Datum>>> {
        index_entries(txn, schema, index_name, range, None)?
            .map(|item| item.map(|(_, pk)| pk))
            .collect()
    }
}
