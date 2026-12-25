//! JSON path (Day 54): `address.city`, `tags[0]`. Filter, projection, partial update aur (Day 55) inverted index sab
//! isi type ko use karte hain.
//!
//! Path yahan **structure** hai, text nahi: user kis separator se likhta hai wo language file tay karti hai
//! (`[meta] path_sep`), aur parser text ko segments mein badal deta hai. Path kabhi param se nahi aata.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{ModelError, Result};

/// Stored JSON ki adhiktam nesting. `serde_json` isse gehra decode nahi karta (recursion limit 128): isse gehra likh
/// dein to document dobara padha hi na ja sake.
pub const MAX_JSON_DEPTH: usize = 127;

/// Path ka ek hissa.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PathSeg {
    /// Object ki key.
    Key(String),
    /// Array ka index (0 se).
    Index(usize),
}

/// Poora path: pehla segment column / top-level field ka naam, baaki uske andar.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct JsonPath {
    /// Segments, bahar se andar.
    pub segs: Vec<PathSeg>,
}

impl JsonPath {
    /// Path mein adhiktam segments (parser isse aage mana karta hai).
    pub const MAX_SEGMENTS: usize = 32;

    /// Ek hi key wala path (seedha column / field).
    pub fn key(name: impl Into<String>) -> Self {
        Self {
            segs: vec![PathSeg::Key(name.into())],
        }
    }

    /// Pehli key (column / top-level field). Path index se shuru ho (parser aisa nahi banata) to khaali.
    pub fn root(&self) -> &str {
        match self.segs.first() {
            Some(PathSeg::Key(k)) => k,
            _ => "",
        }
    }

    /// Pehle segment ke baad wale.
    pub fn rest(&self) -> &[PathSeg] {
        self.segs.get(1..).unwrap_or_default()
    }

    /// Sirf ek key hai (yaani seedha column)? To uska naam.
    pub fn as_column(&self) -> Option<&str> {
        match self.segs.as_slice() {
            [PathSeg::Key(k)] => Some(k),
            _ => None,
        }
    }

    /// `value` ke andar path follow karo. `None` = path maujood nahi (error nahi: match nahi hota bas).
    pub fn resolve<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        resolve_segs(value, &self.segs)
    }

    /// Path ka text, `sep` ke saath (result column ka naam): `address.city`, `tags[0]`.
    pub fn text(&self, sep: &str) -> String {
        let mut out = String::new();
        for (i, seg) in self.segs.iter().enumerate() {
            match seg {
                PathSeg::Key(k) => {
                    // pehli key se pehle separator nahi
                    if i > 0 {
                        out.push_str(sep);
                    }
                    out.push_str(k);
                }
                PathSeg::Index(n) => out.push_str(&format!("[{n}]")),
            }
        }
        out
    }
}

/// `segs` ko `value` par follow karo (`JsonPath::resolve` ka slice wala roop). Khaali `segs` = value khud.
pub fn resolve_segs<'a>(value: &'a Value, segs: &[PathSeg]) -> Option<&'a Value> {
    segs.iter().try_fold(value, |v, seg| match seg {
        // key sirf object mein, index sirf array mein: baaki sab "maujood nahi"
        PathSeg::Key(k) => v.as_object()?.get(k),
        PathSeg::Index(i) => v.as_array()?.get(*i),
    })
}

/// Likhne ke liye `segs` wali jagah. Beech ka raasta na ho (ya JSON `null` ho) to object / array ban jaata hai, aur
/// nayi jagah `null` hoti hai. Array mein index `len` = ant mein jodo; usse aage, ya scalar ke andar jaana = error
/// (chup-chaap purana data overwrite nahi karte). Error par `value` adha badla ho sakta hai: caller use phenk de.
pub fn slot_mut<'a>(value: &'a mut Value, segs: &[PathSeg]) -> Result<&'a mut Value> {
    let bad = |why: String| ModelError::TypeMismatch(format!("JSON path: {why}"));
    let mut cur = value;
    for seg in segs {
        cur = match seg {
            PathSeg::Key(k) => {
                // gayab / null = khaali object
                if cur.is_null() {
                    *cur = Value::Object(Map::new());
                }
                let Value::Object(map) = cur else {
                    return Err(bad(format!("`{k}` se pehle wali value object nahi hai")));
                };
                map.entry(k.clone()).or_insert(Value::Null)
            }
            PathSeg::Index(i) => {
                // gayab / null = khaali array
                if cur.is_null() {
                    *cur = Value::Array(Vec::new());
                }
                let Value::Array(items) = cur else {
                    return Err(bad(format!(
                        "index [{i}] se pehle wali value array nahi hai"
                    )));
                };
                // beech mein khaali jagah (null padding) nahi banate
                if *i > items.len() {
                    return Err(bad(format!(
                        "index [{i}] array ke ant ({}) se aage hai",
                        items.len()
                    )));
                }
                if *i == items.len() {
                    items.push(Value::Null);
                }
                &mut items[*i]
            }
        };
    }
    Ok(cur)
}

/// Value ki nesting: scalar 0, `[]` / `{}` 1, `[[1]]` 2.
pub fn json_depth(value: &Value) -> usize {
    match value {
        Value::Array(a) => 1 + a.iter().map(json_depth).max().unwrap_or(0),
        Value::Object(o) => 1 + o.values().map(json_depth).max().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn path(segs: &[&str]) -> JsonPath {
        JsonPath {
            segs: segs
                .iter()
                .map(|s| match s.parse() {
                    Ok(i) => PathSeg::Index(i),
                    Err(_) => PathSeg::Key((*s).into()),
                })
                .collect(),
        }
    }

    #[test]
    fn resolve_follows_keys_and_indexes_only_where_they_fit() {
        let v = json!({"a": {"b": [10, {"c": null}]}, "s": "x"});
        assert_eq!(path(&["a", "b", "0"]).resolve(&v), Some(&json!(10)));
        assert_eq!(path(&["a", "b", "1", "c"]).resolve(&v), Some(&Value::Null));
        for miss in [&["a", "z"][..], &["a", "b", "2"], &["s", "x"], &["a", "0"]] {
            assert_eq!(path(miss).resolve(&v), None, "{miss:?}");
        }
        assert_eq!(path(&["a", "b", "1"]).text("."), "a.b[1]");
    }

    #[test]
    fn slot_creates_the_way_but_never_overwrites_a_scalar() {
        let mut v = json!({"s": "x", "n": null, "arr": [1]});
        *slot_mut(&mut v, &path(&["n", "k", "0"]).segs).unwrap() = json!(5);
        *slot_mut(&mut v, &path(&["arr", "1"]).segs).unwrap() = json!(2);
        assert_eq!(v, json!({"s": "x", "n": {"k": [5]}, "arr": [1, 2]}));
        for bad in [&["s", "k"][..], &["s", "0"], &["arr", "5"], &["arr", "k"]] {
            assert!(slot_mut(&mut v, &path(bad).segs).is_err(), "{bad:?}");
        }
        assert_eq!(json_depth(&v), 3);
    }
}
