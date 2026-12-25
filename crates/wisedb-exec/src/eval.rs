//! Expression ka evaluation: ek row (ya document) par `Expr` sach hai ya nahi.

use std::borrow::Cow;
use std::cmp::Ordering;

use serde_json::Value;
use wisedb_lang::{CmpOp, Expr};
use wisedb_model::{Datum, JsonPath};

use crate::error::{ExecError, Result};

/// Do values ki tulna. `None` = tulna nahi ho sakti (alag kism) ya NaN.
pub fn compare(a: &Datum, b: &Datum) -> Option<Ordering> {
    match (a, b) {
        (Datum::Int(x), Datum::Int(y)) => Some(x.cmp(y)),
        // Int aur Float aapas mein: dono f64 mein.
        (Datum::Int(x), Datum::Float(y)) => (*x as f64).partial_cmp(y),
        (Datum::Float(x), Datum::Int(y)) => x.partial_cmp(&(*y as f64)),
        (Datum::Float(x), Datum::Float(y)) => x.partial_cmp(y),
        (Datum::Text(x), Datum::Text(y)) => Some(x.cmp(y)),
        (Datum::Bool(x), Datum::Bool(y)) => Some(x.cmp(y)),
        (Datum::Bytes(x), Datum::Bytes(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

/// Ek row, jaisa filter use dekhta hai.
pub trait RowView {
    /// Column / top-level field ki value (`Ok(None)` = ye field hai hi nahi, jaise document mein).
    fn column(&self, col: &str) -> Result<Option<Datum>>;
    /// Path par JSON value (`None` = path maujood nahi). JSON data par copy nahi banti, borrow hota hai.
    fn path(&self, path: &JsonPath) -> Option<Cow<'_, Value>>;
}

/// JSON value aur literal ki tulna, bina string copy kiye. `None` = alag kism (match nahi).
fn compare_json(have: &Value, want: &Datum) -> Option<Ordering> {
    match (have, want) {
        (Value::String(a), Datum::Text(b)) => Some(a.as_str().cmp(b.as_str())),
        (Value::Bool(a), Datum::Bool(b)) => Some(a.cmp(b)),
        // number: wahi Int / Float niyam jo columns par lagta hai
        (Value::Number(_), Datum::Int(_) | Datum::Float(_)) => compare(&json_to_datum(have), want),
        _ => None,
    }
}

// Param se aayi JSON value (jaise `"pune"`) ko scalar literal jaisa banao.
fn scalar(value: &Datum) -> Cow<'_, Datum> {
    match value {
        Datum::Json(j) => Cow::Owned(json_to_datum(j)),
        other => Cow::Borrowed(other),
    }
}

// Path wali value par `== / < / >`: null sirf null ke barabar, alag kism = sach nahi.
fn matches_json(have: &Value, op: CmpOp, want: &Datum) -> bool {
    match (have, want) {
        (Value::Null, Datum::Null) => op == CmpOp::Eq,
        (Value::Null, _) | (_, Datum::Null) => false,
        _ => compare_json(have, want).is_some_and(|ord| holds(op, ord)),
    }
}

// Tulna ka nateeja operator se mel khata hai?
fn holds(op: CmpOp, ord: Ordering) -> bool {
    match op {
        CmpOp::Eq => ord == Ordering::Equal,
        CmpOp::Lt => ord == Ordering::Less,
        CmpOp::Gt => ord == Ordering::Greater,
        CmpOp::Le => ord != Ordering::Greater,
        CmpOp::Ge => ord != Ordering::Less,
    }
}

/// `expr` ko `row` par evaluate karo. `strict`: seedhe column par alag kism ki tulna error hai (relational); nahi to
/// bas "sach nahi" (schemaless document). JSON ke andar (path / contains) alag kism hamesha "sach nahi".
pub fn eval(expr: &Expr, row: &dyn RowView, strict: bool) -> Result<bool> {
    Ok(match expr {
        Expr::And(a, b) => eval(a, row, strict)? && eval(b, row, strict)?,
        Expr::Or(a, b) => eval(a, row, strict)? || eval(b, row, strict)?,
        Expr::Not(a) => !eval(a, row, strict)?,
        Expr::Exists { path } => row.path(path).is_some(),
        Expr::PathCmp { path, op, value } => row
            .path(path)
            .is_some_and(|have| matches_json(&have, *op, &scalar(value))),
        Expr::Contains { path, value } => {
            let want = scalar(value);
            row.path(path).is_some_and(|have| {
                // sirf array; scalar equality (object / array element kabhi match nahi)
                have.as_array()
                    .is_some_and(|items| items.iter().any(|x| matches_json(x, CmpOp::Eq, &want)))
            })
        }
        Expr::Cmp { col, op, value } => {
            let Some(have) = row.column(col)? else {
                return Ok(false);
            };
            match (&have, value) {
                // Null: sirf `== null` sach hota hai jab dono Null hon.
                (Datum::Null, Datum::Null) => *op == CmpOp::Eq,
                (Datum::Null, _) | (_, Datum::Null) => false,
                _ => match compare(&have, value) {
                    Some(ord) => holds(*op, ord),
                    None if both_numeric(&have, value) => false,
                    None if strict => {
                        return Err(ExecError::BadValue(format!(
                            "`{col}`: {} ko {} se compare nahi kar sakte",
                            have.type_name(),
                            value.type_name()
                        )))
                    }
                    None => false,
                },
            }
        }
    })
}

fn both_numeric(a: &Datum, b: &Datum) -> bool {
    matches!(a, Datum::Int(_) | Datum::Float(_)) && matches!(b, Datum::Int(_) | Datum::Float(_))
}

/// Expression ke saare column naam.
pub fn columns(expr: &Expr, out: &mut Vec<String>) {
    match expr {
        Expr::Cmp { col, .. } => out.push(col.clone()),
        Expr::And(a, b) | Expr::Or(a, b) => {
            columns(a, out);
            columns(b, out);
        }
        Expr::Not(a) => columns(a, out),
        // path wali sharton mein column = pehla segment
        Expr::PathCmp { path, .. } | Expr::Contains { path, .. } | Expr::Exists { path } => {
            out.push(path.root().to_string());
        }
    }
}

/// Expression ke saare paths (planner: nested path sirf JSON column par).
pub fn paths<'a>(expr: &'a Expr, out: &mut Vec<&'a JsonPath>) {
    match expr {
        Expr::Cmp { .. } => {}
        Expr::And(a, b) | Expr::Or(a, b) => {
            paths(a, out);
            paths(b, out);
        }
        Expr::Not(a) => paths(a, out),
        Expr::PathCmp { path, .. } | Expr::Contains { path, .. } | Expr::Exists { path } => {
            out.push(path);
        }
    }
}

/// Sirf `And` se jude top-level `col == value` (planner ke liye: index / primary key lookup).
pub fn eq_conjuncts(expr: &Expr, out: &mut Vec<(String, Datum)>) {
    match expr {
        Expr::Cmp {
            col,
            op: CmpOp::Eq,
            value,
        } => out.push((col.clone(), value.clone())),
        Expr::And(a, b) => {
            eq_conjuncts(a, out);
            eq_conjuncts(b, out);
        }
        _ => {}
    }
}

/// `serde_json::Value` ko tulna layak `Datum` mein (array/object = `Json`).
pub fn json_to_datum(v: &serde_json::Value) -> Datum {
    match v {
        serde_json::Value::Null => Datum::Null,
        serde_json::Value::Bool(b) => Datum::Bool(*b),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => Datum::Int(i),
            None => n.as_f64().map_or(Datum::Null, Datum::Float),
        },
        serde_json::Value::String(s) => Datum::Text(s.clone()),
        other => Datum::Json(other.clone()),
    }
}
