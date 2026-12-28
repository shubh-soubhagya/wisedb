//! Teeno metrics ko squared L2 mein le jaana, taaki graph, PQ aur beam ek hi doori par chalein.
//!
//! - **L2:** jaisa hai.
//! - **Cosine:** unit length; `|q - v|^2 = 2 (1 - cos)`.
//! - **Dot:** ek aur dimension `sqrt(M^2 - |v|^2)` (`M` = sabse lambe vector ki lambai). Tab har vector ki lambai `M` hai aur
//!   `|q - v|^2 = |q|^2 + M^2 - 2 q.v`: bada dot = paas. Seedhe dot par prune ka tark (tribhuj niyam) chalta hi nahi.

use crate::error::{ModelError, Result};
use crate::ivf::normalize;
use crate::schema::Metric;
use crate::simd::{self, Kernels};
use crate::vector::distance;

#[derive(Clone, Copy, Debug)]
pub(super) struct Space {
    /// Asli vectors ki lambai.
    pub(super) dim: usize,
    pub(super) metric: Metric,
    pub(super) kernels: &'static Kernels,
    /// Dot: ab tak dekhe sabse lambe vector ka `|v|^2`.
    pub(super) reach: f32,
}

impl Space {
    pub(super) fn new(dim: usize, metric: Metric) -> Result<Self> {
        if dim == 0 {
            return Err(ModelError::InvalidSchema("vamana: dim >= 1 chahiye".into()));
        }
        Ok(Self {
            dim,
            metric,
            kernels: simd::detect(),
            reach: 0.0,
        })
    }

    /// L2 wali jagah mein kitne dimensions.
    pub(super) fn dims(&self) -> usize {
        self.dim + usize::from(self.metric == Metric::Dot)
    }

    /// Har data vector, [`Self::place`] se pehle.
    pub(super) fn note(&mut self, v: &[f32]) {
        if self.metric == Metric::Dot {
            self.reach = self.reach.max((self.kernels.dot)(v, v));
        }
    }

    /// Data vector `v` L2 wali jagah mein.
    pub(super) fn place(&self, v: &[f32], out: &mut Vec<f32>) {
        out.clear();
        out.extend_from_slice(v);
        match self.metric {
            Metric::L2 => {}
            Metric::Cosine => normalize(out),
            Metric::Dot => {
                let gap = self.reach - (self.kernels.dot)(v, v);
                // Bahut bade vectors par `inf - inf` NaN ho sakta hai: tab 0 (kram thoda galat, par kuch tootta nahi).
                let more = if gap.is_finite() && gap > 0.0 {
                    gap.sqrt()
                } else {
                    0.0
                };
                out.push(more);
            }
        }
    }

    /// Query L2 wali jagah mein.
    pub(super) fn aim(&self, q: &[f32], out: &mut Vec<f32>) {
        out.clear();
        out.extend_from_slice(q);
        match self.metric {
            Metric::L2 => {}
            Metric::Cosine => normalize(out),
            Metric::Dot => {
                // Query ki lambai se dot ka kram nahi badalta: data jitni lambi karo, taaki chhota farq golai mein na kho jaaye.
                let by = (self.reach / (self.kernels.dot)(q, q)).sqrt();
                if by.is_finite() && by > 0.0 {
                    out.iter_mut().for_each(|x| *x *= by);
                }
                out.push(0.0);
            }
        }
    }

    /// Asli distance; `placed` = [`Self::place`] se nikla vector. (Cosine mein asli lambai kho chuki hai, par kaam bhi nahi.)
    pub(super) fn measured(&self, q: &[f32], placed: &[f32]) -> f32 {
        distance(self.metric, q, &placed[..self.dim])
    }
}
