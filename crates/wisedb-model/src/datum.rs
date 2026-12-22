//! `Datum`: ek column ki value, aur uska **total order** (jo encoded bytes ke order se bilkul mel khaata hai).

use std::cmp::Ordering;

/// Ek value. `Ord` manual hai (neeche) kyunki f64 aur Json par derive nahi ho sakta.
#[derive(Clone, Debug)]
pub enum Datum {
    /// Khaali (sabse chhota).
    Null,
    /// true/false (false < true).
    Bool(bool),
    /// 64-bit signed integer.
    Int(i64),
    /// 64-bit float, total order mein (`-inf < ... < -0.0 < 0.0 < ... < inf < NaN`; saari NaN ek hi NaN maani jaati hain).
    Float(f64),
    /// UTF-8 text (byte order = code point order).
    Text(String),
    /// Raw bytes.
    Bytes(Vec<u8>),
    /// JSON value. Key mein nahi aa sakta.
    Json(serde_json::Value),
    /// f32 vector. Key mein nahi aa sakta.
    Vector(Vec<f32>),
}

// JSON tree ka andaaza: har node ek `Value` + strings ke bytes (serialize karke naapna mehnga hota).
fn json_bytes(v: &serde_json::Value) -> usize {
    use serde_json::Value;
    std::mem::size_of::<Value>()
        + match v {
            Value::String(s) => s.len(),
            Value::Array(a) => a.iter().map(json_bytes).sum(),
            Value::Object(o) => o.iter().map(|(k, v)| k.len() + 32 + json_bytes(v)).sum(),
            _ => 0,
        }
}

impl Datum {
    /// Ye value RAM mein lagbhag kitne bytes leti hai (enum + heap). `work_mem` isi se ginta hai.
    pub fn mem_bytes(&self) -> usize {
        std::mem::size_of::<Datum>()
            + match self {
                Datum::Text(s) => s.len(),
                Datum::Bytes(b) => b.len(),
                Datum::Json(j) => json_bytes(j),
                Datum::Vector(v) => v.len() * std::mem::size_of::<f32>(),
                _ => 0,
            }
    }

    /// Ek row (datums ki `Vec`) ka andaaza.
    pub fn row_mem_bytes(row: &[Datum]) -> usize {
        std::mem::size_of::<Vec<Datum>>() + row.iter().map(Datum::mem_bytes).sum::<usize>()
    }

    // Type ka rank: alag types ke beech ka order (encoding ke tag se wahi).
    pub(crate) fn rank(&self) -> u8 {
        match self {
            Datum::Null => 0,
            Datum::Bool(_) => 1,
            Datum::Int(_) => 2,
            Datum::Float(_) => 3,
            Datum::Text(_) => 4,
            Datum::Bytes(_) => 5,
            Datum::Json(_) => 6,
            Datum::Vector(_) => 7,
        }
    }

    /// Type ka naam (error messages ke liye).
    pub fn type_name(&self) -> &'static str {
        match self {
            Datum::Null => "Null",
            Datum::Bool(_) => "Bool",
            Datum::Int(_) => "Int",
            Datum::Float(_) => "Float",
            Datum::Text(_) => "Text",
            Datum::Bytes(_) => "Bytes",
            Datum::Json(_) => "Json",
            Datum::Vector(_) => "Vector",
        }
    }
}

// Saari NaN (kisi bhi sign/payload ki) ek hi canonical NaN: encoding aur ordering dono mein.
pub(crate) fn canonical_f64(x: f64) -> f64 {
    if x.is_nan() {
        f64::NAN
    } else {
        x
    }
}

impl Ord for Datum {
    fn cmp(&self, other: &Self) -> Ordering {
        // Pehle type ka rank, phir value.
        self.rank()
            .cmp(&other.rank())
            .then_with(|| match (self, other) {
                (Datum::Null, Datum::Null) => Ordering::Equal,
                (Datum::Bool(a), Datum::Bool(b)) => a.cmp(b),
                (Datum::Int(a), Datum::Int(b)) => a.cmp(b),
                (Datum::Float(a), Datum::Float(b)) => {
                    canonical_f64(*a).total_cmp(&canonical_f64(*b))
                }
                (Datum::Text(a), Datum::Text(b)) => a.as_bytes().cmp(b.as_bytes()),
                (Datum::Bytes(a), Datum::Bytes(b)) => a.cmp(b),
                // Json: serialize kiye hue text ka order (object keys sorted hain, to deterministic).
                (Datum::Json(a), Datum::Json(b)) => a.to_string().cmp(&b.to_string()),
                (Datum::Vector(a), Datum::Vector(b)) => {
                    let key = |v: &Vec<f32>| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                    key(a).cmp(&key(b))
                }
                // Rank barabar hai to variant bhi wahi.
                _ => Ordering::Equal,
            })
    }
}

impl PartialOrd for Datum {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// Eq order se: `a == b` matlab `cmp == Equal` (NaN == NaN, -0.0 != 0.0).
impl PartialEq for Datum {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Datum {}

// ---- serde: wire format Json ko text bana ke bhejta hai, kyunki bincode jaise non-self-describing formats
// `serde_json::Value` ko seedha nahi sambhal sakte (Raft log / network ke liye zaroori).
#[derive(serde::Serialize, serde::Deserialize)]
enum Wire {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Json(String),
    Vector(Vec<f32>),
}

impl serde::Serialize for Datum {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Datum::Null => Wire::Null,
            Datum::Bool(b) => Wire::Bool(*b),
            Datum::Int(i) => Wire::Int(*i),
            Datum::Float(f) => Wire::Float(*f),
            Datum::Text(t) => Wire::Text(t.clone()),
            Datum::Bytes(b) => Wire::Bytes(b.clone()),
            Datum::Json(j) => Wire::Json(j.to_string()),
            Datum::Vector(v) => Wire::Vector(v.clone()),
        }
        .serialize(s)
    }
}

impl<'de> serde::Deserialize<'de> for Datum {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Wire::deserialize(d)? {
            Wire::Null => Datum::Null,
            Wire::Bool(b) => Datum::Bool(b),
            Wire::Int(i) => Datum::Int(i),
            Wire::Float(f) => Datum::Float(f),
            Wire::Text(t) => Datum::Text(t),
            Wire::Bytes(b) => Datum::Bytes(b),
            Wire::Json(j) => {
                Datum::Json(serde_json::from_str(&j).map_err(serde::de::Error::custom)?)
            }
            Wire::Vector(v) => Datum::Vector(v),
        })
    }
}
