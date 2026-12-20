//! Vector support: stored bytes, distance functions. Distance hamesha **chhota = nazdeek**.
//!
//! - `L2`: Euclidean distance (sqrt ke saath).
//! - `Cosine`: `1 - cos(a, b)`; koi zero vector ho to `1.0` (angle tay nahi, "bilkul nazdeek nahi").
//! - `Dot`: `-dot(a, b)` (bada dot product = zyada milta-julta, isliye ulta).
//!
//! Accumulation f64 mein hoti hai (f32 mein bade dim par error badhta hai), phir f32 mein lautta hai.

use crate::error::{ModelError, Result};
use crate::schema::Metric;

/// `a` aur `b` ke beech distance. Dono ki length barabar honi chahiye (caller check karta hai; warna chhota wala).
pub fn distance(metric: Metric, a: &[f32], b: &[f32]) -> f32 {
    match metric {
        Metric::L2 => {
            let s: f64 = a
                .iter()
                .zip(b)
                .map(|(x, y)| {
                    let d = f64::from(*x) - f64::from(*y);
                    d * d
                })
                .sum();
            s.sqrt() as f32
        }
        Metric::Dot => {
            let s: f64 = a
                .iter()
                .zip(b)
                .map(|(x, y)| f64::from(*x) * f64::from(*y))
                .sum();
            (-s) as f32
        }
        Metric::Cosine => {
            let (mut dot, mut na, mut nb) = (0f64, 0f64, 0f64);
            for (x, y) in a.iter().zip(b) {
                let (x, y) = (f64::from(*x), f64::from(*y));
                dot += x * y;
                na += x * x;
                nb += y * y;
            }
            if na == 0.0 || nb == 0.0 {
                return 1.0;
            }
            // Rounding se cos ke [-1, 1] se bahar jaane se bachao.
            (1.0 - (dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0)) as f32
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
