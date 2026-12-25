//! Dataset padhna: `.fvecs` / `.ivecs` (ann-benchmarks HDF5 ko `scripts/vecbench/convert.py` isme badalta hai),
//! synthetic data, aur recall ka hisaab.
//!
//! HDF5 seedha nahi padhte: `hdf5` crate ko C library (cmake) chahiye jo Windows par jhanjhat hai.
//!
//! `.fvecs` format: har vector = `u32 dim` (little-endian) ke baad `dim` f32. `.ivecs` wahi, i32 ke saath.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

/// Vectors ek lambe buffer mein: vector `i` = `data[i * dim .. (i + 1) * dim]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    /// Ek vector ki lambai.
    pub dim: usize,
    /// Saare vectors, ek ke baad ek.
    pub data: Vec<f32>,
}

impl Matrix {
    /// Kitne vectors hain.
    pub fn len(&self) -> usize {
        self.data.len().checked_div(self.dim).unwrap_or(0)
    }

    /// Koi vector nahi?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `i`-wan vector.
    pub fn row(&self, i: usize) -> &[f32] {
        &self.data[i * self.dim..(i + 1) * self.dim]
    }

    /// Sirf pehle `n` vectors rakho.
    pub fn truncate(&mut self, n: usize) {
        self.data.truncate(n.saturating_mul(self.dim));
    }
}

// Galat file ka error.
fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

// `[u32 n][n * 4 bytes]` records padho; `limit` records tak. Har record ke 4-byte tukde `f` ko do.
fn read_vecs(path: &Path, limit: usize, mut f: impl FnMut([u8; 4])) -> io::Result<usize> {
    let mut r = BufReader::new(File::open(path)?);
    let mut dim = 0usize;
    let mut row = Vec::new();
    for _ in 0..limit {
        let mut head = [0u8; 4];
        match r.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break, // file khatam
            Err(e) => return Err(e),
        }
        let d = u32::from_le_bytes(head) as usize;
        // Untrusted file: bekaar header se bada allocation na ho.
        if d == 0 || d > 1 << 16 || (dim != 0 && d != dim) {
            return Err(bad("vecs: dim galat"));
        }
        dim = d;
        row.resize(d * 4, 0);
        r.read_exact(&mut row)?;
        for c in row.as_chunks::<4>().0 {
            f(*c);
        }
    }
    Ok(dim)
}

/// `.fvecs` se pehle `limit` vectors.
pub fn read_fvecs(path: &Path, limit: usize) -> io::Result<Matrix> {
    let mut data = Vec::new();
    let dim = read_vecs(path, limit, |b| data.push(f32::from_le_bytes(b)))?;
    Ok(Matrix { dim, data })
}

/// `.ivecs` (ground truth ids): har query ke liye nearest ids.
pub fn read_ivecs(path: &Path, limit: usize) -> io::Result<Vec<Vec<u32>>> {
    let mut flat = Vec::new();
    let dim = read_vecs(path, limit, |b| flat.push(u32::from_le_bytes(b)))?;
    Ok(flat.chunks(dim.max(1)).map(<[u32]>::to_vec).collect())
}

/// `.fvecs` likho (tests aur synthetic data ke liye).
pub fn write_fvecs(path: &Path, m: &Matrix) -> io::Result<()> {
    let mut w = BufWriter::new(File::create(path)?);
    let dim = u32::try_from(m.dim).map_err(|_| bad("dim bahut bada"))?;
    for i in 0..m.len() {
        w.write_all(&dim.to_le_bytes())?;
        for x in m.row(i) {
            w.write_all(&x.to_le_bytes())?;
        }
    }
    w.flush()
}

/// Deterministic synthetic data: `clusters` centres ke aas-paas bikhre vectors (asli embeddings jaisa guchha).
/// Same `(n, dim, clusters, seed)` = same data.
pub fn synthetic(n: usize, dim: usize, clusters: usize, seed: u64) -> Matrix {
    let mut state = seed;
    // splitmix64 se (-1, 1) ke beech ek number.
    let mut next = move || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / 8_388_608.0 - 1.0
    };
    let centres: Vec<f32> = (0..clusters.max(1) * dim).map(|_| next()).collect();
    let mut data = Vec::with_capacity(n * dim);
    for i in 0..n {
        let c = i % clusters.max(1);
        for d in 0..dim {
            data.push(centres[c * dim + d] + next() * 0.3);
        }
    }
    Matrix { dim, data }
}

/// recall@k: `got` ke pehle `k` mein se kitne `truth` ke pehle `k` mein hain, `k` (ya truth chhota ho to uski
/// lambai) se bhaag.
pub fn recall(truth: &[u32], got: &[u32], k: usize) -> f64 {
    let want: HashSet<u32> = truth.iter().take(k).copied().collect();
    if want.is_empty() {
        return 1.0; // chahiye hi kuch nahi tha
    }
    // Dohraaya hua id do baar na gine.
    let have: HashSet<u32> = got.iter().take(k).copied().collect();
    have.intersection(&want).count() as f64 / want.len() as f64
}
