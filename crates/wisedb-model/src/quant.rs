//! Vector quantization (Day 62): f32 vector ki jagah chhota code, aur code par seedha (approximate) distance.
//!
//! Teen quantizers, sab ek [`Quantizer`] trait ke peeche:
//! - [`Sq8`]: har dimension ek byte (4x chhota).
//! - [`Pq`]: `m` tukde, har tukda 256 centroids mein se ek (1 byte), distance lookup table se.
//! - [`Binary`]: har dimension ek bit + 2 chhote correction numbers (RaBitQ jaisa).
//!
//! **Saare quantizers sirf squared L2 ka andaaza dete hain.** Dot aur cosine usi se nikalte hain
//! (`q.v = (|q|^2 + |v|^2 - |q - v|^2) / 2`); iske liye graph har code ke saath `|v|^2` rakhta hai (`hnsw/codes.rs`).
//!
//! Code se nikla distance andaaza hai: candidates chunne ke liye, jawab dene ke liye nahi. Jawab asli f32 vectors se
//! dobara score hota hai (rerank).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::error::{ModelError, Result};
use crate::schema::Quantization;

mod binary;
mod pq;
mod sq8;
pub use binary::Binary;
pub use pq::Pq;
pub use sq8::Sq8;

/// Training / encoding ke threads, aur beech mein rokne ka ishaara (database band ho raha hai).
#[derive(Clone, Copy, Debug)]
pub struct Work<'a> {
    /// Kitne threads.
    pub threads: usize,
    /// `true` hote hi kaam adhoora chhod do.
    pub stop: &'a AtomicBool,
}

impl Work<'_> {
    pub(crate) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    // `items` ke tukde threads mein baanto (jo khaali ho wo agla utha le). `false` = beech mein roka gaya.
    pub(crate) fn each<T: Send>(
        &self,
        items: impl Iterator<Item = T>,
        f: impl Fn(T) + Sync,
    ) -> bool {
        let slots: Vec<Mutex<Option<T>>> = items.map(|x| Mutex::new(Some(x))).collect();
        let next = AtomicUsize::new(0);
        let run = || {
            while !self.stopped() {
                let Some(slot) = slots.get(next.fetch_add(1, Ordering::Relaxed)) else {
                    break;
                };
                let item = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(x) = item {
                    f(x);
                }
            }
        };
        std::thread::scope(|s| {
            for _ in 1..self.threads.min(slots.len()) {
                s.spawn(run);
            }
            run(); // ek hissa isi thread par
        });
        !self.stopped()
    }
}

/// Ek query ki taiyaari: isse har code ka distance sasta nikalta hai. Buffers queries ke beech dobara use hote hain.
#[derive(Clone, Debug, Default)]
pub struct Table {
    bytes: Vec<u8>,
    floats: Vec<f32>,
    planes: Vec<[u64; 4]>,
    // Binary: |q|^2 (centroid se), sabse chhota component, 4-bit ka kadam, components ka jod.
    norm_sq: f32,
    low: f32,
    step: f32,
    sum: f32,
}

