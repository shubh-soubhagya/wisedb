//! Scalar quantization: har dimension ek byte.
//!
//! Har dimension ka apna shuru (`low`), par kadam (`step`) **sabka ek**: tab `u8` codes ka seedha integer squared L2 hi
//! (guna `step^2`) distance hai, aur SIMD mein float banana nahi padta. Har dimension ka alag kadam chhote range wale
//! dimensions ko behtar rakhta, par distance mein har jagah float guna maangta.

use super::{float_at, floats, put_floats, Quantizer, Table, Work};
use crate::simd::{self, Kernels};

// Itne sample kaafi: sirf range chahiye.
const MAX_SAMPLE: usize = 20_000;
// Dono sire se itna hissa chhodte hain (`1 / TRIM`): ek ajeeb value poore range ko na khiche.
const TRIM: usize = 1_000;

/// Scalar int8 quantizer.
#[derive(Clone, Debug)]
pub struct Sq8 {
    low: Vec<f32>,
    step: f32,
    kernels: &'static Kernels,
}

impl Sq8 {
    /// Untrained.
    pub fn new(dim: usize) -> Self {
        Self {
            low: vec![0.0; dim],
            step: 1.0,
            kernels: simd::detect(),
        }
    }

    #[inline]
    fn code(&self, d: usize, x: f32) -> u8 {
        ((x - self.low[d]) / self.step).round() as u8 // range se bahar: `as` 0..=255 par rok deta hai
    }

    fn value(&self, d: usize, c: u8) -> f32 {
        self.low[d] + f32::from(c) * self.step
    }

    pub(super) fn write(&self, out: &mut Vec<u8>) {
        put_floats(out, &[self.step]);
        put_floats(out, &self.low);
    }

    pub(super) fn read(dim: usize, bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 4 {
            return None;
        }
        let step = float_at(bytes, 0);
        let low = floats(&bytes[4..], dim)?;
        (step.is_finite() && step > 0.0).then(|| Self {
            low,
            step,
            ..Self::new(0)
        })
    }
}

impl Quantizer for Sq8 {
    fn train(&mut self, sample: &[&[f32]], work: &Work<'_>) -> bool {
        let every = sample.len().div_ceil(MAX_SAMPLE).max(1);
        let picked: Vec<&[f32]> = sample.iter().step_by(every).copied().collect();
        if picked.is_empty() {
            return false;
        }
        let trim = picked.len() / TRIM;
        let mut ranges = vec![(0f32, 0f32); self.low.len()];
        let done = work.each(ranges.iter_mut().enumerate(), |(d, range)| {
            let mut column: Vec<f32> = picked.iter().map(|v| v[d]).collect();
            let last = column.len() - 1;
            let low = *column.select_nth_unstable_by(trim, f32::total_cmp).1;
            let high = *column.select_nth_unstable_by(last - trim, f32::total_cmp).1;
            *range = (low, high);
        });
        let widest = ranges.iter().map(|r| r.1 - r.0).fold(0f32, f32::max);
        self.low = ranges.iter().map(|r| r.0).collect();
        // Saare vectors ek jaise: koi bhi kadam chalega, bas 0 nahi.
        self.step = if widest > 0.0 && widest.is_finite() {
            (widest / 255.0).max(f32::MIN_POSITIVE)
        } else {
            1.0
        };
        done
    }

    fn code_len(&self) -> usize {
        self.low.len()
    }

    fn encode(&self, v: &[f32], code: &mut [u8]) -> f32 {
        let mut error = 0.0;
        for (d, (&x, c)) in v.iter().zip(code).enumerate() {
            *c = self.code(d, x);
            let e = x - self.value(d, *c);
            error += e * e;
        }
        error
    }

    fn distance_table(&self, q: &[f32], table: &mut Table) {
        table.bytes.clear();
        table
            .bytes
            .extend(q.iter().enumerate().map(|(d, &x)| self.code(d, x)));
    }

    #[inline]
    fn dist(&self, table: &Table, code: &[u8]) -> f32 {
        self.dist_codes(&table.bytes, code)
    }

    #[inline]
    fn dist_codes(&self, a: &[u8], b: &[u8]) -> f32 {
        (self.kernels.l2sq_u8)(a, b) as f32 * self.step * self.step
    }

    fn norm_sq(&self, _v: &[f32], code: &[u8]) -> f32 {
        let values = code.iter().enumerate().map(|(d, &c)| self.value(d, c));
        values.map(|x| x * x).sum()
    }

    fn memory_bytes(&self) -> usize {
        self.low.len() * 4
    }
}
