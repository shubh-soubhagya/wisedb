//! Inverted index (Day 55, GIN jaisa): JSON ke andar ki har scalar value se document / row tak.
//!
//! Key = `08 index_id(u32 BE) enc(path) enc(value) enc(pk)`, value khaali.
//!
//! - **path** normalised hota hai: array ka koi bhi index ek hi "koi bhi element" segment hai. Isliye `tags[0]` aur
//!   `tags[7]` ki entry ek hi hai, aur array ka har element alag entry (multikey). `contains(tags, v)` = path
//!   `tags[]` par value `v`.
//! - **value** sirf scalar (null, bool, number, string). Number f64 ban kar, string ke pehle 256 bytes. Is wajah se
//!   index **candidates** deta hai (superset), aur poora filter hamesha asli row par dobara lagta hai.
//! - Ek `(path, value)` prefix ke andar pk bytes sorted aur unique hain, to `AND` = sorted lists ka merge-join aur
//!   `OR` = sorted union, bina saari ids memory mein laaye.

use std::collections::BTreeSet;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wisedb_txn::Txn;

use crate::datum::Datum;
use crate::encoding::{decode_key, encode_datum};
use crate::error::{ModelError, Result};
use crate::json_path::{JsonPath, PathSeg};
use crate::keys::{doc_prefix, inverted_prefix, prefix_end, row_prefix};
use crate::schema::{DataModel, TableSchema};
use crate::store::{Keyed, ModelStore};

// String ke itne bytes hi key mein: lambi string se key bemehdood na ho (barabar strings ka prefix barabar hi hai).
const MAX_TERM_BYTES: usize = 256;

// Index path ki adhiktam lambai: query path (32) + contains ka "koi element" segment.
const MAX_INDEX_SEGMENTS: usize = JsonPath::MAX_SEGMENTS + 1;

// Path encoding ke tags: 0 = path khatam, 1 = key, 2 = koi bhi array element.
const SEG_END: u8 = 0;
const SEG_KEY: u8 = 1;
const SEG_ANY: u8 = 2;

// Txn ke scan se seek: itne `next()` ke baad bhi target na mile to seedha target se naya scan.
const STEPS_BEFORE_SEEK: usize = 8;

/// Ek inverted index ki definition (schema mein rehti hai).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvertedIndex {
    /// Key space ka id (catalog counter se).
    pub id: u32,
    /// Relational: JSON column (`columns` ka index). Document collection: `None` (poora document).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<usize>,
    /// Column / document ke andar ka path; `None` = saare scalar paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<JsonPath>,
}

// Array index ka number bekaar hai: sab `Index(0)` ("koi bhi element").
fn any() -> PathSeg {
    PathSeg::Index(0)
}

/// Path ka normalised roop: har array index "koi bhi element" ban jaata hai.
pub fn normalize(segs: &[PathSeg]) -> Vec<PathSeg> {
    segs.iter()
        .map(|s| match s {
            PathSeg::Index(_) => any(),
            key => key.clone(),
        })
        .collect()
}

// Path ko prefix-free bytes mein.
fn encode_path(out: &mut Vec<u8>, path: &[PathSeg]) {
    for seg in path {
        match seg {
            PathSeg::Key(k) => {
                out.push(SEG_KEY);
                // text encoding escape + terminator wali hai, to key ke andar kuch bhi ho chalega
                encode_datum(out, &Datum::Text(k.clone()));
            }
            PathSeg::Index(_) => out.push(SEG_ANY),
        }
    }
    out.push(SEG_END);
}

// Scalar value ka index roop. Object / array = `None` (index nahi hote).
fn term_of(value: &Value) -> Option<Datum> {
    match value {
        Value::Null => Some(Datum::Null),
        Value::Bool(b) => Some(Datum::Bool(*b)),
        // Int aur Float aapas mein barabar ho sakte hain (1 == 1.0): dono f64; -0.0 aur 0.0 ek.
        Value::Number(n) => n.as_f64().map(float_term),
        Value::String(s) => Some(string_term(s)),
        Value::Array(_) | Value::Object(_) => None,
    }
}

