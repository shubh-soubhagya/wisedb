//! Vector support: stored bytes, distance functions. Distance hamesha **chhota = nazdeek**.
//!
//! - `L2`: Euclidean distance (sqrt ke saath).
//! - `Cosine`: `1 - cos(a, b)`; koi zero vector ho to `1.0` (angle tay nahi, "bilkul nazdeek nahi").
//! - `Dot`: `-dot(a, b)` (bada dot product = zyada milta-julta, isliye ulta).
//!
//! Accumulation f32 mein. Kernels (AVX2 / AVX-512 / NEON / portable) `simd.rs` mein, CPU dekh kar chune jaate hain.

use crate::error::{ModelError, Result};
use crate::schema::Metric;
use crate::simd::{self, Kernels, Kind};

// (dot, |a|^2, |b|^2) ek hi pass mein: SIMD kernel na ho to cosine isi se (teen alag pass se tez).
const LANES: usize = 8;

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

// Bina normalize kiye vectors ka cosine distance, diye hue kernel se.
pub(crate) fn score_cosine(k: &Kernels, a: &[f32], b: &[f32]) -> f32 {
    let (dot, na, nb) = if k.kind == Kind::Portable {
        dot_norms(a, b)
    } else {
        ((k.dot)(a, b), (k.dot)(a, a), (k.dot)(b, b))
    };
    if na == 0.0 || nb == 0.0 {
        return 1.0;
    }
    // Rounding se cos ke [-1, 1] se bahar jaane se bachao.
    1.0 - (dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0)
}

/// `a` aur `b` ke beech distance. Dono ki length barabar honi chahiye (caller check karta hai; warna chhota wala).
pub fn distance(metric: Metric, a: &[f32], b: &[f32]) -> f32 {
    let k = simd::detect();
    match metric {
        Metric::L2 => (k.l2sq)(a, b).sqrt(),
        Metric::Dot => -(k.dot)(a, b),
        Metric::Cosine => score_cosine(k, a, b),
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
