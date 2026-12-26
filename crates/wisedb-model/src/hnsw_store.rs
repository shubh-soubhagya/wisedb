//! HNSW ki memory layout (Day 59): vectors aur neighbour lists. Har layout ke do roop hain (purana nested `Vec`, naya
//! flat) taaki `HnswOptions` se A/B naap sakein.
//!
//! Flat vectors: ek lamba buffer, node `i` ka vector `i * padded` floats par; `padded` = `dim` 16 ke guna tak (64 byte =
//! ek cache line), aur buffer 64-byte aligned. Alag-alag `Vec` ke pointer peechha karne ka cache miss khatam.
//!
//! Flat links (sirf layer 0, jahan 100% nodes hain): `[count, n1 .. n_2M]` ke pakke slots. Upar ki layers mein bahut kam
//! nodes hote hain, wo alag map mein.

use std::collections::HashMap;

use crate::simd::prefetch;

// 16 f32 = 64 bytes: ek cache line, aur AVX-512 ka ek register.
const BLOCK: usize = 16;
// Prefetch mein ek vector ki zyada se zyada itni cache lines (1536d = 96 lines; saari mangwana cache ko bhar deta).
const PREFETCH_LINES: usize = 8;

#[derive(Clone, Copy, Debug)]
#[repr(C, align(64))]
struct Block([f32; BLOCK]);

/// `dim` ko 16 ke guna tak badhao.
fn padded(dim: usize) -> usize {
    dim.div_ceil(BLOCK) * BLOCK
}

/// Aligned flat vector buffer.
#[derive(Debug)]
pub(crate) struct Aligned {
    blocks: Vec<Block>,
    dim: usize,
}

impl Aligned {
    pub(crate) fn new(dim: usize) -> Self {
        Self {
            blocks: Vec::new(),
            dim,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.blocks.len() / self.per_node().max(1)
    }

    pub(crate) fn dim(&self) -> usize {
        self.dim
    }

    /// Theek itne aur vectors ki jagah (dugna karke RAM barbaad nahi).
    pub(crate) fn reserve_exact(&mut self, extra: usize) {
        self.blocks.reserve_exact(extra * self.per_node());
    }

    /// Li hui RAM (khaali jagah samet).
    pub(crate) fn memory_bytes(&self) -> usize {
        self.blocks.capacity() * std::mem::size_of::<Block>()
    }

    /// Vector `i` badlo.
    pub(crate) fn set(&mut self, i: usize, v: &[f32]) {
        let per = self.per_node();
        let blocks = &mut self.blocks[i * per..(i + 1) * per];
        for (b, chunk) in blocks.iter_mut().zip(v.chunks(BLOCK)) {
            b.0[..chunk.len()].copy_from_slice(chunk);
        }
    }

    fn per_node(&self) -> usize {
        self.dim.div_ceil(BLOCK)
    }

    pub(crate) fn push(&mut self, v: &[f32]) {
        for chunk in v.chunks(BLOCK) {
            let mut b = Block([0.0; BLOCK]); // bacha hua hissa zero (padding)
            b.0[..chunk.len()].copy_from_slice(chunk);
            self.blocks.push(b);
        }
    }

    // Node `i` ka vector: sirf asli `dim` values. Padding sirf alignment ke liye hai; use jodne mein shamil karte to
    // jodne ka kram (aur last bit) nested layout se alag hota.
    #[inline]
    pub(crate) fn get(&self, i: usize) -> &[f32] {
        let per = self.per_node();
        let blocks = &self.blocks[i * per..(i + 1) * per];
        // SAFETY: `Block` `repr(C)` hai aur sirf `[f32; BLOCK]`, to `per` lagataar blocks = `per * BLOCK` lagataar f32.
        // Slice `blocks` ke andar hi hai aur usi ke lifetime se bandha hai.
        let all = unsafe { std::slice::from_raw_parts(blocks.as_ptr().cast::<f32>(), per * BLOCK) };
        &all[..self.dim]
    }
}

/// Vectors ka storage.
#[derive(Debug)]
pub(crate) enum Vectors {
    /// Purana: har node ka apna `Vec`.
    Nested(Vec<Vec<f32>>),
    /// Ek aligned buffer.
    Flat(Aligned),
    /// Half precision (memory aadhi): flat buffer, har node `dim` values.
    #[cfg(feature = "vec-f16")]
    F16(Vec<half::f16>, usize),
}

impl Vectors {
    pub(crate) fn new(flat: bool, dim: usize) -> Self {
        if flat {
            Self::Flat(Aligned::new(dim))
        } else {
            Self::Nested(Vec::new())
        }
    }

