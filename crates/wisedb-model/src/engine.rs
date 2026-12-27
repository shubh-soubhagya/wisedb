//! Vector index ki kism: HNSW graph ya IVF lists. Commit log, delta, checkpoint file, retrain + swap, pk <-> node naksha
//! dono ke liye ek hi hai (`ann.rs`, `indexer.rs`); farq sirf yahan ke methods mein.

use std::io;
use std::sync::atomic::AtomicBool;

use crate::ann_file::{tag, Meta, Reader, Writer};
use crate::error::Result;
use crate::hnsw::{Hnsw, HnswParams, PlannedInsert};
use crate::ivf::{Ivf, IvfParams, PlannedAppend};
use crate::schema::VectorColDef;

/// Index ka andar wala hissa: vectors `u64` node ids par.
// Ek index ka ek hi `Engine` hota hai: size ka farq maayne nahi rakhta, `Box` ka ek aur pointer HNSW ko dheema karta.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum Engine {
    Hnsw(Hnsw),
    Ivf(Ivf),
}

/// Insert ka taiyaar hisaab (read lock mein bana, write lock mein likhna baaki).
#[derive(Debug)]
pub(crate) enum Plan {
    Hnsw(PlannedInsert),
    Ivf(PlannedAppend),
}

/// Checkpoint file mein vectors wala section: tag, ek row ke bytes, aur har tukde (IVF list; graph ek hi tukda) mein
/// kitni rows. Checkpoint likhte waqt tukde sirf ant mein badh sakte hain.
pub(crate) struct VectorLayout {
    pub(crate) tag: u8,
    pub(crate) each: usize,
    pub(crate) parts: Vec<usize>,
}

// Dono kism par ek hi naam ka method.
macro_rules! both {
    ($self:expr, $x:ident => $body:expr) => {
        match $self {
            Engine::Hnsw($x) => $body,
            Engine::Ivf($x) => $body,
        }
    };
}

impl Engine {
    /// Khaali index. `params` = database ke HNSW parameters (IVF inka seed hi leta hai).
    pub(crate) fn new(vc: &VectorColDef, params: HnswParams) -> Result<Self> {
        let dim = usize::from(vc.dim);
        if let Some(ivf) = vc.ivf() {
            let params = IvfParams {
                nlist: ivf.nlist.unwrap_or(0),
                seed: params.seed,
                ..IvfParams::default()
            };
            return Ok(Self::Ivf(Ivf::new(dim, vc.metric, params)?));
        }
        let mut hnsw = Hnsw::new(dim, vc.metric, params)?;
        if vc.partition().is_some() {
            hnsw.enable_groups();
        }
        Ok(Self::Hnsw(hnsw))
    }

    pub(crate) fn hnsw(&self) -> Option<&Hnsw> {
        match self {
            Self::Hnsw(h) => Some(h),
            Self::Ivf(_) => None,
        }
    }

    pub(crate) fn ivf(&self) -> Option<&Ivf> {
        match self {
            Self::Hnsw(_) => None,
            Self::Ivf(i) => Some(i),
        }
    }

    pub(crate) fn ivf_mut(&mut self) -> Option<&mut Ivf> {
        match self {
            Self::Hnsw(_) => None,
            Self::Ivf(i) => Some(i),
        }
    }

    /// Live vectors.
    pub(crate) fn len(&self) -> usize {
        both!(self, x => x.len())
    }

    pub(crate) fn dim(&self) -> usize {
        both!(self, x => x.dim())
    }

    /// Saari rows, deleted samet.
    pub(crate) fn nodes(&self) -> usize {
        both!(self, x => x.nodes())
    }

    pub(crate) fn dead(&self) -> usize {
        both!(self, x => x.dead())
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        both!(self, x => x.memory_bytes())
    }

    /// Vectors codes ke roop mein hain (jawab asli vectors se rerank hona chahiye)?
    pub(crate) fn is_quantized(&self) -> bool {
        self.hnsw().is_some_and(Hnsw::is_quantized)
    }

    pub(crate) fn is_grouped(&self) -> bool {
        self.hnsw().is_some_and(Hnsw::is_grouped)
    }

    /// Auto-tune upkeep thread par, `slot.upkeep` lock ke andar chalta hai (bina codes ke HNSW ka apne thread par)?
    pub(crate) fn tunes_in_upkeep(&self) -> bool {
        self.is_quantized() || self.ivf().is_some()
    }

    /// `extra` vectors ke liye jagah. (IVF khud tukdon mein leta hai.)
    pub(crate) fn reserve(&mut self, extra: usize) {
        if let Self::Hnsw(h) = self {
            h.reserve(extra);
        }
    }