fn float_term(f: f64) -> Datum {
    Datum::Float(if f == 0.0 { 0.0 } else { f })
}

fn string_term(s: &str) -> Datum {
    let bytes = s.as_bytes();
    Datum::Bytes(bytes[..bytes.len().min(MAX_TERM_BYTES)].to_vec())
}

// Query literal ka index roop, wahi niyam jo filter lagata hai. `None` = is value se index nahi chalta.
fn term_of_literal(value: &Datum) -> Option<Datum> {
    match value {
        Datum::Null => Some(Datum::Null),
        Datum::Bool(b) => Some(Datum::Bool(*b)),
        Datum::Int(i) => Some(float_term(*i as f64)),
        Datum::Float(f) => Some(float_term(*f)),
        Datum::Text(s) => Some(string_term(s)),
        // param se aaya JSON scalar
        Datum::Json(j) => term_of(j),
        Datum::Bytes(_) | Datum::Vector(_) => None,
    }
}

impl InvertedIndex {
    // `enc(path) enc(value)` wala key prefix.
    fn term_prefix(&self, path: &[PathSeg], term: &Datum) -> Vec<u8> {
        let mut out = inverted_prefix(self.id);
        encode_path(&mut out, path);
        encode_datum(&mut out, term);
        out
    }

    // Kya is index mein normalised path `q` ki entries hain?
    fn covers(&self, q: &[PathSeg]) -> bool {
        if q.is_empty() || q.len() > MAX_INDEX_SEGMENTS {
            return false;
        }
        match &self.path {
            None => true,
            // apna path, ya uske array ke element
            Some(p) => {
                let p = normalize(&p.segs);
                q == p.as_slice()
                    || (q.len() == p.len() + 1 && q.starts_with(&p) && q.last() == Some(&any()))
            }
        }
    }

    /// `inner == value` (`element = false`) ya `inner contains value` (`element = true`) ke liye key prefix.
    /// `inner` column / document ke andar ka path hai. `None` = ye index is shart mein kaam nahi aata.
    pub fn term(&self, inner: &[PathSeg], element: bool, value: &Datum) -> Option<Vec<u8>> {
        let mut q = normalize(inner);
        if element {
            q.push(any());
        }
        if !self.covers(&q) {
            return None;
        }
        Some(self.term_prefix(&q, &term_of_literal(value)?))
    }

    // Poore `value` ke saare scalar paths (`path` yahan tak ka rasta hai).
    fn walk(&self, value: &Value, path: &mut Vec<PathSeg>, pk: &[u8], out: &mut BTreeSet<Vec<u8>>) {
        match value {
            Value::Object(map) if path.len() < MAX_INDEX_SEGMENTS => {
                for (k, v) in map {
                    path.push(PathSeg::Key(k.clone()));
                    self.walk(v, path, pk, out);
                    path.pop();
                }
            }
            Value::Array(items) if path.len() < MAX_INDEX_SEGMENTS => {
                path.push(any());
                for v in items {
                    self.walk(v, path, pk, out);
                }
                path.pop();
            }
            // root khud scalar ho to us par query index se nahi aati: entry bekaar
            scalar if !path.is_empty() => self.emit(path, scalar, pk, out),
            _ => {}
        }
    }

    // Ek scalar ki entry (object / array ho to kuch nahi). Set hai, to dohra element ek hi entry.
    fn emit(&self, path: &[PathSeg], value: &Value, pk: &[u8], out: &mut BTreeSet<Vec<u8>>) {
        if let Some(term) = term_of(value) {
            let mut key = self.term_prefix(path, &term);
            key.extend_from_slice(pk);
            out.insert(key);
        }
    }

