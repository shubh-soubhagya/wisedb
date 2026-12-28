//! DiskANN database ke andar: disk file (kabhi nahi badalti) + RAM mein naye vectors ka chhota graph (FreshDiskANN jaisa).
//!
//! - **Insert:** commit log se (Day 36) seedha `fresh` mein, jo ek aam HNSW hai (f32, RAM mein).
//! - **Delete / update:** disk wale node par tombstone bit; naya vector `fresh` mein.
//! - **Merge:** `fresh` bada ho jaaye ([`DiskAnn::needs_merge`]) ya tombstones 20% se upar, to indexer ka purana rasta:
//!   storage ke snapshot se poori nayi file, log se barabari, swap. (Paper purani file ko hi jagah-jagah sudharta hai: kam
//!   IO, par bahut zyada code. Yahan merge ka kharcha poore build jitna hai.)
//! - **Kharab file:** search ko `None` milta hai (caller storage par exact chalata hai) aur agla upkeep file dobara banata hai.
//!
//! `DISK_FROM` se kam vectors par file banti hi nahi, sab `fresh` mein.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::disk::{DiskIndex, DiskOptions, DiskSearch, DiskStats};
use super::make::{DiskBuilder, DiskTarget};
use super::{check_vec, VamanaParams};
use crate::ann_file::{bad, tag, Meta, Reader, Writer};
use crate::engine::Rows;
use crate::error::{ModelError, Result};
use crate::hnsw::{Hnsw, HnswParams};
use crate::quant::Work;
use crate::schema::Metric;

// Isse kam vectors ke liye disk file nahi.
const DISK_FROM: usize = 1_000;
// `fresh` mein itne nodes (aur disk ka 20%) hone par merge.
const MERGE_MIN: usize = 2_000;
const MERGE_SHARE: usize = 5;
// Har kadam itne nodes. Reads ek ke baad ek hain, isliye chauda beam faayda nahi deta (naap: decision 0065).
const BEAM: usize = 1;
// DISK section ka pakka hissa: file number, ginti, fresh ki ginti, entry, rng.
const HEAD: u64 = 8 + 4 + 4 + 8 + 8;

/// DiskANN index ke andar ki ginti (monitoring).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskAnnMetrics {
    /// Disk file mein vectors, hataye hue samet.
    pub on_disk: usize,
    /// Unme se hataye / badle hue.
    pub dead: usize,
    /// RAM mein naye vectors (agle merge tak), hataye hue samet.
    pub fresh: usize,
    /// Disk file ke bytes.
    pub file_bytes: u64,
    /// Merge baaki hai.
    pub needs_merge: bool,
}

/// `<index id>.<number>.dann` -> (id, number).
pub(crate) fn is_disk_file(name: &str) -> Option<(u32, u64)> {
    let (id, number) = name.strip_suffix(".dann")?.split_once('.')?;
    Some((id.parse().ok()?, number.parse().ok()?))
}

/// Index `id` ki saari disk graph files hatao, `keep` number wali ke siwa. Na hate to bas warning: us file ko koi nahi
/// padhega, aur agli baar khulte waqt phir koshish hogi.
pub(crate) fn remove_disk_files(dir: &Path, id: u32, keep: Option<u64>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return; // folder abhi bana hi nahi
    };
    for e in entries.flatten() {
        let found = e.file_name().to_str().and_then(is_disk_file);
        if found.is_some_and(|(i, number)| i == id && Some(number) != keep) {
            if let Err(e) = std::fs::remove_file(e.path()) {
                tracing::warn!(index_id = id, error = %e, "purani disk graph file nahi hati");
            }
        }
    }
}

// Naya file number: ghadi se, par is process mein hamesha pichhle se bada. Purani file ka number dobara mile to rename
// chalti file ko badal deta.
fn next_number() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
    let now = u64::try_from(now).unwrap_or(u64::MAX / 2).max(1);
    let last = LAST
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
            Some(now.max(last + 1))
        })
        .unwrap_or_else(|last| last);
    now.max(last + 1)
}

