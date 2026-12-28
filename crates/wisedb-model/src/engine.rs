//! Vector index ki kism: HNSW graph, IVF lists ya DiskANN (disk par graph). Commit log, delta, checkpoint file, retrain + swap, pk <-> node naksha
//! sab ke liye ek hi hai (`ann.rs`, `indexer.rs`); farq sirf yahan ke methods mein.

use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::ann_file::{tag, Meta, Reader, Writer};
use crate::error::{ModelError, Result};
use crate::hnsw::{Hnsw, HnswParams, PlannedInsert, SearchStats};
use crate::ivf::{nprobe_for_share, Ivf, IvfParams, PlannedAppend};
use crate::quant::Work;
use crate::schema::VectorColDef;
use crate::vamana::DiskAnn;

/// Index ka andar wala hissa: vectors `u64` node ids par.
// Ek index ka ek hi `Engine` hota hai: size ka farq maayne nahi rakhta, `Box` ka ek aur pointer HNSW ko dheema karta.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum Engine {
    Hnsw(Hnsw),
    Ivf(Ivf),
    Disk(DiskAnn),
}

/// Insert ka taiyaar hisaab (read lock mein bana, write lock mein likhna baaki).
#[derive(Debug)]
pub(crate) enum Plan {
    /// HNSW, ya DiskANN ke RAM wale graph ka.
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

/// [`Engine::probe`] ka jawab.
pub(crate) struct Found {
    /// `(id, asli distance)`.
    pub(crate) ids: Vec<(u64, f32)>,
    /// Index ki saari rows dekhi gayi, aur `take` par kuch kata nahi.
    pub(crate) complete: bool,
}

// Har kism par ek hi naam ka method.
macro_rules! both {
    ($self:expr, $x:ident => $body:expr) => {
        match $self {
            Engine::Hnsw($x) => $body,
            Engine::Ivf($x) => $body,
            Engine::Disk($x) => $body,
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
        if vc.is_disk_ann() {
            let r = vc.hnsw.and_then(|h| h.m);
            return Ok(Self::Disk(DiskAnn::new(dim, vc.metric, r, params.seed)?));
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
            Self::Ivf(_) | Self::Disk(_) => None,
        }
    }

    pub(crate) fn ivf(&self) -> Option<&Ivf> {
        match self {
            Self::Hnsw(_) | Self::Disk(_) => None,
            Self::Ivf(i) => Some(i),
        }
    }

    pub(crate) fn disk(&self) -> Option<&DiskAnn> {
        match self {
            Self::Hnsw(_) | Self::Ivf(_) => None,
            Self::Disk(d) => Some(d),
        }
    }

    /// Files ka folder: jo index vectors disk par rakhta hai use build / load se pehle chahiye.
    pub(crate) fn set_home(&mut self, dir: &Path, index_id: u32) {
        if let Self::Disk(d) = self {
            d.set_home(dir, index_id);
        }
    }

    pub(crate) fn ivf_mut(&mut self) -> Option<&mut Ivf> {
        match self {
            Self::Hnsw(_) | Self::Disk(_) => None,
            Self::Ivf(i) => Some(i),
        }
    }

    /// `take` sabse paas ke, `width` gehraai se (IVF: `nprobe`, DiskANN: beam), jinhe `filter` maane. `None` = index se
    /// jawab nahi ban sakta, storage par exact chalao. HNSW ka raasta alag hai (`ann.rs`, `hybrid.rs`).
    pub(crate) fn probe(
        &self,
        query: &[f32],
        take: usize,
        width: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
    ) -> Result<Option<Found>> {
        match self {
            Self::Hnsw(_) => Err(ModelError::NotFound("IVF / disk index".into())),
            Self::Ivf(i) => {
                let full = width >= i.nlist();
                let st = &mut SearchStats::default();
                // Saari lists dekhi ja rahi hon tabhi barabari ka faisla exact ho sakta hai.
                let ids = i.probe(query, take, width, filter, full, st)?;
                let complete = full && ids.len() < take;
                Ok(Some(Found { ids, complete }))
            }
            Self::Disk(d) => Ok(d.probe(query, take, width, filter)?.map(|ids| Found {
                ids,
                complete: false, // beam se bahar kya bacha ye pata nahi: poora jawab hamesha storage se
            })),
        }
    }

    /// Filter `share` (0..=1) rows hi maanta ho to `k` nateejon ke liye gehraai.
    pub(crate) fn width_for_share(&self, width: usize, k: usize, share: f64) -> usize {
        match self {
            Self::Disk(_) => DiskAnn::width_for(width, k, share),
            _ => nprobe_for_share(width, share),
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
            Self::Disk(d) => d.push_unlinked(id, vector),
        }
    }

    /// Bulk load ke jode hue vectors ko index mein jodo. `false` = `stop` se roka gaya.
    pub(crate) fn link(&mut self, threads: usize, stop: &AtomicBool) -> Result<bool> {
        Ok(match self {
            Self::Hnsw(h) => h.link_from(0, threads, stop),
            Self::Ivf(i) => i.link(threads, stop),
            Self::Disk(d) => d.link(&Work { threads, stop })?,
        })
    }

    /// Insert ka mehnga hissa, index badle bina. `ahead` = isse pehle kitne inserts saath mein plan ho rahe hain
    /// (Kaam D). IVF par uska farq nahi.
    pub(crate) fn plan_insert_ahead(
        &self,
        vector: &[f32],
        group: u32,
        ahead: usize,
    ) -> Result<Plan> {
        Ok(match self {
            Self::Hnsw(h) => Plan::Hnsw(h.plan_insert_ahead(vector, group, ahead)?),
            Self::Ivf(i) => Plan::Ivf(i.plan_insert(vector)?),
            Self::Disk(d) => Plan::Hnsw(d.fresh().plan_insert_ahead(vector, 0, ahead)?),
        })
    }

    pub(crate) fn finish_insert(&mut self, id: u64, plan: Plan) -> Result<()> {
        match (self, plan) {
            (Self::Hnsw(h), Plan::Hnsw(p)) => h.finish_insert(id, p)?,
            (Self::Ivf(i), Plan::Ivf(p)) => i.finish_insert(id, p),
            (Self::Disk(d), Plan::Hnsw(p)) => d.fresh_mut().finish_insert(id, p)?,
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
            Self::Disk(d) => Box::new(d.rows()),
        }
    }

    // ---- file

    /// Wo sections jinke likhte waqt index nahi badalna chahiye.
    pub(crate) fn write_structure(&self, w: &mut Writer) -> io::Result<()> {
        match self {
            Self::Hnsw(h) => h.write_graph(w),
            Self::Ivf(i) => i.write_lists(w),
            Self::Disk(d) => d.write_state(w),
        }
    }

    /// Codec ka section (quantized graph mein hi).
    pub(crate) fn write_codec(&self, w: &mut Writer) -> io::Result<()> {
        match self {
            Self::Hnsw(h) => h.write_codec(w),
            Self::Ivf(_) | Self::Disk(_) => Ok(()),
        }
    }

    pub(crate) fn vector_layout(&self) -> VectorLayout {
        let graph = |h: &Hnsw| {
            let (tag, each) = h.vector_section();
            VectorLayout {
                tag,
                each,
                parts: vec![h.nodes()],
            }
        };
        match self {
            Self::Hnsw(h) => graph(h),
            Self::Disk(d) => graph(d.fresh()), // disk wale vectors apni file mein hain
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
            Self::Disk(d) => d.fresh().copy_vectors(from, to, out),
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
            Self::Disk(d) => Self::Disk(d.read_state(r, meta, keys)?),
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
