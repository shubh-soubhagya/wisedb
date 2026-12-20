//! Order-preserving (memcomparable) encoding: `a < b` (as `Datum`) <=> `enc(a) < enc(b)` (as bytes).
//!
//! # Format
//! Har datum = `tag (1B)` + payload:
//!
//! | Datum | tag | payload |
//! |---|---|---|
//! | Null | 0x00 | - |
//! | Bool | 0x01 | 1 byte (0/1) |
//! | Int | 0x02 | `(v as u64) ^ 0x8000..` big-endian: sign bit flip se negative numbers pehle aate hain |
//! | Float | 0x03 | f64 bits: sign bit set ho to saare bits ulte, warna sirf sign bit flip; big-endian |
//! | Text | 0x04 | UTF-8, `0x00 -> 0x00 0xFF` escape, end `0x00 0x00` |
//! | Bytes | 0x05 | wahi escape + terminator |
//! | Json | 0x06 | serialized text, wahi escape (**key mein nahi**) |
//! | Vector | 0x07 | `u32` BE len + f32 little-endian (**key mein nahi**) |
//!
//! Har encoding **prefix-free** hai (koi doosre ka prefix nahi), isliye datums ko jodkar composite key banane par
//! tuple ka lexicographic order bachta hai, aur decode bina length ke ho jaata hai.
//!
//! **Descending**: poori datum encoding ke har byte ko ulta (`!b`) kar do. Prefix-free code ke liye ye order ulat deta hai.

use crate::datum::{canonical_f64, Datum};
use crate::error::{ModelError, Result};

const TAG_NULL: u8 = 0x00;
const TAG_BOOL: u8 = 0x01;
const TAG_INT: u8 = 0x02;
const TAG_FLOAT: u8 = 0x03;
const TAG_TEXT: u8 = 0x04;
const TAG_BYTES: u8 = 0x05;
const TAG_JSON: u8 = 0x06;
const TAG_VECTOR: u8 = 0x07;

/// Sort ki disha (clustering columns ke liye).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortOrder {
    /// Chhota pehle.
    Asc,
    /// Bada pehle.
    Desc,
}

// 0x00 ko escape karke likho, phir `00 00` terminator.
fn push_escaped(out: &mut Vec<u8>, bytes: &[u8]) {
    for &b in bytes {
        out.push(b);
        if b == 0 {
            out.push(0xFF);
        }
    }
    out.extend_from_slice(&[0, 0]);
}

// Float bits ko aise u64 mein badlo jiska unsigned order = f64 ka total order.
fn float_to_ordered(x: f64) -> u64 {
    let bits = canonical_f64(x).to_bits();
    if bits >> 63 == 1 {
        !bits
    } else {
        bits ^ (1 << 63)
    }
}

fn ordered_to_float(v: u64) -> f64 {
    let bits = if v >> 63 == 1 { v ^ (1 << 63) } else { !v };
    f64::from_bits(bits)
}