    // Diye path `rest` par chalo; ant par scalar, ya array ke scalar elements.
    fn follow(
        &self,
        value: &Value,
        all: &[PathSeg],
        at: usize,
        pk: &[u8],
        out: &mut BTreeSet<Vec<u8>>,
    ) {
        match all.get(at) {
            None => match value {
                Value::Array(items) => {
                    let mut path = all.to_vec();
                    path.push(any());
                    for v in items {
                        self.emit(&path, v, pk, out);
                    }
                }
                scalar => self.emit(all, scalar, pk, out),
            },
            Some(PathSeg::Key(k)) => {
                if let Some(v) = value.as_object().and_then(|o| o.get(k)) {
                    self.follow(v, all, at + 1, pk, out);
                }
            }
            Some(PathSeg::Index(_)) => {
                for v in value.as_array().into_iter().flatten() {
                    self.follow(v, all, at + 1, pk, out);
                }
            }
        }
    }

    /// `root` (document, ya row ke JSON column) ki saari index keys, `out` mein. `pk` encoded primary key / doc id hai.
    pub fn keys_into(&self, root: &Value, pk: &[u8], out: &mut BTreeSet<Vec<u8>>) {
        match &self.path {
            None => self.walk(root, &mut Vec::new(), pk, out),
            Some(p) => self.follow(root, &normalize(&p.segs), 0, pk, out),
        }
    }
}

/// Index se kya dhoondhna hai.
#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    /// Ek `(path, value)` ki saari entries ([`InvertedIndex::term`] ka prefix).
    Term(Vec<u8>),
    /// Sab mein maujood (intersection).
    And(Vec<Probe>),
    /// Kisi ek mein (union).
    Or(Vec<Probe>),
}

// Ek term ki index entries ka khula scan.
type Entries<'a> = Box<dyn Iterator<Item = wisedb_txn::TxnResult<(Bytes, Bytes)>> + 'a>;