    // Usi kism ka khaali storage (reorder ke liye).
    pub(crate) fn empty_like(&self, dim: usize) -> Self {
        match self {
            Self::Nested(_) => Self::new(false, dim),
            Self::Flat(_) => Self::new(true, dim),
            #[cfg(feature = "vec-f16")]
            Self::F16(..) => Self::F16(Vec::new(), dim),
        }
    }

    /// `nodes` aur vectors ke liye jagah pehle se.
    pub(crate) fn reserve(&mut self, nodes: usize) {
        match self {
            Self::Nested(all) => all.reserve(nodes),
            Self::Flat(a) => a.blocks.reserve(nodes * a.per_node()),
            #[cfg(feature = "vec-f16")]
            Self::F16(all, dim) => all.reserve(nodes * *dim),
        }
    }

    pub(crate) fn push(&mut self, v: &[f32]) {
        match self {
            Self::Nested(all) => all.push(v.to_vec()),
            Self::Flat(a) => a.push(v),
            #[cfg(feature = "vec-f16")]
            Self::F16(all, _) => all.extend(v.iter().map(|&x| half::f16::from_f32(x))),
        }
    }

    // Ek node ke vector ki RAM.
    pub(crate) fn bytes_per_node(&self, dim: usize) -> usize {
        match self {
            Self::Nested(_) => dim * 4 + std::mem::size_of::<Vec<f32>>(),
            Self::Flat(_) => padded(dim) * 4,
            #[cfg(feature = "vec-f16")]
            Self::F16(..) => dim * 2,
        }
    }

    /// f32 slice. f16 storage mein `buf` mein decode karke.
    #[inline]
    pub(crate) fn get<'a>(&'a self, n: u32, buf: &'a mut Vec<f32>) -> &'a [f32] {
        let _ = &buf; // f16 ke bina kaam nahi aata
        match self {
            Self::Nested(all) => &all[n as usize],
            Self::Flat(a) => a.get(n as usize),
            #[cfg(feature = "vec-f16")]
            Self::F16(all, dim) => {
                use half::slice::HalfFloatSliceExt;
                let row = &all[n as usize * dim..(n as usize + 1) * dim];
                buf.resize(*dim, 0.0);
                row.convert_to_f32_slice(buf); // F16C ho to hardware se
                buf
            }
        }
    }

    /// f32 slice bina copy ke; f16 storage mein `None`.
    #[inline]
    pub(crate) fn slice(&self, n: u32) -> Option<&[f32]> {
        match self {
            Self::Nested(all) => Some(&all[n as usize]),
            Self::Flat(a) => Some(a.get(n as usize)),
            #[cfg(feature = "vec-f16")]
            Self::F16(..) => None,
        }
    }

    /// Node ke vector ki pehli cache lines mangwao.
    #[inline]
    pub(crate) fn prefetch(&self, n: u32) {
        let (ptr, bytes) = match self {
            Self::Nested(all) => {
                let v = &all[n as usize];
                (v.as_ptr().cast::<u8>(), v.len() * 4)
            }
            Self::Flat(a) => {
                let v = a.get(n as usize);
                (v.as_ptr().cast::<u8>(), v.len() * 4)
            }
            #[cfg(feature = "vec-f16")]
            Self::F16(all, dim) => {
                let v = &all[n as usize * dim..(n as usize + 1) * dim];
                (v.as_ptr().cast::<u8>(), v.len() * 2)
            }
        };
        for line in 0..bytes.div_ceil(64).min(PREFETCH_LINES) {
            prefetch(ptr.wrapping_add(line * 64));
        }
    }
}

/// Neighbour lists ka storage.
#[derive(Debug)]
pub(crate) enum Links {
    /// Purana: `[node][layer] -> Vec`.
    Nested(Vec<Vec<Vec<u32>>>),
    /// Layer 0 flat slots; upar ki layers map mein.
    Flat {
        /// Har node ke `1 + max0` slots: pehle ginti, phir neighbours.
        base: Vec<u32>,
        max0: usize,
        /// node -> layers 1..=level ki lists.
        upper: HashMap<u32, Vec<Vec<u32>>>,
    },
}

impl Links {
    pub(crate) fn new(flat: bool, max0: usize) -> Self {
        if flat {
            Self::Flat {
                base: Vec::new(),
                max0,
                upper: HashMap::new(),
            }
        } else {
            Self::Nested(Vec::new())
        }
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Nested(all) => all.len(),
            Self::Flat { base, max0, .. } => base.len() / (max0 + 1),
        }
    }

