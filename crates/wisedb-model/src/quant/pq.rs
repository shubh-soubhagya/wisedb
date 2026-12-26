//! Product quantization: vector `m` tukdon mein, har tukde ki jagah uske sabse paas wale centroid ka number (1 byte).
//!
//! Query par har tukde ke 256 centroids se distance pehle nikal kar table mein (ADC); phir ek code ka distance = `m`
//! table lookups ka jod. Query khud compress nahi hoti.

use super::{floats, put_floats, Quantizer, Table, Work};
use crate::simd::{self, Kernels};

const CENTROIDS: usize = 256;
// k-means: itne chakkar, aur zyada se zyada itne sample (256 per centroid; aage fayda bahut kam).
const ROUNDS: usize = 12;
const MAX_SAMPLE: usize = CENTROIDS * 256;

/// Product quantizer, har tukda 8 bits.
#[derive(Clone, Debug)]
pub struct Pq {
    dim: usize,
    m: usize,
    // Tukda `i` ke centroids `CENTROIDS * start(i)` se, dimension-pehle: `[dim][centroid]`. Isse ek query component ka
    // saare 256 centroids se farq ek seedhe loop mein nikalta hai (compiler SIMD bana deta hai).
    centroids: Vec<f32>,
    kernels: &'static Kernels,
}

// Ek tukde `x` ka us tukde ke saare centroids se squared L2.
#[inline]
fn distances(centroids: &[f32], x: &[f32], out: &mut [f32; CENTROIDS]) {
    out.fill(0.0);
    for (&x, row) in x.iter().zip(centroids.as_chunks::<CENTROIDS>().0) {
        for (o, c) in out.iter_mut().zip(row) {
            let d = x - c;
            *o += d * d;
        }
    }
}

// Sabse chhota (barabari par chhota number).
fn nearest(d: &[f32; CENTROIDS]) -> (usize, f32) {
    let mut best = (0, d[0]);
    for (i, &x) in d.iter().enumerate() {
        if x < best.1 {
            best = (i, x);
        }
    }
    best
}

impl Pq {
    /// Untrained; `m` tukde (`1..=dim` mein laaya jaata hai).
    pub fn new(dim: usize, m: usize) -> Self {
        Self {
            dim,
            m: m.clamp(1, dim.max(1)),
            centroids: vec![0.0; dim * CENTROIDS],
            kernels: simd::detect(),
        }
    }

    /// `dim` ke liye default `m`: har 4 dimensions ka ek byte (f32 se 16x chhota).
    pub fn default_m(dim: usize) -> usize {
        dim.div_ceil(4)
    }

    // Tukda `i` ka pehla dimension. `dim` `m` se poora na bante to tukde ek-dimension alag ho sakte hain.
    fn start(&self, i: usize) -> usize {
        i * self.dim / self.m
    }

    // Tukda `i`: uske dimensions aur centroids.
    fn part(&self, i: usize) -> (std::ops::Range<usize>, &[f32]) {
        let dims = self.start(i)..self.start(i + 1);
        let at = dims.start * CENTROIDS..dims.end * CENTROIDS;
        (dims, &self.centroids[at])
    }

    pub(super) fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.m as u32).to_le_bytes());
        put_floats(out, &self.centroids);
    }

    pub(super) fn read(dim: usize, bytes: &[u8]) -> Option<Self> {
        let (head, rest) = bytes.split_at_checked(4)?;
        let m = u32::from_le_bytes(head.try_into().ok()?) as usize;
        if m == 0 || m > dim {
            return None;
        }
        Some(Self {
            dim,
            m,
            centroids: floats(rest, dim * CENTROIDS)?,
            kernels: simd::detect(),
        })
    }
}

