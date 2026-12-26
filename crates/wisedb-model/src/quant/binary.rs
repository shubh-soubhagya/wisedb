//! Binary quantization, RaBitQ (Gao & Long, 2024) ke tareeke se: har dimension ek bit + 2 correction numbers.
//!
//! 1. Data ke center `c` se farq `r = v - c` ko ek random rotation ghumata hai, taaki jaankari saare dimensions mein
//!    barabar bant jaaye (warna kuch hi signs kaam ke hote). Rotation = random signs + Walsh-Hadamard, 4 baar:
//!    `O(d log d)`, matrix rakhni nahi padti.
//! 2. Code = `r` ke signs. Saath mein `|r|^2` aur `factor = 2 |r|^2 / sum|r_i|`: isse `<r, q>` ka andaaza bina jhukaav
//!    (unbiased) ke aata hai.
//! 3. Query ko 4 bits per dimension mein gol karke distance = kuch AND + popcount.

use super::{float_at, floats, put_floats, Quantizer, Table, Work};
use crate::simd::{self, Kernels};

const ROUNDS: usize = 4;
// Rotation ke signs isi seed se: file mein rakhne ki zaroorat nahi. **Mat badlo** (purani files ke codes bekaar).
const SEED: u64 = 0x5EED_B175;
// `|r|^2` aur `factor`.
const EXTRA: usize = 8;

/// Sign-bit quantizer.
#[derive(Clone, Debug)]
pub struct Binary {
    center: Vec<f32>,
    // Bits ki ginti: `dim` se upar 64 ka agla guna.
    bits: usize,
    // `ROUNDS * bits` values, har ek +1 ya -1.
    signs: Vec<f32>,
    kernels: &'static Kernels,
}

// Walsh-Hadamard transform (lambai 2 ki power), lambai (norm) barqarar.
fn hadamard(x: &mut [f32]) {
    let mut half = 1;
    while half < x.len() {
        for block in x.chunks_exact_mut(half * 2) {
            let (a, b) = block.split_at_mut(half);
            for (p, q) in a.iter_mut().zip(b) {
                (*p, *q) = (*p + *q, *p - *q);
            }
        }
        half *= 2;
    }
    let scale = 1.0 / (x.len() as f32).sqrt();
    x.iter_mut().for_each(|v| *v *= scale);
}

impl Binary {
    /// Untrained.
    pub fn new(dim: usize) -> Self {
        let bits = dim.div_ceil(64).max(1) * 64;
        let mut state = SEED;
        let signs = (0..ROUNDS * bits)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                if state >> 63 == 1 {
                    1.0
                } else {
                    -1.0
                }
            })
            .collect();
        Self {
            center: vec![0.0; dim],
            bits,
            signs,
            kernels: simd::detect(),
        }
    }

    // `v - center` ghuma kar `out` mein (`bits` lamba).
    fn rotate(&self, v: &[f32], out: &mut Vec<f32>) {
        out.clear();
        out.extend(v.iter().zip(&self.center).map(|(x, c)| x - c));
        out.resize(self.bits, 0.0);
        // Hadamard sirf 2 ki power par: baari-baari shuru aur aakhir ka sabse bada tukda (beech mein overlap).
        let block = 1usize << self.bits.ilog2();
        for (round, signs) in self.signs.chunks_exact(self.bits).enumerate() {
            out.iter_mut().zip(signs).for_each(|(x, s)| *x *= s);
            let at = if round % 2 == 0 { 0 } else { self.bits - block };
            hadamard(&mut out[at..at + block]);
        }
    }

    fn norm_at(&self, code: &[u8]) -> f32 {
        float_at(code, self.bits / 8)
    }

    fn factor_at(&self, code: &[u8]) -> f32 {
        float_at(code, self.bits / 8 + 4)
    }

    pub(super) fn write(&self, out: &mut Vec<u8>) {
        put_floats(out, &self.center);
    }

    pub(super) fn read(dim: usize, bytes: &[u8]) -> Option<Self> {
        let center = floats(bytes, dim)?;
        Some(Self {
            center,
            ..Self::new(dim)
        })
    }
}