    pub(crate) fn push_unlinked(&mut self, id: u64, vector: &[f32], group: u32) -> Result<()> {
        match self {
            Self::Hnsw(h) => h.push_unlinked(id, vector, group),
            Self::Ivf(i) => i.push_unlinked(id, vector),
        }
    }

    /// Bulk load ke jode hue vectors ko index mein jodo. `false` = `stop` se roka gaya.
    pub(crate) fn link(&mut self, threads: usize, stop: &AtomicBool) -> bool {
        match self {
            Self::Hnsw(h) => h.link_from(0, threads, stop),
            Self::Ivf(i) => i.link(threads, stop),
        }
    }

    pub(crate) fn plan_insert(&self, vector: &[f32], group: u32) -> Result<Plan> {
        Ok(match self {
            Self::Hnsw(h) => Plan::Hnsw(h.plan_insert(vector, group)?),
            Self::Ivf(i) => Plan::Ivf(i.plan_insert(vector)?),
        })
    }

    pub(crate) fn finish_insert(&mut self, id: u64, plan: Plan) -> Result<()> {
        match (self, plan) {
            (Self::Hnsw(h), Plan::Hnsw(p)) => h.finish_insert(id, p)?,
            (Self::Ivf(i), Plan::Ivf(p)) => i.finish_insert(id, p),
            // Ek slot ki kism kabhi nahi badalti (settings badlein to naya slot): yahan aana hamara bug hai.
            _ => return Err(crate::ann_file::bad("insert plan doosri kism ke index ka").into()),
        }
        Ok(())
    }

    pub(crate) fn delete(&mut self, id: u64) -> bool {
        both!(self, x => x.delete(id))
    }

    /// Har row `(id, zinda?)`, file wale kram mein.
    pub(crate) fn rows(&self) -> Box<dyn Iterator<Item = (u64, bool)> + '_> {
        match self {
            Self::Hnsw(h) => Box::new((0..h.nodes()).map(|n| h.node(n))),
            Self::Ivf(i) => Box::new(i.rows()),
        }
    }

    // ---- file

    /// Wo sections jinke likhte waqt index nahi badalna chahiye.
    pub(crate) fn write_structure(&self, w: &mut Writer) -> io::Result<()> {
        match self {
            Self::Hnsw(h) => h.write_graph(w),
            Self::Ivf(i) => i.write_lists(w),
        }
    }

    /// Codec ka section (quantized graph mein hi).
    pub(crate) fn write_codec(&self, w: &mut Writer) -> io::Result<()> {
        match self {
            Self::Hnsw(h) => h.write_codec(w),
            Self::Ivf(_) => Ok(()),
        }
    }

    pub(crate) fn vector_layout(&self) -> VectorLayout {
        match self {
            Self::Hnsw(h) => {
                let (tag, each) = h.vector_section();
                VectorLayout {
                    tag,
                    each,
                    parts: vec![h.nodes()],
                }
            }
            Self::Ivf(i) => VectorLayout {
                tag: tag::VECTORS,
                each: i.dim() * 4,
                parts: i.sizes(),
            },
        }
    }

    /// Tukde `part` ki rows `from..to` ke vectors ke bytes `out` mein jodo.
    pub(crate) fn copy_vectors(&self, part: usize, from: usize, to: usize, out: &mut Vec<u8>) {
        match self {
            Self::Hnsw(h) => h.copy_vectors(from, to, out),
            Self::Ivf(i) => i.copy_vectors(part, from, to, out),
        }
    }

    /// File se wapas (`self` = usi settings ka khaali index). `keys` KEYS section padhta hai.
    pub(crate) fn read(
        &self,
        r: &mut Reader,
        meta: &Meta,
        vc: &VectorColDef,
        keys: impl FnOnce(&mut Reader, Rows<'_>) -> io::Result<()>,
    ) -> io::Result<Self> {
        Ok(match self {
            Self::Hnsw(h) => {
                Self::Hnsw(Hnsw::read_graph(r, meta, vc.metric, h.params(), |r, h| {
                    let rows = Rows {
                        live: h.len(),
                        all: &mut (0..h.nodes()).map(|n| h.node(n)),
                        groups: h.is_grouped().then(|| h.group_count()),
                    };
                    keys(r, rows)
                })?)
            }
            Self::Ivf(i) => Self::Ivf(Ivf::read_lists(r, meta, vc.metric, i.params(), |r, i| {
                let rows = Rows {
                    live: i.len(),
                    all: &mut i.rows(),
                    groups: None,
                };
                keys(r, rows)
            })?),
        })
    }
}

/// Aadhe padhe index ki rows (KEYS section padhne ke liye).
pub(crate) struct Rows<'a> {
    pub(crate) live: usize,
    pub(crate) all: &'a mut dyn Iterator<Item = (u64, bool)>,
    /// Groups wale graph mein kitne groups.
    pub(crate) groups: Option<usize>,
}
