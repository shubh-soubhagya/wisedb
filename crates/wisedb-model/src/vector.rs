//! Vector support: stored bytes, distance functions. Distance hamesha **chhota = nazdeek**.
//!
//! - `L2`: Euclidean distance (sqrt ke saath).
//! - `Cosine`: `1 - cos(a, b)`; koi zero vector ho to `1.0` (angle tay nahi, "bilkul nazdeek nahi").
//! - `Dot`: `-dot(a, b)` (bada dot product = zyada milta-julta, isliye ulta).
//!
//! Accumulation f32 mein, 8 lanes mein bantke (SIMD-friendly). Pehle f64 tha: Day 19 par HNSW build bahut dheema nikla.

use crate::error::{ModelError, Result};
use crate::schema::Metric;

// 8 alag accumulators: compiler inhe SIMD lanes mein badal deta hai (ek hi accumulator hone par har add pichhle par
// nirbhar hota hai, vectorize nahi hota). f64 se f32 par aane se HNSW build ~kai guna tez hua (Day 19 naap).
const LANES: usize = 8;

fn sum_sq_diff(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let (ca, ta) = a.as_chunks::<LANES>();
    let (cb, tb) = b.as_chunks::<LANES>();
    let mut acc = [0f32; LANES];
    for (x, y) in ca.iter().zip(cb) {
        for i in 0..LANES {
            let d = x[i] - y[i];
            acc[i] += d * d;
        }
    }
    let mut sum: f32 = acc.iter().sum();
    for (x, y) in ta.iter().zip(tb) {
        let d = x - y;
        sum += d * d;
    }
    sum
}

// (dot, |a|^2, |b|^2) ek hi pass mein.
fn dot_norms(a: &[f32], b: &[f32]) -> (f32, f32, f32) {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let (ca, ta) = a.as_chunks::<LANES>();
    let (cb, tb) = b.as_chunks::<LANES>();
    let (mut dot, mut na, mut nb) = ([0f32; LANES], [0f32; LANES], [0f32; LANES]);
    for (x, y) in ca.iter().zip(cb) {
        for i in 0..LANES {
            dot[i] += x[i] * y[i];
            na[i] += x[i] * x[i];
            nb[i] += y[i] * y[i];
        }
    }
    let (mut d, mut p, mut q) = (
        dot.iter().sum::<f32>(),
        na.iter().sum::<f32>(),
        nb.iter().sum::<f32>(),
    );
    for (x, y) in ta.iter().zip(tb) {
        d += x * y;
        p += x * x;
        q += y * y;
    }
    (d, p, q)
}

/// `a` aur `b` ke beech distance. Dono ki length barabar honi chahiye (caller check karta hai; warna chhota wala).
pub fn distance(metric: Metric, a: &[f32], b: &[f32]) -> f32 {
    match metric {
        Metric::L2 => sum_sq_diff(a, b).sqrt(),
        Metric::Dot => -dot_norms(a, b).0,
        Metric::Cosine => {
            let (dot, na, nb) = dot_norms(a, b);
            if na == 0.0 || nb == 0.0 {
                return 1.0;
            }
            // Rounding se cos ke [-1, 1] se bahar jaane se bachao.
            1.0 - (dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0)
        }
    }
}

/// Vector ko storage bytes mein (f32 little-endian, koi header nahi: length = bytes / 4).
pub fn encode_vector(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

/// Storage bytes se vector. Length 4 ka guna nahi ya `dim` se alag ho to `Decode`.
pub fn decode_vector(bytes: &[u8], dim: usize) -> Result<Vec<f32>> {
    if bytes.len() != dim * 4 {
        return Err(ModelError::Decode(format!(
            "vector {} bytes ka hai, {} chahiye",
            bytes.len(),
            dim * 4
        )));
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect())
}

/// NaN / infinity wale vector distance ko bekaar kar dete hain: store aur query dono mein mana.
pub fn is_finite(v: &[f32]) -> bool {
    v.iter().all(|x| x.is_finite())
}