/// Ek datum ko `out` mein likho (value mode: sab types, Json/Vector samet). Order-preserving jahan tak type allow kare.
pub fn encode_datum(out: &mut Vec<u8>, d: &Datum) {
    match d {
        Datum::Null => out.push(TAG_NULL),
        Datum::Bool(b) => out.extend_from_slice(&[TAG_BOOL, u8::from(*b)]),
        Datum::Int(v) => {
            out.push(TAG_INT);
            out.extend_from_slice(&((*v as u64) ^ (1 << 63)).to_be_bytes());
        }
        Datum::Float(v) => {
            out.push(TAG_FLOAT);
            out.extend_from_slice(&float_to_ordered(*v).to_be_bytes());
        }
        Datum::Text(s) => {
            out.push(TAG_TEXT);
            push_escaped(out, s.as_bytes());
        }
        Datum::Bytes(b) => {
            out.push(TAG_BYTES);
            push_escaped(out, b);
        }
        Datum::Json(v) => {
            out.push(TAG_JSON);
            push_escaped(out, v.to_string().as_bytes());
        }
        Datum::Vector(v) => {
            out.push(TAG_VECTOR);
            out.extend_from_slice(&(v.len() as u32).to_be_bytes());
            for x in v {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
    }
}

/// Key mein use ho sakne wale datum ko likho; Json/Vector par `NotKeyable`. `order` Desc ho to bytes ulte.
pub fn encode_key_datum(out: &mut Vec<u8>, d: &Datum, order: SortOrder) -> Result<()> {
    if matches!(d, Datum::Json(_) | Datum::Vector(_)) {
        return Err(ModelError::NotKeyable(d.type_name()));
    }
    let start = out.len();
    encode_datum(out, d);
    if order == SortOrder::Desc {
        out[start..].iter_mut().for_each(|b| *b = !*b);
    }
    Ok(())
}

/// Datums ki list ka composite key (sab ascending).
pub fn encode_key(datums: &[Datum]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for d in datums {
        encode_key_datum(&mut out, d, SortOrder::Asc)?;
    }
    Ok(out)
}

fn bad(msg: &str) -> ModelError {
    ModelError::Decode(msg.to_string())
}

// `input` se `n` bytes lo.
fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    if input.len() < n {
        return Err(bad("bytes kam hain"));
    }
    let (head, tail) = input.split_at(n);
    *input = tail;
    Ok(head)
}

// Escaped bytes padho (terminator `00 00` tak).
fn take_escaped(input: &mut &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let b = take(input, 1)?[0];
        if b != 0 {
            out.push(b);
            continue;
        }
        match take(input, 1)?[0] {
            0x00 => return Ok(out),
            0xFF => out.push(0),
            _ => return Err(bad("galat escape")),
        }
    }
}

/// `input` ke shuru se ek datum decode karo aur `input` aage badhao.
pub fn decode_datum(input: &mut &[u8]) -> Result<Datum> {
    match take(input, 1)?[0] {
        TAG_NULL => Ok(Datum::Null),
        TAG_BOOL => match take(input, 1)?[0] {
            0 => Ok(Datum::Bool(false)),
            1 => Ok(Datum::Bool(true)),
            _ => Err(bad("bool byte galat")),
        },
        TAG_INT => {
            let raw = u64::from_be_bytes(take(input, 8)?.try_into().map_err(|_| bad("int"))?);
            Ok(Datum::Int((raw ^ (1 << 63)) as i64))
        }
        TAG_FLOAT => {
            let raw = u64::from_be_bytes(take(input, 8)?.try_into().map_err(|_| bad("float"))?);
            Ok(Datum::Float(ordered_to_float(raw)))
        }
        TAG_TEXT => String::from_utf8(take_escaped(input)?)
            .map(Datum::Text)
            .map_err(|_| bad("text UTF-8 nahi hai")),
        TAG_BYTES => Ok(Datum::Bytes(take_escaped(input)?)),
        TAG_JSON => {
            let text =
                String::from_utf8(take_escaped(input)?).map_err(|_| bad("json UTF-8 nahi hai"))?;
            serde_json::from_str(&text)
                .map(Datum::Json)
                .map_err(|e| ModelError::Decode(format!("json: {e}")))
        }
        TAG_VECTOR => {
            let len = u32::from_be_bytes(take(input, 4)?.try_into().map_err(|_| bad("vector len"))?)
                as usize;
            // Jhoota bada len allocation na karaye: bytes se mel khao.
            if len > input.len() / 4 {
                return Err(bad("vector len bytes se zyada"));
            }
            let raw = take(input, len * 4)?;
            Ok(Datum::Vector(
                raw.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect(),
            ))
        }
        _ => Err(bad("anjaana tag")),
    }
}

/// Descending ke liye ulte kiye bytes ko wapas seedha karke decode.
pub fn decode_datum_desc(input: &mut &[u8]) -> Result<Datum> {
    // Pehle poora input seedha karo (hum length nahi jaante), decode karo, phir jitna use hua utna aage badhao.
    let flipped: Vec<u8> = input.iter().map(|b| !b).collect();
    let mut view: &[u8] = &flipped;
    let datum = decode_datum(&mut view)?;
    let used = flipped.len() - view.len();
    *input = &input[used..];
    Ok(datum)
}

/// Composite key ke saare datums decode (sab ascending); poora input khatam hona chahiye.
pub fn decode_key(mut input: &[u8]) -> Result<Vec<Datum>> {
    let mut out = Vec::new();
    while !input.is_empty() {
        out.push(decode_datum(&mut input)?);
    }
    Ok(out)
}
