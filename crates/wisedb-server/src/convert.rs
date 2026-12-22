//! `Datum` / `QueryResult` <-> protobuf.

use wisedb_exec::{ErrKind, QueryResult};
use wisedb_model::Datum;

use crate::pb::{self, value::Kind};

/// `Datum` ko wire value mein.
pub fn datum_to_pb(d: &Datum) -> pb::Value {
    let kind = match d {
        Datum::Null => Kind::Null(true),
        Datum::Bool(b) => Kind::Boolean(*b),
        Datum::Int(i) => Kind::Int(*i),
        Datum::Float(f) => Kind::Float(*f),
        Datum::Text(s) => Kind::Text(s.clone()),
        Datum::Bytes(b) => Kind::Data(b.clone()),
        Datum::Json(j) => Kind::Json(j.to_string()),
        Datum::Vector(v) => Kind::Vector(pb::Vector { values: v.clone() }),
    };
    pb::Value { kind: Some(kind) }
}

/// Wire value ko `Datum` mein (client side / tests). `None` kind = Null.
pub fn datum_from_pb(v: &pb::Value) -> Datum {
    match &v.kind {
        None | Some(Kind::Null(_)) => Datum::Null,
        Some(Kind::Boolean(b)) => Datum::Bool(*b),
        Some(Kind::Int(i)) => Datum::Int(*i),
        Some(Kind::Float(f)) => Datum::Float(*f),
        Some(Kind::Text(s)) => Datum::Text(s.clone()),
        Some(Kind::Data(b)) => Datum::Bytes(b.clone()),
        // Server hi valid JSON bhejta hai; kharab aaye to Null (panic nahi).
        Some(Kind::Json(s)) => serde_or_null(s),
        Some(Kind::Vector(v)) => Datum::Vector(v.values.clone()),
    }
}

/// Client ka bheja param. `datum_from_pb` se farq: kharab JSON chup-chaap Null nahi banta, error deta hai.
pub fn param_from_pb(v: &pb::Value) -> Result<Datum, String> {
    match &v.kind {
        Some(Kind::Json(s)) => serde_json::from_str(s)
            .map(Datum::Json)
            .map_err(|e| format!("JSON galat: {e}")),
        _ => Ok(datum_from_pb(v)),
    }
}

fn serde_or_null(s: &str) -> Datum {
    serde_json::from_str(s).map_or(Datum::Null, Datum::Json)
}

fn row(values: &[Datum], distance: Option<f32>) -> pb::Row {
    pb::Row {
        values: values.iter().map(datum_to_pb).collect(),
        distance,
    }
}

/// Executor ka nateeja wire par.
pub fn result_to_pb(r: &QueryResult) -> pb::ResultSet {
    use pb::result_set::Kind as K;
    let mut out = pb::ResultSet::default();
    match r {
        QueryResult::Ok => out.kind = K::Ok as i32,
        QueryResult::Affected(n) => {
            out.kind = K::Affected as i32;
            out.affected = *n as u64;
        }
        QueryResult::Rows { cols, rows } => {
            out.kind = K::Rows as i32;
            out.columns = cols.clone();
            out.rows = rows.iter().map(|r| row(r, None)).collect();
        }
        QueryResult::Scored { cols, rows } => {
            out.kind = K::Scored as i32;
            out.columns = cols.clone();
            out.rows = rows.iter().map(|(r, d)| row(r, Some(*d))).collect();
        }
        QueryResult::Value(v) => {
            out.kind = K::Value as i32;
            out.has_value = v.is_some();
            out.value = v.clone().unwrap_or_default();
        }
    }
    out
}

/// Executor ki error-kism ko wire ke `ErrorCode` mein. `match` mein `_` nahi: `ErrKind` mein naya variant aaye to yahan
/// compile error aata hai aur wire code socchna padta hai.
pub fn code_of(kind: ErrKind) -> pb::ErrorCode {
    match kind {
        ErrKind::Invalid => pb::ErrorCode::Invalid,
        ErrKind::Conflict => pb::ErrorCode::Conflict,
        ErrKind::NotFound => pb::ErrorCode::NotFound,
        ErrKind::Timeout => pb::ErrorCode::Timeout,
        ErrKind::ResourceExhausted => pb::ErrorCode::ResourceExhausted,
        ErrKind::Internal => pb::ErrorCode::Internal,
    }
}