/// Disk graph + naye vectors. Ids: disk ke `0..on_disk`, uske aage `fresh`.
#[derive(Debug)]
pub(crate) struct DiskAnn {
    dim: usize,
    metric: Metric,
    params: VamanaParams,
    // Files ka folder aur index id (indexer deta hai).
    home: Option<(PathBuf, u32)>,
    // Bulk load: pehle RAM mein, `DISK_FROM` par temporary file mein.
    waiting: Vec<(u64, Vec<f32>)>,
    staged: Option<DiskBuilder>,
    base: Option<DiskIndex>,
    // Disk nodes ka tombstone bitmap.
    dead: Vec<u64>,
    dead_count: usize,
    fresh: Hnsw,
    // Disk file padhte waqt error aaya: ab is par bharosa nahi.
    broken: AtomicBool,
}

impl DiskAnn {
    /// Khaali index. `r` = DDL ka `m`.
    pub(crate) fn new(dim: usize, metric: Metric, r: Option<usize>, seed: u64) -> Result<Self> {
        let default = VamanaParams::default();
        let r = r.unwrap_or(default.r);
        let params = VamanaParams {
            r,
            l: default.l.max(r + r / 2),
            seed,
            ..default
        };
        let small = HnswParams {
            seed,
            ..HnswParams::default()
        };
        Ok(Self {
            dim,
            metric,
            params: params.checked()?,
            home: None,
            waiting: Vec::new(),
            staged: None,
            base: None,
            dead: Vec::new(),
            dead_count: 0,
            fresh: Hnsw::new(dim, metric, small)?,
            broken: AtomicBool::new(false),
        })
    }

    pub(crate) fn set_home(&mut self, dir: &Path, index_id: u32) {
        self.home = Some((dir.to_path_buf(), index_id));
    }

    fn target(&self, number: u64) -> io::Result<DiskTarget> {
        let (dir, index_id) = self
            .home
            .clone()
            .ok_or_else(|| bad("disk index ka folder pata nahi"))?;
        Ok(DiskTarget {
            dir,
            index_id,
            number,
        })
    }

    fn on_disk(&self) -> usize {
        self.base.as_ref().map_or(0, DiskIndex::len)
    }

    fn is_dead(&self, id: u64) -> bool {
        let word = self.dead.get((id / 64) as usize);
        word.is_some_and(|w| w >> (id % 64) & 1 == 1)
    }

    pub(crate) fn len(&self) -> usize {
        let staged = self.waiting.len() + self.staged.as_ref().map_or(0, DiskBuilder::len);
        self.on_disk() - self.dead_count + self.fresh.len() + staged
    }

    pub(crate) fn dim(&self) -> usize {
        self.dim
    }

    pub(crate) fn nodes(&self) -> usize {
        self.on_disk() + self.fresh.nodes()
    }

    pub(crate) fn dead(&self) -> usize {
        self.dead_count + self.fresh.dead()
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        let base = self.base.as_ref().map_or(0, DiskIndex::memory_bytes);
        base + self.dead.capacity() * 8 + self.fresh.memory_bytes()
    }

    /// META ke liye: parameters aur disk file ka number (0 = file nahi).
    pub(crate) fn meta(&self) -> (VamanaParams, u64) {
        (self.params, self.number())
    }

    fn number(&self) -> u64 {
        self.base.as_ref().map_or(0, |b| b.target().number)
    }

    pub(crate) fn metrics(&self) -> DiskAnnMetrics {
        DiskAnnMetrics {
            on_disk: self.on_disk(),
            dead: self.dead_count,
            fresh: self.fresh.nodes(),
            file_bytes: self.base.as_ref().map_or(0, DiskIndex::file_bytes),
            needs_merge: self.needs_merge(),
        }
    }

    /// Naye vectors RAM mein bahut ho gaye, ya disk file kharab nikli: file dobara banao.
    pub(crate) fn needs_merge(&self) -> bool {
        self.fresh.nodes() >= MERGE_MIN.max(self.on_disk() / MERGE_SHARE)
            || self.broken.load(Ordering::Relaxed)
    }

