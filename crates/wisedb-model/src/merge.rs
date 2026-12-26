//! Merge operators (Day 41): counters jaise hot columns ko bina padhe badalna.
//!
//! Operand ek row ke ek ya zyada columns ke changes hain. Storage unhe opaque bytes rakhta hai; [`RowMerge`] unhe
//! encoded row par lagata hai. Fold ka order commit order hi hai, isliye nateeja har node / har replay par ek jaisa.
//!
//! Operand format (version 1): `[1] ([col u32 BE][op u8][datum])*`.

use serde_json::Value;
use wisedb_storage::{MergeOperator, StorageError};

use crate::datum::Datum;
use crate::encoding::{decode_datum, encode_datum};
use crate::error::{ModelError, Result};
use crate::schema::{ColType, TableSchema};

/// Operand ka format version.
const OPERAND_FORMAT: u8 = 1;

/// Built-in merge operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MergeKind {
    /// Int column mein jodo (overflow par `i64` ki seema par ruk jaata hai).
    AddInt,
    /// Bada wala rakho (int / float / text).
    Max,
    /// Chhota wala rakho (int / float / text).
    Min,
    /// JSON array mein value jodo agar pehle se nahi.
    SetAppend,
}

impl MergeKind {
    // Disk par code.
    fn code(self) -> u8 {
        match self {
            MergeKind::AddInt => 1,
            MergeKind::Max => 2,
            MergeKind::Min => 3,
            MergeKind::SetAppend => 4,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => MergeKind::AddInt,
            2 => MergeKind::Max,
            3 => MergeKind::Min,
            4 => MergeKind::SetAppend,
            _ => return None,
        })
    }
}

/// `value` ko `col` par `kind` se merge karne layak jaancho (write time par, schema se): key / indexed column mana,
/// type mel khana chahiye, null mana.
pub fn check_merge(schema: &TableSchema, col: usize, kind: MergeKind, value: &Datum) -> Result<()> {
    let column = schema
        .columns
        .get(col)
        .ok_or_else(|| ModelError::NotFound(format!("column index {col}")))?;
    let bad = |why: &str| {
        Err(ModelError::TypeMismatch(format!(
            "merge `{}`: {why}",
            column.name
        )))
    };
    if schema.primary_key.contains(&col) {
        return bad("key column badla nahi ja sakta");
    }
    // Index entry purani value se banti hai; bina padhe merge use theek nahi kar sakta.
    if schema.indexes.iter().any(|ix| ix.columns().contains(&col)) {
        return bad("indexed column par merge abhi mana hai");
    }
    // Inverted index ki entries bhi purani value se hatti hain (Day 55).
    if schema.inverted.iter().any(|ix| ix.col == Some(col)) {
        return bad("indexed column par merge abhi mana hai");
    }
    // Partition column badle to vector ko doosre graph mein jaana hai: uske liye poora row write chahiye (Day 63).
    if schema
        .vector_cols
        .iter()
        .any(|v| v.partition() == Some(col))
    {
        return bad("vector index ke partition column par merge mana hai");
    }
    if *value == Datum::Null {
        return bad("value null nahi ho sakti");
    }
    let ok = match kind {
        MergeKind::AddInt => column.ty == ColType::Int && matches!(value, Datum::Int(_)),
        MergeKind::Max | MergeKind::Min => {
            matches!(column.ty, ColType::Int | ColType::Float | ColType::Text)
                && column.ty.accepts(value)
        }
        // Array mein vector/bytes ka JSON roop nahi.
        MergeKind::SetAppend => {
            column.ty == ColType::Json && !matches!(value, Datum::Bytes(_) | Datum::Vector(_))
        }
    };
    if !ok {
        return bad("is type par ye merge op nahi chalta");
    }
    Ok(())
}

/// Ek column ki purani value par merge ka nateeja. Galat type mile (jaise set-append ke column mein object) to purani
/// value waisi hi: fold kabhi fail nahi hona chahiye (read/compaction atak jaati).
pub fn merge_datum(old: &Datum, kind: MergeKind, value: &Datum) -> Datum {
    match (kind, old) {
        (MergeKind::AddInt, Datum::Int(a)) => match value {
            Datum::Int(b) => Datum::Int(a.saturating_add(*b)),
            _ => old.clone(),
        },
        // Null column: pehli value hi nateeja (counter 0 se shuru hota hai).
        (MergeKind::AddInt | MergeKind::Max | MergeKind::Min, Datum::Null) => value.clone(),
        (MergeKind::Max, _) => old.max(value).clone(),
        (MergeKind::Min, _) => old.min(value).clone(),
        (MergeKind::SetAppend, Datum::Null) => Datum::Json(Value::Array(vec![to_json(value)])),
        (MergeKind::SetAppend, Datum::Json(Value::Array(items))) => {
            let item = to_json(value);
            let mut items = items.clone();
            if !items.contains(&item) {
                items.push(item);
            }
            Datum::Json(Value::Array(items))
        }
        _ => old.clone(),
    }
}

