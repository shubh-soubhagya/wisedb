//! Day 62: graph ke nodes ke f32 vectors ki jagah compressed codes ([`crate::quant`]).
//!
//! [`Hnsw::quantize`] ke baad **graph mein f32 vectors nahi rehte**: raasta codes se, aur search ke nateeje andaaze wale
//! distance ke hain. Sahi jawab ke liye caller ko `Quantization::candidates` jitne candidates maang kar unhe asli vectors
//! se dobara score karna hota hai (DB unhe storage se padhta hai).
//!
//! Graph pehle poore f32 par banta hai, phir compress: isliye links utne hi achhe jitne bina quantization ke. Baad mein
//! aaye inserts codes par hi padosi chunte hain.

use std::sync::atomic::{AtomicU64, Ordering};

use super::Hnsw;
use crate::error::{ModelError, Result};
use crate::quant::{float_at, Codec, Quantizer, Table, Work};
use crate::schema::{Metric, Quantization};
use crate::simd::prefetch;

// Training ke liye itne vectors tak (saare index se barabar doori par).
const TRAIN_SAMPLE: usize = 100_000;
// Lagbhag har itne mein se ek vector training se bahar: drift ka base unhi se naapa jaata hai. Training wale vectors
// ka error (khaaskar PQ mein, thode data par) nakli taur par chhota hota hai aur bina drift ke retrain kara deta.
const HOLD_OUT: u64 = 10;
// Ek thread ek baar mein itne vectors encode karta hai.
const ENCODE_CHUNK: usize = 1024;
// Drift: training ke baad kam se kam itne naye vectors, aur unka average error training wale se itna guna.
const DRIFT_MIN_NEW: u64 = 1_000;
const DRIFT_RATIO: f64 = 1.5;
// Data ki aam lambai itne nodes se naapte hain.
const NORM_SAMPLE: usize = 1_000;

/// Training ke baad data kitna badla: naye vectors ka average quantization error vs training ke waqt ka.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Drift {
    /// Training ke waqt ke nodes.
    pub(crate) trained: u64,
    /// Usi data ka average error (training se bahar rakhe vectors par).
    pub(crate) base: f64,
    /// Uske baad jude nodes, aur unke errors ka jod.
    pub(crate) added: u64,
    pub(crate) added_error: f64,
}

impl Drift {
    /// Dobara train karna chahiye? Naye vectors kam se kam 20% hone chahiye: har retrain poora rebuild hai, to uska
    /// kharcha inserts ke anupaat mein hi rahe.
    pub(crate) fn needs_retrain(&self) -> bool {
        self.added >= DRIFT_MIN_NEW.max(self.trained / 5)
            && self.added_error > self.base * DRIFT_RATIO * self.added as f64
    }
}

/// Saare nodes ke codes, ek ke baad ek. Row = code, aur (dot / cosine mein) `|v|^2`.
#[derive(Debug)]
pub(crate) struct Codes {
    pub(super) codec: Codec,
    data: Vec<u8>,
    // Ek row ke bytes, aur usme code kitna.
    stride: usize,
    code: usize,
    pub(super) drift: Drift,
    // Dot: data ke vectors ki aam lambai (`set_rows` par rows se, file mein nahi). Baaki metrics mein 0.
    usual_norm: f32,
}

/// Taiyaar query: andar wala (cosine ho to unit) vector, aur codes ho to uski distance table.
#[derive(Debug, Default)]
pub(super) struct Query {
    // `v` asli query ka itna guna hai (sirf quantized dot search; warna `None`).
    pub(super) scale: Option<f32>,
    pub(super) v: Vec<f32>,
    pub(super) table: Table,
    pub(super) norm_sq: f32,
}

impl Codes {
    fn new(codec: Codec, metric: Metric) -> Self {
        let code = codec.code_len();
        // L2 ko norm nahi chahiye.
        let stride = code + if metric == Metric::L2 { 0 } else { 4 };
        Self {
            codec,
            data: Vec::new(),
            stride,
            code,
            drift: Drift::default(),
            usual_norm: 0.0,
        }
    }

    #[inline]
    fn row(&self, n: u32) -> &[u8] {
        &self.data[n as usize * self.stride..(n as usize + 1) * self.stride]
    }

    // `v` ki row `out` mein; lautata hai quantization error.
    fn encode(&self, v: &[f32], out: &mut [u8]) -> f32 {
        let (code, norm) = out.split_at_mut(self.code);
        let error = self.codec.encode(v, code);
        if !norm.is_empty() {
            norm.copy_from_slice(&self.codec.norm_sq(v, code).to_le_bytes());
        }
        error
    }

    // Squared L2 ke andaaze se metric ka andar wala score. `a`, `b` = dono ke `|v|^2`.
    #[inline]
    fn score(metric: Metric, l2: f32, a: f32, b: f32) -> f32 {
        match metric {
            Metric::L2 => l2,
            Metric::Dot => (l2 - a - b) * 0.5,
            // Zero vector: dot 0, distance 1 (f32 graph wala hi niyam).
            Metric::Cosine => 1.0 + (l2 - a - b) * 0.5,
        }
    }