/// Vector <-> code. Distance hamesha squared L2 ka andaaza hai.
pub trait Quantizer {
    /// `sample` (khaali nahi) se parameters seekho. `false` = `work.stop` se ruka: tab ye quantizer bekaar hai.
    fn train(&mut self, sample: &[&[f32]], work: &Work<'_>) -> bool;
    /// Ek code ke bytes.
    fn code_len(&self) -> usize;
    /// `v` ka code `code` mein ([`Self::code_len`] bytes). Lautata hai quantization error `|v - decode(code)|^2`.
    fn encode(&self, v: &[f32], code: &mut [u8]) -> f32;
    /// Query ki table banao.
    fn distance_table(&self, q: &[f32], table: &mut Table);
    /// Table wali query aur code ke beech squared L2 ka andaaza.
    fn dist(&self, table: &Table, code: &[u8]) -> f32;
    /// Do codes ke beech squared L2 ka andaaza (graph mein padosi chunne ke liye).
    fn dist_codes(&self, a: &[u8], b: &[u8]) -> f32;
    /// `v` ka `|v|^2`, usi roop ka jise [`Self::dist`] dekhta hai (jahan code se vector banta hai wahan us vector ka).
    fn norm_sq(&self, v: &[f32], code: &[u8]) -> f32;
    /// Parameters (centroids waghera) ki RAM: poore index par ek hi baar.
    fn memory_bytes(&self) -> usize;
}

/// Teeno mein se ek quantizer (trained).
#[derive(Clone, Debug)]
pub enum Codec {
    /// Scalar int8.
    Sq8(Sq8),
    /// Product quantization.
    Pq(Pq),
    /// Sign bits.
    Binary(Binary),
}

// Har method andar wale ko.
macro_rules! each {
    ($self:expr, $q:ident => $body:expr) => {
        match $self {
            Codec::Sq8($q) => $body,
            Codec::Pq($q) => $body,
            Codec::Binary($q) => $body,
        }
    };
}

impl Quantizer for Codec {
    fn train(&mut self, sample: &[&[f32]], work: &Work<'_>) -> bool {
        each!(self, q => q.train(sample, work))
    }
    fn code_len(&self) -> usize {
        each!(self, q => q.code_len())
    }
    fn encode(&self, v: &[f32], code: &mut [u8]) -> f32 {
        each!(self, q => q.encode(v, code))
    }
    fn distance_table(&self, q: &[f32], table: &mut Table) {
        each!(self, x => x.distance_table(q, table))
    }
    #[inline]
    fn dist(&self, table: &Table, code: &[u8]) -> f32 {
        each!(self, q => q.dist(table, code))
    }
    fn dist_codes(&self, a: &[u8], b: &[u8]) -> f32 {
        each!(self, q => q.dist_codes(a, b))
    }
    fn norm_sq(&self, v: &[f32], code: &[u8]) -> f32 {
        each!(self, q => q.norm_sq(v, code))
    }
    fn memory_bytes(&self) -> usize {
        each!(self, q => q.memory_bytes())
    }
}

impl Codec {
    /// `kind` ka untrained quantizer (default settings). `None` = quantization nahi.
    pub fn new(kind: Quantization, dim: usize) -> Option<Self> {
        match kind {
            Quantization::None => None,
            Quantization::Sq8 => Some(Self::Sq8(Sq8::new(dim))),
            Quantization::Pq => Some(Self::Pq(Pq::new(dim, Pq::default_m(dim)))),
            Quantization::Binary => Some(Self::Binary(Binary::new(dim))),
        }
    }

    /// Kaunsa hai.
    pub fn kind(&self) -> Quantization {
        match self {
            Self::Sq8(_) => Quantization::Sq8,
            Self::Pq(_) => Quantization::Pq,
            Self::Binary(_) => Quantization::Binary,
        }
    }

    // Trained parameters file ke liye: saare f32 / u32 little-endian.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::Sq8(q) => q.write(&mut out),
            Self::Pq(q) => q.write(&mut out),
            Self::Binary(q) => q.write(&mut out),
        }
        out
    }

    // `to_bytes` ka ulta. Lambai ya values galat hon to error (file bharose layak nahi).
    pub(crate) fn from_bytes(kind: Quantization, dim: usize, bytes: &[u8]) -> Result<Self> {
        let codec = match kind {
            Quantization::None => None,
            Quantization::Sq8 => Sq8::read(dim, bytes).map(Self::Sq8),
            Quantization::Pq => Pq::read(dim, bytes).map(Self::Pq),
            Quantization::Binary => Binary::read(dim, bytes).map(Self::Binary),
        };
        codec.ok_or_else(|| ModelError::Decode("quantizer ke parameters galat".into()))
    }
}

fn put_floats(out: &mut Vec<u8>, xs: &[f32]) {
    out.extend(xs.iter().flat_map(|x| x.to_le_bytes()));
}

// Theek `n` finite f32, warna `None`.
fn floats(bytes: &[u8], n: usize) -> Option<Vec<f32>> {
    if bytes.len() != n.checked_mul(4)? {
        return None;
    }
    let out: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    out.iter().all(|x| x.is_finite()).then_some(out)
}