    /// `nodes` aur nodes ke liye jagah pehle se.
    pub(crate) fn reserve(&mut self, nodes: usize) {
        match self {
            Self::Nested(all) => all.reserve(nodes),
            Self::Flat { base, max0, .. } => base.reserve(nodes * (*max0 + 1)),
        }
    }

    pub(crate) fn push_node(&mut self, level: usize) {
        match self {
            Self::Nested(all) => all.push(vec![Vec::new(); level + 1]),
            Self::Flat { base, max0, upper } => {
                let n = (base.len() / (*max0 + 1)) as u32;
                base.resize(base.len() + *max0 + 1, 0);
                if level > 0 {
                    upper.insert(n, vec![Vec::new(); level]);
                }
            }
        }
    }

    // Ek node ki links ki RAM.
    pub(crate) fn bytes_per_node(&self, level: usize, m: usize) -> usize {
        let vec = std::mem::size_of::<Vec<u32>>();
        match self {
            Self::Nested(_) => (2 * m + level * m) * 4 + (level + 1) * vec + vec,
            Self::Flat { max0, .. } => (max0 + 1) * 4 + level * (m * 4 + vec),
        }
    }

    /// Node ka sabse ooncha layer.
    pub(crate) fn level(&self, n: u32) -> usize {
        match self {
            Self::Nested(all) => all[n as usize].len() - 1,
            Self::Flat { upper, .. } => upper.get(&n).map_or(0, Vec::len),
        }
    }

    /// Node ke `layer` par neighbours (layer node ke level tak hi).
    #[inline]
    pub(crate) fn get(&self, n: u32, layer: usize) -> &[u32] {
        match self {
            Self::Nested(all) => &all[n as usize][layer],
            Self::Flat { base, max0, upper } => {
                if layer == 0 {
                    let at = n as usize * (max0 + 1);
                    &base[at + 1..at + 1 + base[at] as usize]
                } else {
                    upper.get(&n).map_or(&[], |l| &l[layer - 1])
                }
            }
        }
    }

    /// Poori list badlo (`list` layer ki max lambai ke andar).
    pub(crate) fn set(&mut self, n: u32, layer: usize, list: &[u32]) {
        match self {
            Self::Nested(all) => all[n as usize][layer] = list.to_vec(),
            Self::Flat { base, max0, upper } => {
                if layer == 0 {
                    let at = n as usize * (*max0 + 1);
                    let len = list.len().min(*max0);
                    base[at] = len as u32;
                    base[at + 1..at + 1 + len].copy_from_slice(&list[..len]);
                } else if let Some(l) = upper.get_mut(&n) {
                    l[layer - 1] = list.to_vec();
                }
            }
        }
    }

    /// Ek neighbour jodo; list `max` par ho to kuch nahi aur `false`.
    pub(crate) fn push(&mut self, n: u32, layer: usize, x: u32, max: usize) -> bool {
        if self.get(n, layer).len() >= max {
            return false;
        }
        match self {
            Self::Nested(all) => all[n as usize][layer].push(x),
            Self::Flat { base, max0, upper } => {
                if layer == 0 {
                    let at = n as usize * (*max0 + 1);
                    let len = base[at] as usize;
                    base[at + 1 + len] = x;
                    base[at] += 1;
                } else if let Some(l) = upper.get_mut(&n) {
                    l[layer - 1].push(x);
                }
            }
        }
        true
    }

    /// Node ki list ko cache mein mangwao (agle expansion ke liye).
    #[inline]
    pub(crate) fn prefetch(&self, n: u32) {
        if let Self::Flat { base, max0, .. } = self {
            let at = n as usize * (max0 + 1);
            if at < base.len() {
                prefetch(base[at..].as_ptr().cast());
            }
        }
    }
}