    fn norm(&self, row: &[u8]) -> f32 {
        if self.stride == self.code {
            0.0
        } else {
            float_at(row, self.code)
        }
    }

    #[inline]
    pub(super) fn score_to(&self, metric: Metric, q: &Query, n: u32) -> f32 {
        let row = self.row(n);
        let l2 = self.codec.dist(&q.table, &row[..self.code]);
        Self::score(metric, l2, q.norm_sq, self.norm(row))
    }

    pub(super) fn score_nodes(&self, metric: Metric, a: u32, b: u32) -> f32 {
        let (a, b) = (self.row(a), self.row(b));
        let l2 = self.codec.dist_codes(&a[..self.code], &b[..self.code]);
        Self::score(metric, l2, self.norm(a), self.norm(b))
    }

    #[inline]
    pub(super) fn prefetch(&self, n: u32) {
        let row = self.row(n);
        for line in 0..row.len().div_ceil(64).min(8) {
            prefetch(row.as_ptr().wrapping_add(line * 64));
        }
        prefetch(row.as_ptr().wrapping_add(row.len() - 1)); // row cache line ke beech se shuru ho sakti hai
    }

    // Naye node ki row (`encode_row` se bani) jodo.
    pub(super) fn push(&mut self, row: &[u8], error: f32) {
        self.data.extend_from_slice(row);
        self.drift.added += 1;
        self.drift.added_error += f64::from(error);
    }

    pub(super) fn encode_row(&self, v: &[f32]) -> (Vec<u8>, f32) {
        let mut row = vec![0; self.stride];
        let error = self.encode(v, &mut row);
        (row, error)
    }

    pub(super) fn bytes_per_node(&self) -> usize {
        self.stride
    }

    // Nodes ko naye kram mein: `order[naya] = purana`.
    pub(super) fn reorder(&mut self, order: &[u32]) {
        let mut data = Vec::with_capacity(self.data.len());
        for &old in order {
            data.extend_from_slice(self.row(old));
        }
        self.data = data;
    }

    // ---- file

    pub(super) fn rows(&self, from: usize, to: usize) -> &[u8] {
        &self.data[from * self.stride..to * self.stride]
    }

    /// QUANT section: drift ka hisaab, phir codec ke parameters.
    pub(super) fn header(&self) -> Vec<u8> {
        let d = &self.drift;
        let mut out = Vec::new();
        for x in [
            d.trained,
            d.base.to_bits(),
            d.added,
            d.added_error.to_bits(),
        ] {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.extend(self.codec.to_bytes());
        out
    }

    /// [`Self::header`] ka ulta, abhi bina kisi row ke.
    pub(super) fn from_header(
        kind: Quantization,
        dim: usize,
        metric: Metric,
        bytes: &[u8],
    ) -> Result<Self> {
        let bad = || ModelError::Decode("quantization header chhota".into());
        let (head, params) = bytes.split_at_checked(32).ok_or_else(bad)?;
        let word = |i: usize| u64::from_le_bytes(head.as_chunks::<8>().0[i]);
        let drift = Drift {
            trained: word(0),
            base: f64::from_bits(word(1)),
            added: word(2),
            added_error: f64::from_bits(word(3)),
        };
        if !drift.base.is_finite() || !drift.added_error.is_finite() {
            return Err(bad());
        }
        let codec = Codec::from_bytes(kind, dim, params)?;
        Ok(Self {
            drift,
            ..Self::new(codec, metric)
        })
    }

    pub(super) fn set_rows(&mut self, metric: Metric, data: Vec<u8>) {
        self.data = data;
        if metric == Metric::Dot {
            let nodes = self.data.len() / self.stride;
            let every = nodes.div_ceil(NORM_SAMPLE).max(1);
            let norms = || {
                (0..nodes)
                    .step_by(every)
                    .map(|n| self.norm(self.row(n as u32)))
            };
            self.usual_norm = (norms().sum::<f32>() / norms().count().max(1) as f32).sqrt();
        }
    }
}

impl Hnsw {
    /// Graph mein vectors kis roop mein hain ([`Quantization::None`] = f32).
    pub fn quantization(&self) -> Quantization {
        self.codes
            .as_ref()
            .map_or(Quantization::None, |c| c.codec.kind())
    }

    /// Default settings wala `kind` codec `threads` threads par train karke vectors ko compress karo. Dekho
    /// [`Self::quantize_with`].
    pub fn quantize(&mut self, kind: Quantization, threads: usize) -> Result<()> {
        let Some(codec) = Codec::new(kind, self.dim) else {
            return Ok(()); // `None`: f32 hi rehne do
        };
        let stop = std::sync::atomic::AtomicBool::new(false);
        let work = Work {
            threads,
            stop: &stop,
        };
        self.quantize_with(codec, &work).map(|_| ())
    }