// Code ke andar rakha f32 (`at` byte se).
#[inline]
pub(crate) fn float_at(code: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([code[at], code[at + 1], code[at + 2], code[at + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::{self, Kind};

    fn vector(dim: usize, seed: u64) -> Vec<f32> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
        (0..dim)
            .map(|d| {
                x = x
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                // Har dimension ka apna center: offsets / centroid sach mein kaam karein.
                ((x >> 40) as f32 / 16_777_216.0) - 0.5 + (d % 5) as f32
            })
            .collect()
    }

    fn l2sq(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
    }

    fn trained(kind: Quantization, dim: usize, data: &[Vec<f32>]) -> Codec {
        let mut codec = Codec::new(kind, dim).unwrap();
        let sample: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
        let stop = AtomicBool::new(false);
        let work = Work {
            threads: 3,
            stop: &stop,
        };
        assert!(codec.train(&sample, &work));
        codec
    }

    const KINDS: [Quantization; 3] = [Quantization::Sq8, Quantization::Pq, Quantization::Binary];

    // Andaaze ka average relative farq asli squared L2 se: query-code aur code-code dono.
    #[test]
    fn estimates_are_close_to_the_real_distance() {
        for dim in [1, 7, 64, 100, 192] {
            let data: Vec<Vec<f32>> = (0..600).map(|i| vector(dim, i)).collect();
            for kind in KINDS {
                let codec = trained(kind, dim, &data);
                let codes: Vec<Vec<u8>> = data
                    .iter()
                    .map(|v| {
                        let mut c = vec![0; codec.code_len()];
                        codec.encode(v, &mut c);
                        c
                    })
                    .collect();
                let mut table = Table::default();
                let (mut asym, mut sym, mut real) = (0.0, 0.0, 0.0);
                for q in 0..20 {
                    let query = vector(dim, 10_000 + q);
                    codec.distance_table(&query, &mut table);
                    for i in 0..200 {
                        let want = l2sq(&query, &data[i]);
                        asym += (codec.dist(&table, &codes[i]) - want).abs();
                        let pair = l2sq(&data[q as usize], &data[i]);
                        sym += (codec.dist_codes(&codes[q as usize], &codes[i]) - pair).abs();
                        real += want;
                    }
                }
                let limit = match kind {
                    Quantization::Sq8 => 0.02,
                    // 1 dim ka ek bit: bas do hi jagah. Bade dim par andaaza sudharta hai.
                    Quantization::Binary if dim < 64 => 1.0,
                    _ => 0.25,
                };
                assert!(asym / real < limit, "{kind:?} {dim}d: {}", asym / real);
                assert!(sym / real < limit, "{kind:?} {dim}d sym: {}", sym / real);
            }
        }
    }

    // `encode` ka error sach mein doori hai: training jaise data par chhota, door ke data par bahut bada (drift isi se).
    #[test]
    fn error_grows_for_data_unlike_the_training_sample() {
        let data: Vec<Vec<f32>> = (0..500).map(|i| vector(32, i)).collect();
        for kind in KINDS {
            let codec = trained(kind, 32, &data);
            let mut code = vec![0; codec.code_len()];
            let mean = |shift: f32, code: &mut Vec<u8>| {
                (0..100)
                    .map(|i| {
                        let v: Vec<f32> = vector(32, 900 + i)
                            .iter()
                            .enumerate()
                            .map(|(d, x)| x + if d % 2 == 0 { shift } else { 0.0 })
                            .collect();
                        codec.encode(&v, code)
                    })
                    .sum::<f32>()
                    / 100.0
            };
            let (same, moved) = (mean(0.0, &mut code), mean(5.0, &mut code));
            assert!(moved > same * 3.0, "{kind:?}: {same} -> {moved}");
        }
    }

    // File ka chakkar: wahi codes, wahi distances. Kati hui ya NaN wali file error.
    #[test]
    fn parameters_survive_a_round_trip_and_bad_bytes_are_refused() {
        let data: Vec<Vec<f32>> = (0..400).map(|i| vector(20, i)).collect();
        for kind in KINDS {
            let codec = trained(kind, 20, &data);
            let bytes = codec.to_bytes();
            let back = Codec::from_bytes(kind, 20, &bytes).unwrap();
            let (mut a, mut b) = (vec![0; codec.code_len()], vec![0; back.code_len()]);
            let (ea, eb) = (
                codec.encode(&data[7], &mut a),
                back.encode(&data[7], &mut b),
            );
            assert_eq!((&a, ea), (&b, eb), "{kind:?}");
            let (mut ta, mut tb) = (Table::default(), Table::default());
            codec.distance_table(&data[9], &mut ta);
            back.distance_table(&data[9], &mut tb);
            assert_eq!(codec.dist(&ta, &a), back.dist(&tb, &b));

            assert!(Codec::from_bytes(kind, 20, &bytes[..bytes.len() - 1]).is_err());
            assert!(Codec::from_bytes(kind, 21, &bytes).is_err());
            let mut nan = bytes.clone();
            let at = nan.len() - 4;
            nan[at..].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(Codec::from_bytes(kind, 20, &nan).is_err(), "{kind:?}");
        }
        assert!(Codec::from_bytes(Quantization::None, 20, &[]).is_err());
    }

    // Saare vectors ek jaise, ya sample 256 se kam: na panic, na NaN.
    #[test]
    fn tiny_and_constant_samples_are_fine() {
        for kind in KINDS {
            for data in [
                vec![vec![2.0; 9]; 5],
                (0..5).map(|i| vector(9, i)).collect(),
            ] {
                let codec = trained(kind, 9, &data);
                let mut code = vec![0; codec.code_len()];
                assert!(codec.encode(&data[0], &mut code).is_finite());
                let mut table = Table::default();
                codec.distance_table(&data[0], &mut table);
                let d = codec.dist(&table, &code);
                assert!(d.is_finite() && d.abs() < 1.0, "{kind:?}: {d}");
                assert!(codec.dist_codes(&code, &code).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn stop_ends_training() {
        let data = [vec![1.0f32; 8], vec![2.0; 8]];
        let sample: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
        let stop = AtomicBool::new(true);
        let work = Work {
            threads: 2,
            stop: &stop,
        };
        for kind in KINDS {
            assert!(!Codec::new(kind, 8).unwrap().train(&sample, &work));
        }
    }

    // Integer kernels har CPU par bilkul wahi jawab dein, har lambai par (saare tail raaste).
    #[test]
    fn integer_kernels_are_equal_to_the_scalar_loop() {
        let base = simd::kernels(Kind::Portable).unwrap();
        let bytes = |seed: u64, n: usize| -> Vec<u8> {
            vector(n, seed)
                .iter()
                .map(|x| (x * 997.0) as i32 as u8)
                .collect()
        };
        for n in (0..200).chain([1536, 4096]) {
            let (a, b) = (bytes(1, n), bytes(2, n));
            let want: u32 = a
                .iter()
                .zip(&b)
                .map(|(&x, &y)| (i32::from(x) - i32::from(y)).pow(2) as u32)
                .sum();
            let planes: Vec<[u64; 4]> = (0..n as u64 / 8)
                .map(|i| {
                    [
                        i.wrapping_mul(0x9E37_79B9_7F4A_7C15),
                        !i,
                        i << 40,
                        u64::MAX / (i + 1),
                    ]
                })
                .collect();
            for kind in [Kind::Portable, Kind::Avx2, Kind::Avx512, Kind::Neon] {
                let Some(k) = simd::kernels(kind) else {
                    continue;
                };
                assert_eq!((k.l2sq_u8)(&a, &b), want, "{kind:?} {n}");
                assert_eq!((k.bit_dot)(&a, &planes), (base.bit_dot)(&a, &planes));
            }
        }
        // Sabse bada mumkin jawab bhi u32 mein samata hai.
        let (zero, full) = (vec![0u8; 65_535], vec![255u8; 65_535]);
        for kind in [Kind::Portable, Kind::Avx2] {
            let Some(k) = simd::kernels(kind) else {
                continue;
            };
            assert_eq!((k.l2sq_u8)(&zero, &full), 65_535 * 65_025, "{kind:?}");
        }
        // Bit kernel ka matlab: bits 0 aur 2 par query 5 aur 9.
        let mut plane = [0u64; 4];
        for (bit, value) in [(0, 5u64), (1, 15), (2, 9)] {
            for (j, p) in plane.iter_mut().enumerate() {
                *p |= (value >> j & 1) << bit;
            }
        }
        assert_eq!((base.bit_dot)(&5u64.to_le_bytes(), &[plane]), (2, 14));
    }
}
