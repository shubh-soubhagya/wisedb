//! Expression ka evaluation: ek row (ya document) par `Expr` sach hai ya nahi.

use std::cmp::Ordering;

use wisedb_lang::{CmpOp, Expr};
use wisedb_model::Datum;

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

/// `expr` ko evaluate karo. `get(col)`: column ki value (`Ok(None)` = ye field hai hi nahi, jaise document mein).
/// `strict`: alag kism ki tulna error hai (relational); nahi to bas "sach nahi" (schemaless document).
pub fn eval(
    expr: &Expr,
    get: &dyn Fn(&str) -> Result<Option<Datum>>,
    strict: bool,
) -> Result<bool> {
    Ok(match expr {
        Expr::And(a, b) => eval(a, get, strict)? && eval(b, get, strict)?,
        Expr::Or(a, b) => eval(a, get, strict)? || eval(b, get, strict)?,
        Expr::Not(a) => !eval(a, get, strict)?,
        Expr::Cmp { col, op, value } => {
            let Some(have) = get(col)? else {
                return Ok(false);
            };
            match (&have, value) {
                // Null: sirf `== null` sach hota hai jab dono Null hon.
                (Datum::Null, Datum::Null) => *op == CmpOp::Eq,
                (Datum::Null, _) | (_, Datum::Null) => false,
                _ => match compare(&have, value) {
                    Some(ord) => match op {
                        CmpOp::Eq => ord == Ordering::Equal,
                        CmpOp::Lt => ord == Ordering::Less,
                        CmpOp::Gt => ord == Ordering::Greater,
                        CmpOp::Le => ord != Ordering::Greater,
                        CmpOp::Ge => ord != Ordering::Less,
                    },
                    // NaN: koi tulna sach nahi.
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