impl Quantizer for Binary {
    fn train(&mut self, sample: &[&[f32]], work: &Work<'_>) -> bool {
        if sample.is_empty() || work.stopped() {
            return false;
        }
        let mut sums = vec![0f64; self.center.len()];
        for v in sample {
            for (s, &x) in sums.iter_mut().zip(*v) {
                *s += f64::from(x);
            }
        }
        let n = sample.len() as f64;
        self.center = sums.iter().map(|s| (s / n) as f32).collect();
        true
    }

    fn code_len(&self) -> usize {
        self.bits / 8 + EXTRA
    }

    fn encode(&self, v: &[f32], code: &mut [u8]) -> f32 {
        let mut r = Vec::with_capacity(self.bits);
        self.rotate(v, &mut r);
        let (bits, extra) = code.split_at_mut(self.bits / 8);
        for (byte, xs) in bits.iter_mut().zip(r.as_chunks::<8>().0) {
            *byte = (0..8).fold(0, |b, i| b | u8::from(xs[i] > 0.0) << i);
        }
        let norm = (self.kernels.dot)(&r, &r);
        let sum: f32 = r.iter().map(|x| x.abs()).sum();
        let factor = if sum > 0.0 { 2.0 * norm / sum } else { 0.0 };
        extra[..4].copy_from_slice(&norm.to_le_bytes());
        extra[4..8].copy_from_slice(&factor.to_le_bytes());
        // Signs ki disha mein sabse achha andaaza `sum / bits` lambai ka hai; jo bacha wahi error.
        (norm - sum * sum / self.bits as f32).max(0.0)
    }

    fn distance_table(&self, q: &[f32], table: &mut Table) {
        let mut r = std::mem::take(&mut table.floats);
        self.rotate(q, &mut r);
        let (low, high) = r
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &x| (l.min(x), h.max(x)));
        let step = (high - low) / 15.0;
        table.norm_sq = (self.kernels.dot)(&r, &r);
        table.low = low;
        table.step = step;
        table.sum = r.iter().sum();
        table.planes.clear();
        table.planes.extend(r.as_chunks::<64>().0.iter().map(|xs| {
            let mut plane = [0u64; 4];
            for (i, x) in xs.iter().enumerate() {
                let level = if step > 0.0 {
                    ((x - low) / step).round() as u64 // 0..=15
                } else {
                    0
                };
                for (j, p) in plane.iter_mut().enumerate() {
                    *p |= (level >> j & 1) << i;
                }
            }
            plane
        }));
        table.floats = r;
    }

    #[inline]
    fn dist(&self, table: &Table, code: &[u8]) -> f32 {
        let (ones, weighted) = (self.kernels.bit_dot)(&code[..self.bits / 8], &table.planes);
        // Jahan bit 1 hai wahan query ka jod; `2 * positive - sum` = signs aur query ka dot.
        let positive = table.step * weighted as f32 + table.low * ones as f32;
        self.norm_at(code) + table.norm_sq - self.factor_at(code) * (2.0 * positive - table.sum)
    }

    fn dist_codes(&self, a: &[u8], b: &[u8]) -> f32 {
        let n = self.bits / 8;
        let (a_words, b_words) = (a[..n].as_chunks::<8>().0, b[..n].as_chunks::<8>().0);
        let differ: u32 = a_words
            .iter()
            .zip(b_words)
            .map(|(x, y)| (u64::from_ne_bytes(*x) ^ u64::from_ne_bytes(*y)).count_ones())
            .sum();
        // Random rotation ke baad do vectors ke alag signs ka hissa = unke beech ka kon / pi.
        let cos = (std::f32::consts::PI * differ as f32 / self.bits as f32).cos();
        let (na, nb) = (self.norm_at(a), self.norm_at(b));
        na + nb - 2.0 * (na * nb).sqrt() * cos
    }

    fn norm_sq(&self, v: &[f32], _code: &[u8]) -> f32 {
        (self.kernels.dot)(v, v) // andaaza asli vector ka hai, kisi decode hue vector ka nahi
    }

    fn memory_bytes(&self) -> usize {
        (self.center.len() + self.signs.len()) * 4
    }
}
