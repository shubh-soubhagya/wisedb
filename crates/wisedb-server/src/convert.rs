//! `Datum` / `QueryResult` <-> protobuf.

use wisedb_exec::QueryResult;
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