    /// Checkpoint file is disk file ka zikr karti hai: ab ye rahegi. Baaki files hatane ke liye iska number.
    pub(crate) fn checkpointed(&self) -> Option<u64> {
        let base = self.base.as_ref()?;
        base.set_keep(true);
        Some(base.target().number)
    }

    // ---- likhna

    /// Bulk load: vector jodo ([`Self::link`] tak search ko nahi dikhta). Ids `0, 1, 2 ..`.
    pub(crate) fn push_unlinked(&mut self, id: u64, vector: &[f32]) -> Result<()> {
        check_vec(self.dim, vector)?;
        if id != self.len() as u64 {
            return Err(bad("disk index ka bulk load kram mein hona chahiye").into());
        }
        if let Some(staged) = &mut self.staged {
            return staged.push(vector);
        }
        self.waiting.push((id, vector.to_vec()));
        if self.waiting.len() < DISK_FROM {
            return Ok(());
        }
        let target = self.target(next_number())?;
        std::fs::create_dir_all(&target.dir)?;
        let mut staged = DiskBuilder::new(target, self.dim, self.metric, self.params)?;
        for (_, v) in std::mem::take(&mut self.waiting) {
            staged.push(&v)?;
        }
        self.staged = Some(staged);
        Ok(())
    }

    /// Jode hue vectors ki disk file banao. `false` = `stop` se roka gaya, index adhoora hai: phenk do.
    pub(crate) fn link(&mut self, work: &Work<'_>) -> Result<bool> {
        for (id, v) in std::mem::take(&mut self.waiting) {
            self.fresh.insert(id, v)?;
        }
        let Some(staged) = self.staged.take() else {
            return Ok(true);
        };
        let Some(base) = staged.finish(work, &DiskOptions::default())? else {
            return Ok(false);
        };
        self.dead = vec![0; base.len().div_ceil(64)];
        self.base = Some(base);
        Ok(true)
    }

    pub(crate) fn fresh(&self) -> &Hnsw {
        &self.fresh
    }

    pub(crate) fn fresh_mut(&mut self) -> &mut Hnsw {
        &mut self.fresh
    }

    /// Hatao; tha to `true`.
    pub(crate) fn delete(&mut self, id: u64) -> bool {
        if id >= self.on_disk() as u64 {
            return self.fresh.delete(id);
        }
        let was = self.is_dead(id);
        if !was {
            self.dead[(id / 64) as usize] |= 1 << (id % 64);
            self.dead_count += 1;
        }
        !was
    }

    // ---- padhna