// Literal ko JSON value mein.
fn to_json(d: &Datum) -> Value {
    match d {
        Datum::Bool(b) => Value::from(*b),
        Datum::Int(i) => Value::from(*i),
        Datum::Float(f) => Value::from(*f),
        Datum::Text(t) => Value::from(t.as_str()),
        Datum::Json(j) => j.clone(),
        Datum::Null | Datum::Bytes(_) | Datum::Vector(_) => Value::Null,
    }
}

/// Changes ko operand bytes mein.
pub(crate) fn encode_operand(changes: &[(usize, MergeKind, Datum)]) -> Result<Vec<u8>> {
    let mut out = vec![OPERAND_FORMAT];
    for (col, kind, value) in changes {
        let col = u32::try_from(*col)
            .map_err(|_| ModelError::InvalidSchema("column index bahut bada".into()))?;
        out.extend_from_slice(&col.to_be_bytes());
        out.push(kind.code());
        encode_datum(&mut out, value);
    }
    Ok(out)
}

/// Encoded relational row par operand lagane wala [`MergeOperator`].
#[derive(Clone, Copy, Debug, Default)]
pub struct RowMerge;

impl MergeOperator for RowMerge {
    fn apply(&self, base: &[u8], operand: &[u8]) -> wisedb_storage::Result<Vec<u8>> {
        let bad = |why: &str| StorageError::Corruption(format!("row merge: {why}"));
        // Row = datums ek ke baad ek.
        let mut input = base;
        let mut row = Vec::new();
        while !input.is_empty() {
            row.push(decode_datum(&mut input).map_err(|_| bad("row decode"))?);
        }
        let Some((&OPERAND_FORMAT, mut ops)) = operand.split_first() else {
            return Err(bad("operand ka format version"));
        };
        while !ops.is_empty() {
            let (head, rest) = ops
                .split_at_checked(5)
                .ok_or_else(|| bad("operand adhoora"))?;
            let col = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let kind = MergeKind::from_code(head[4]).ok_or_else(|| bad("anjaana op"))?;
            ops = rest;
            let value = decode_datum(&mut ops).map_err(|_| bad("operand decode"))?;
            let slot = row
                .get_mut(col)
                .ok_or_else(|| bad("column range ke bahar"))?;
            *slot = merge_datum(slot, kind, &value);
        }
        let mut out = Vec::with_capacity(base.len());
        for d in &row {
            encode_datum(&mut out, d);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(i: i64) -> Datum {
        Datum::Int(i)
    }

    // Har op ka matlab, null aur galat type samet.
    #[test]
    fn merge_datum_rules() {
        assert_eq!(merge_datum(&int(2), MergeKind::AddInt, &int(3)), int(5));
        assert_eq!(
            merge_datum(&Datum::Null, MergeKind::AddInt, &int(3)),
            int(3)
        );
        assert_eq!(
            merge_datum(&int(i64::MAX), MergeKind::AddInt, &int(1)),
            int(i64::MAX)
        );
        assert_eq!(merge_datum(&int(2), MergeKind::Max, &int(9)), int(9));
        assert_eq!(merge_datum(&int(9), MergeKind::Max, &int(2)), int(9));
        assert_eq!(merge_datum(&int(2), MergeKind::Min, &int(9)), int(2));
        let arr = |v: &str| Datum::Json(serde_json::from_str(v).unwrap());
        let one = merge_datum(&Datum::Null, MergeKind::SetAppend, &int(1));
        assert_eq!(one, arr("[1]"));
        assert_eq!(merge_datum(&one, MergeKind::SetAppend, &int(1)), arr("[1]"));
        assert_eq!(
            merge_datum(&one, MergeKind::SetAppend, &Datum::Text("a".into())),
            arr(r#"[1,"a"]"#)
        );
        let object = arr(r#"{"a":1}"#);
        assert_eq!(merge_datum(&object, MergeKind::SetAppend, &int(1)), object);
    }

    // Operand encode -> row par lagao; kharab operand error de, panic nahi.
    #[test]
    fn row_merge_applies_operand_and_rejects_garbage() {
        let mut row = Vec::new();
        encode_datum(&mut row, &int(7));
        encode_datum(&mut row, &int(10));
        let op = encode_operand(&[(1, MergeKind::AddInt, int(5))]).unwrap();
        let out = RowMerge.apply(&row, &op).unwrap();
        let mut input = &out[..];
        assert_eq!(decode_datum(&mut input).unwrap(), int(7));
        assert_eq!(decode_datum(&mut input).unwrap(), int(15));
        assert!(RowMerge.apply(&row, &[9]).is_err());
        assert!(RowMerge.apply(&row, &op[..3]).is_err());
    }
}