// Sorted pk bytes ka stream: `seek(t)` = pehli pk jo `>= t` ho. Targets kabhi peeche nahi jaate.
enum Stream<'a> {
    Term {
        txn: &'a Txn,
        prefix: Vec<u8>,
        end: Vec<u8>,
        iter: Option<Entries<'a>>,
        current: Option<Bytes>,
    },
    // Pehle se sorted pks (locked rows).
    List(std::collections::VecDeque<Vec<u8>>),
    And(Vec<Stream<'a>>),
    Or(Vec<Stream<'a>>),
}

impl<'a> Stream<'a> {
    fn open(txn: &'a Txn, probe: &Probe) -> Result<Self> {
        Ok(match probe {
            Probe::Term(prefix) => {
                let end = prefix_end(prefix)
                    .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
                Stream::Term {
                    txn,
                    prefix: prefix.clone(),
                    end,
                    iter: None,
                    current: None,
                }
            }
            Probe::And(parts) | Probe::Or(parts) => {
                let children = parts
                    .iter()
                    .map(|p| Stream::open(txn, p))
                    .collect::<Result<Vec<_>>>()?;
                if matches!(probe, Probe::And(_)) {
                    Stream::And(children)
                } else {
                    Stream::Or(children)
                }
            }
        })
    }

    fn seek(&mut self, target: &[u8]) -> Result<Option<Vec<u8>>> {
        match self {
            Stream::List(items) => {
                while items.front().is_some_and(|pk| pk.as_slice() < target) {
                    items.pop_front();
                }
                Ok(items.front().cloned())
            }
            Stream::Term {
                txn,
                prefix,
                end,
                iter,
                current,
            } => {
                let skip = prefix.len();
                let at_target = |key: &Bytes| key.get(skip..).is_some_and(|pk| pk >= target);
                // pichhli entry abhi bhi target ke aage hai?
                if let Some(key) = current.as_ref().filter(|k| at_target(k)) {
                    return Ok(key.get(skip..).map(<[u8]>::to_vec));
                }
                // scan khula tha aur khatam ho gaya: targets peeche nahi jaate, to aage bhi kuch nahi
                if iter.is_some() && current.is_none() {
                    return Ok(None);
                }
                // paas ka target: kuch kadam chalo (naya scan kholna mehnga hai)
                if let Some(it) = iter.as_mut() {
                    for _ in 0..STEPS_BEFORE_SEEK {
                        let Some(item) = it.next() else {
                            *current = None;
                            return Ok(None);
                        };
                        let (key, _) = item?;
                        if at_target(&key) {
                            let pk = key.get(skip..).map(<[u8]>::to_vec);
                            *current = Some(key);
                            return Ok(pk);
                        }
                    }
                }
                // door ka target (ya pehli baar): seedha wahin se scan, beech ki entries padhe bina
                let mut start = prefix.clone();
                start.extend_from_slice(target);
                let mut it = txn.scan(&start, end)?;
                let found = it.next().transpose()?.map(|(key, _)| key);
                let pk = found
                    .as_ref()
                    .and_then(|k| k.get(skip..))
                    .map(<[u8]>::to_vec);
                *current = found;
                *iter = Some(it);
                Ok(pk)
            }
            Stream::And(children) => {
                let mut want = target.to_vec();
                'again: loop {
                    let mut agreed: Option<Vec<u8>> = None;
                    for child in children.iter_mut() {
                        let Some(pk) = child.seek(agreed.as_deref().unwrap_or(&want))? else {
                            return Ok(None);
                        };
                        // koi aage nikal gaya: sab us tak aao
                        if agreed.as_ref().is_some_and(|a| *a != pk) {
                            want = pk;
                            continue 'again;
                        }
                        agreed = Some(pk);
                    }
                    return Ok(agreed);
                }
            }
            Stream::Or(children) => {
                let mut least: Option<Vec<u8>> = None;
                for child in children.iter_mut() {
                    if let Some(pk) = child.seek(target)? {
                        if least.as_ref().is_none_or(|l| pk < *l) {
                            least = Some(pk);
                        }
                    }
                }
                Ok(least)
            }
        }
    }
}

struct Matches<'a> {
    stream: Stream<'a>,
    // Agli pk isse chhoti nahi.
    next: Vec<u8>,
    prefix: Vec<u8>,
    done: bool,
}