    /// Sabse paas ke `take` zinda vectors, `l` chaudi beam se: `(id, asli distance)`. `None` = index se jawab nahi (beam
    /// poore data jitni, ya disk file kharab): caller storage par exact chalaye.
    pub(crate) fn probe(
        &self,
        query: &[f32],
        take: usize,
        l: usize,
        filter: Option<&dyn Fn(u64) -> bool>,
    ) -> Result<Option<Vec<(u64, f32)>>> {
        let l = l.max(take);
        if l >= self.len() || self.broken.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut found = self.fresh.search(query, take, l, filter)?;
        if let Some(base) = &self.base {
            let alive = |id: u64| !self.is_dead(id) && filter.is_none_or(|f| f(id));
            let search = DiskSearch {
                k: take,
                l,
                beam: BEAM,
            };
            match base.search(query, &search, Some(&alive), &mut DiskStats::default()) {
                Ok(hits) => found.extend(hits),
                Err(ModelError::GraphFile(e)) => {
                    tracing::warn!(error = %e, "disk graph file kharab: exact search, file dobara banegi");
                    self.broken.store(true, Ordering::Relaxed);
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        }
        found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        found.truncate(take);
        Ok(Some(found))
    }

    /// Filter `share` (0..=1) vectors hi maanta ho to beam itni: raaste ke nodes mein se `k` maanne wale milein.
    pub(crate) fn width_for(l: usize, k: usize, share: f64) -> usize {
        l.max((3.0 * k as f64 / share.clamp(1e-6, 1.0)) as usize)
    }

    // ---- checkpoint file

    /// Har row `(id, zinda?)`: disk wali, phir `fresh`.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (u64, bool)> + '_ {
        let disk = (0..self.on_disk() as u64).map(|id| (id, !self.is_dead(id)));
        disk.chain((0..self.fresh.nodes()).map(|n| self.fresh.node(n)))
    }

    /// DISK section (kaunsi file, tombstones) aur `fresh` ka graph. Vectors sirf `fresh` ke likhe jaate hain.
    pub(crate) fn write_state(&self, w: &mut Writer) -> io::Result<()> {
        w.begin(tag::DISK, HEAD + self.dead.len() as u64 * 8)?;
        w.u64(self.number())?;
        w.u32(self.on_disk() as u32)?;
        w.u32(self.fresh.nodes() as u32)?;
        let entry = self.fresh.entry_point().unwrap_or((0, 0));
        w.u32(entry.0)?;
        w.u32(entry.1)?;
        w.u64(self.fresh.rng_state())?;
        for &word in &self.dead {
            w.u64(word)?;
        }
        w.end()?;
        self.fresh.write_graph(w)
    }

    /// File se wapas (`self` = usi settings ka khaali index, `home` ke saath).
    pub(crate) fn read_state(
        &self,
        r: &mut Reader,
        meta: &Meta,
        keys: impl FnOnce(&mut Reader, Rows<'_>) -> io::Result<()>,
    ) -> io::Result<Self> {
        let wrong = |e: ModelError| bad(e.to_string());
        let mut ix = Self::new(self.dim, self.metric, Some(self.params.r), self.params.seed)
            .map_err(wrong)?;
        ix.home.clone_from(&self.home);
        let len = r.begin(tag::DISK)?;
        let (number, on_disk, fresh) = (r.u64()?, r.u32()? as usize, r.u32()?);
        let small = Meta {
            nodes: u64::from(fresh),
            entry: (r.u32()?, r.u32()?),
            rng_state: r.u64()?,
            ..*meta
        };
        if len != HEAD + on_disk.div_ceil(64) as u64 * 8
            || meta.nodes != on_disk as u64 + u64::from(fresh)
        {
            return Err(bad("disk section ki lambai galat"));
        }
        ix.dead = (0..on_disk.div_ceil(64))
            .map(|_| r.u64())
            .collect::<io::Result<_>>()?;
        r.end()?;
        ix.dead_count = ix.dead.iter().map(|w| w.count_ones() as usize).sum();
        if on_disk > 0 {
            let base = DiskIndex::open(&ix.target(number)?, &DiskOptions::default());
            let base = base.map_err(wrong)?;
            let same = base.shape() == (ix.dim, ix.metric) && base.params() == ix.params;
            if !same || base.len() != on_disk {
                return Err(bad("disk graph file is index ki nahi"));
            }
            ix.base = Some(base);
        }
        if (on_disk..on_disk.div_ceil(64) * 64).any(|id| ix.is_dead(id as u64)) {
            return Err(bad("tombstone ginti se bahar"));
        }
        let live = on_disk - ix.dead_count;
        ix.fresh = Hnsw::read_graph(r, &small, ix.metric, ix.fresh.params(), |r, h| {
            if (0..h.nodes()).any(|n| h.node(n).0 < on_disk as u64) {
                return Err(bad("naye node ka id disk wale se takrata hai"));
            }
            let disk = (0..on_disk as u64).map(|id| (id, !ix.is_dead(id)));
            let rows = Rows {
                live: live + h.len(),
                all: &mut disk.chain((0..h.nodes()).map(|n| h.node(n))),
                groups: None,
            };
            keys(r, rows)
        })?;
        Ok(ix)
    }
}