// Ek tukde ka k-means (Lloyd). `data` = `n` tukde, ek ke baad ek. Deterministic: shuru ke centroids barabar doori par
// ke sample.
fn kmeans(data: &[f32], len: usize, centroids: &mut [f32], work: &Work<'_>) {
    let n = data.len() / len;
    let point = |i: usize| &data[i * len..(i + 1) * len];
    let put = |centroids: &mut [f32], c: usize, x: &[f32]| {
        for (d, &x) in x.iter().enumerate() {
            centroids[d * CENTROIDS + c] = x;
        }
    };
    for c in 0..CENTROIDS {
        put(centroids, c, point(c * n / CENTROIDS));
    }
    let mut d = [0f32; CENTROIDS];
    let mut errors: Vec<(f32, usize)> = Vec::with_capacity(n);
    for _ in 0..ROUNDS {
        if work.stopped() {
            return;
        }
        let mut sums = vec![0f64; CENTROIDS * len];
        let mut counts = [0usize; CENTROIDS];
        errors.clear();
        for i in 0..n {
            distances(centroids, point(i), &mut d);
            let (c, e) = nearest(&d);
            errors.push((e, i));
            counts[c] += 1;
            for (s, &x) in sums[c * len..].iter_mut().zip(point(i)) {
                *s += f64::from(x);
            }
        }
        // Khaali centroid ko sabse bure (sabse door) points do.
        let empty = counts.iter().filter(|&&c| c == 0).count().min(n);
        if empty > 0 && empty < n {
            errors.select_nth_unstable_by(empty, |a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        let mut worst = errors[..empty].iter();
        for (c, &count) in counts.iter().enumerate() {
            if count > 0 {
                for (d, s) in sums[c * len..(c + 1) * len].iter().enumerate() {
                    centroids[d * CENTROIDS + c] = (s / count as f64) as f32;
                }
            } else if let Some(&(e, i)) = worst.next() {
                if e > 0.0 {
                    put(centroids, c, point(i));
                }
            }
        }
    }
}

impl Quantizer for Pq {
    fn train(&mut self, sample: &[&[f32]], work: &Work<'_>) -> bool {
        let every = sample.len().div_ceil(MAX_SAMPLE).max(1);
        let picked: Vec<&[f32]> = sample.iter().step_by(every).copied().collect();
        if picked.is_empty() {
            return false;
        }
        let bounds: Vec<usize> = (0..=self.m).map(|i| self.start(i)).collect();
        // Har tukda apne aap mein alag problem: threads unhe baant lete hain.
        let mut parts = Vec::with_capacity(self.m);
        let mut rest = self.centroids.as_mut_slice();
        for w in bounds.windows(2) {
            let (mine, tail) = rest.split_at_mut((w[1] - w[0]) * CENTROIDS);
            parts.push((w[0]..w[1], mine));
            rest = tail;
        }
        work.each(parts.into_iter(), |(dims, centroids)| {
            let len = dims.len();
            let mut data = Vec::with_capacity(picked.len() * len);
            for v in &picked {
                data.extend_from_slice(&v[dims.clone()]);
            }
            kmeans(&data, len, centroids, work);
        })
    }

    fn code_len(&self) -> usize {
        self.m
    }

    fn encode(&self, v: &[f32], code: &mut [u8]) -> f32 {
        let mut d = [0f32; CENTROIDS];
        let mut error = 0.0;
        for (i, c) in code.iter_mut().enumerate().take(self.m) {
            let (dims, centroids) = self.part(i);
            distances(centroids, &v[dims], &mut d);
            let (best, e) = nearest(&d);
            *c = best as u8;
            error += e;
        }
        error
    }

    fn distance_table(&self, q: &[f32], table: &mut Table) {
        table.floats.resize(self.m * CENTROIDS, 0.0);
        let rows = table.floats.as_chunks_mut::<CENTROIDS>().0;
        for (i, row) in rows.iter_mut().enumerate() {
            let (dims, centroids) = self.part(i);
            distances(centroids, &q[dims], row);
        }
    }

    #[inline]
    fn dist(&self, table: &Table, code: &[u8]) -> f32 {
        let rows = table.floats.as_chunks::<CENTROIDS>().0;
        // 4 alag jod: CPU lookups saath-saath kar sake.
        let (rows4, rows_rest) = rows.as_chunks::<4>();
        let (code4, code_rest) = code.as_chunks::<4>();
        let mut s = [0f32; 4];
        for (r, c) in rows4.iter().zip(code4) {
            for j in 0..4 {
                s[j] += r[j][usize::from(c[j])];
            }
        }
        let rest = rows_rest.iter().zip(code_rest);
        s.iter().sum::<f32>() + rest.map(|(r, &c)| r[usize::from(c)]).sum::<f32>()
    }

    fn dist_codes(&self, a: &[u8], b: &[u8]) -> f32 {
        let mut sum = 0.0;
        for i in 0..self.m {
            let (_, centroids) = self.part(i);
            for row in centroids.as_chunks::<CENTROIDS>().0 {
                let d = row[usize::from(a[i])] - row[usize::from(b[i])];
                sum += d * d;
            }
        }
        sum
    }

    fn norm_sq(&self, _v: &[f32], code: &[u8]) -> f32 {
        let mut v = Vec::with_capacity(self.dim);
        for (i, &c) in code.iter().enumerate().take(self.m) {
            let (_, centroids) = self.part(i);
            let rows = centroids.as_chunks::<CENTROIDS>().0;
            v.extend(rows.iter().map(|row| row[usize::from(c)]));
        }
        (self.kernels.dot)(&v, &v)
    }

    fn memory_bytes(&self) -> usize {
        self.centroids.len() * 4
    }
}