impl Iterator for Matches<'_> {
    type Item = Result<(Vec<u8>, Vec<Datum>)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.stream.seek(&self.next) {
            Ok(Some(pk)) => {
                // `pk ++ 0x00` = pk se badi sabse chhoti bytes
                self.next.clone_from(&pk);
                self.next.push(0);
                let mut key = self.prefix.clone();
                key.extend_from_slice(&pk);
                Some(decode_key(&pk).map(|pk| (key, pk)))
            }
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

impl ModelStore {
    /// `probe` se milne wali rows / documents ki primary keys, pk order mein, lazy. Item ki pehli value us row ki
    /// storage key hai (poore table scan wali resume key jaisi), `after` mein wahi wapas do.
    ///
    /// Is transaction ki locked rows hamesha candidates mein hain: unki value lock ke waqt ki (snapshot se nayi) ho
    /// sakti hai jabki index entries snapshot ki hain. Caller ko filter rows par dobara lagana hai.
    pub fn scan_inverted_iter<'a>(
        txn: &'a Txn,
        schema: &TableSchema,
        probe: &Probe,
        after: Option<&[u8]>,
    ) -> Result<Keyed<'a, Vec<Datum>>> {
        let prefix = match schema.model {
            DataModel::Relational => row_prefix(schema.id),
            DataModel::Document => doc_prefix(schema.id),
            DataModel::WideColumn => {
                return Err(ModelError::WrongModel(
                    "inverted index wide-column table par nahi".into(),
                ))
            }
        };
        let mut stream = Stream::open(txn, probe)?;
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        let locked: std::collections::VecDeque<Vec<u8>> = txn
            .locked_keys(&prefix, &end)
            .filter_map(|k| k.get(prefix.len()..).map(<[u8]>::to_vec))
            .collect();
        if !locked.is_empty() {
            stream = Stream::Or(vec![stream, Stream::List(locked)]);
        }
        let next = match after.and_then(|a| a.get(prefix.len()..)) {
            Some(pk) => {
                let mut n = pk.to_vec();
                n.push(0);
                n
            }
            None => Vec::new(),
        };
        Ok(Box::new(Matches {
            stream,
            next,
            prefix,
            done: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn path(text: &str) -> JsonPath {
        JsonPath {
            segs: text
                .split('.')
                .map(|s| match s.parse() {
                    Ok(i) => PathSeg::Index(i),
                    Err(_) => PathSeg::Key(s.into()),
                })
                .collect(),
        }
    }

    fn index(p: Option<&str>) -> InvertedIndex {
        InvertedIndex {
            id: 1,
            col: None,
            path: p.map(path),
        }
    }

    // Kya `doc` ki entries mein is shart ka term hai?
    fn has(ix: &InvertedIndex, doc: &Value, p: &str, element: bool, v: Datum) -> bool {
        let mut keys = BTreeSet::new();
        ix.keys_into(doc, b"k", &mut keys);
        let mut want = ix.term(&path(p).segs, element, &v).unwrap();
        want.extend_from_slice(b"k");
        keys.contains(&want)
    }

    #[test]
    fn every_array_element_is_its_own_entry_and_indexes_collapse() {
        let doc = json!({"tags": ["a", "b", "a"], "items": [{"n": 1}, {"n": 2.0}], "o": {}});
        let ix = index(None);
        let mut keys = BTreeSet::new();
        ix.keys_into(&doc, b"k", &mut keys);
        // tags: a, b (dohra ek baar); items[].n: 1, 2
        assert_eq!(keys.len(), 4);
        assert!(has(&ix, &doc, "tags", true, Datum::Text("b".into())));
        assert!(has(&ix, &doc, "tags.5", false, Datum::Text("a".into())));
        assert!(has(&ix, &doc, "items.0.n", false, Datum::Int(2)));
        assert!(!has(&ix, &doc, "tags", false, Datum::Text("a".into())));
    }

    #[test]
    fn a_path_index_covers_only_its_path_and_its_elements() {
        let ix = index(Some("meta.tags"));
        let doc = json!({"meta": {"tags": ["x", {"deep": "y"}], "n": 1}, "tags": ["z"]});
        let mut keys = BTreeSet::new();
        ix.keys_into(&doc, b"k", &mut keys);
        assert_eq!(keys.len(), 1);
        assert!(has(&ix, &doc, "meta.tags", true, Datum::Text("x".into())));
        let v = Datum::Int(1);
        assert_eq!(ix.term(&path("meta.n").segs, false, &v), None);
        assert_eq!(ix.term(&path("meta.tags.0.deep").segs, false, &v), None);
        // vector / bytes literal se index nahi chalta
        assert_eq!(
            ix.term(&path("meta.tags").segs, true, &Datum::Vector(vec![1.0])),
            None
        );
    }

    #[test]
    fn numbers_and_long_strings_share_one_term_where_the_filter_calls_them_equal() {
        let ix = index(None);
        let t = |v: Datum| ix.term(&path("n").segs, false, &v).unwrap();
        assert_eq!(t(Datum::Int(1)), t(Datum::Float(1.0)));
        assert_eq!(t(Datum::Float(-0.0)), t(Datum::Int(0)));
        assert_ne!(t(Datum::Int(1)), t(Datum::Text("1".into())));
        let long = "x".repeat(10_000);
        assert!(t(Datum::Text(long)).len() < 400);
    }
}