    /// `codec` ko isi graph ke vectors par train karo, har node ka code banao, aur **f32 vectors chhod do**. Links nahi
    /// badalte. Iske baad search ke distance andaaze hain (module doc). `false` = `work.stop` se ruka: graph pehle
    /// jaisa hi hai. Khaali ya pehle se quantized graph par error.
    pub fn quantize_with(&mut self, mut codec: Codec, work: &Work<'_>) -> Result<bool> {
        let refuse = |why: &str| Err(ModelError::InvalidSchema(format!("quantize: {why}")));
        let nodes = self.ids.len();
        if nodes == 0 || self.codes.is_some() {
            return refuse("khaali ya pehle se quantized graph");
        }
        if self.metric == Metric::Cosine && !self.normalizes() {
            return refuse("cosine ke liye `normalize_cosine` chahiye");
        }
        let every = nodes.div_ceil(TRAIN_SAMPLE).max(1);
        // Kram se nahi, hash se: data mein koi dohraav (jaise id ke hisaab se guchhe) ho to bhi chunaav barabar.
        let held_out = |n: usize| {
            let hash = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
            n > 0 && hash.is_multiple_of(HOLD_OUT)
        };
        let held = (0..nodes).filter(|&n| held_out(n)).count();
        let sample: Option<Vec<&[f32]>> = (0..nodes)
            .filter(|&n| !held_out(n))
            .step_by(every)
            .map(|n| n as u32)
            .map(|n| self.vectors.slice(n))
            .collect();
        let Some(sample) = sample else {
            return refuse("f16 vectors par nahi");
        };
        if !codec.train(&sample, work) {
            return Ok(false);
        }
        drop(sample);
        let mut codes = Codes::new(codec, self.metric);
        let mut data = vec![0u8; nodes * codes.stride];
        // Har tukde ka error jod (f64 bits), index se: threads ke kram se jod na badle.
        let errors: Vec<AtomicU64> = (0..nodes.div_ceil(ENCODE_CHUNK))
            .map(|_| AtomicU64::new(0))
            .collect();
        let chunks = data.chunks_mut(ENCODE_CHUNK * codes.stride).enumerate();
        let done = work.each(chunks, |(c, rows)| {
            let mut sum = 0f64;
            for (i, row) in rows.chunks_exact_mut(codes.stride).enumerate() {
                let n = c * ENCODE_CHUNK + i;
                if let Some(v) = self.vectors.slice(n as u32) {
                    let error = codes.encode(v, row);
                    if held == 0 || held_out(n) {
                        sum += f64::from(error);
                    }
                }
            }
            errors[c].store(sum.to_bits(), Ordering::Relaxed);
        });
        if !done {
            return Ok(false);
        }
        let total: f64 = errors
            .iter()
            .map(|e| f64::from_bits(e.load(Ordering::Relaxed)))
            .sum();
        codes.drift = Drift {
            trained: nodes as u64,
            base: total / if held == 0 { nodes } else { held } as f64,
            ..Drift::default()
        };
        codes.set_rows(self.metric, data);
        self.vectors = self.vectors.empty_like(self.dim); // f32 yahin chhoote
        self.codes = Some(codes);
        self.recount();
        Ok(true)
    }

    /// Naye data ka quantization error itna badh gaya ki codec dobara train hona chahiye?
    pub(crate) fn needs_retrain(&self) -> bool {
        self.codes.as_ref().is_some_and(|c| c.drift.needs_retrain())
    }

    // Poore graph ki RAM dobara gino.
    pub(super) fn recount(&mut self) {
        self.bytes = self.codes.as_ref().map_or(0, |c| c.codec.memory_bytes());
        for n in 0..self.ids.len() as u32 {
            self.count_node(self.links.level(n));
        }
    }

    // Query ko graph ke roop mein laao; codes ho to distance table bhi.
    //
    // Dot mein query ko data jitna lamba karte hain: ranking wahi rehti hai (har score utna hi guna), par codec data ke
    // paimane par seekha hai, aur usse bahut chhoti / badi query us par gol hokar kho jaati. Inserts yahan nahi aate:
    // unke scores do nodes ke scores se milaye jaate hain, to paimana asli hi chahiye.
    pub(super) fn prepare_query(&self, v: &[f32], q: &mut Query) {
        self.prepare(v, &mut q.v);
        q.scale = None;
        if let Some(c) = self.codes.as_ref().filter(|_| self.metric == Metric::Dot) {
            let scale = c.usual_norm / (self.kernels.dot)(&q.v, &q.v).sqrt();
            // Zero query, saare zero vectors, ya f32 ki seema: jaisi hai waisi.
            if scale.is_normal() {
                q.v.iter_mut().for_each(|x| *x *= scale);
                q.scale = Some(scale);
            }
        }
        self.fill_table(q);
    }

    // Pehle se andar wale roop ka vector (`q.v`): sirf table.
    pub(super) fn fill_table(&self, q: &mut Query) {
        if let Some(c) = &self.codes {
            c.codec.distance_table(&q.v, &mut q.table);
            q.norm_sq = (self.kernels.dot)(&q.v, &q.v);
        }
    }
}
