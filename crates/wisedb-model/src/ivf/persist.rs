//! IVF index ki checkpoint file ke sections (dhaancha: `ann_file.rs`, format version 4).
//!
//! CENTROIDS (`nlist`, drift ka hisaab, centroids), LISTS (har list: ginti, ids, tombstones), phir KEYS (caller likhta
//! hai), aakhir mein VECTORS (list ke baad list). Lists sirf ant mein badhti hain, isliye checkpoint vectors ko baad mein,
//! bina likhne walon ko roke, LISTS section wali ginti tak likh sakta hai. Compaction / split usi waqt nahi chalte.

use std::io;

use super::{Ivf, IvfParams, List, Place};
use crate::ann_file::{bad, tag, Meta, Reader, Writer};
use crate::hnsw_store::Aligned;
use crate::schema::Metric;

// CENTROIDS section ka shuruaati hissa: nlist + drift ke 5 numbers.
const HEAD: u64 = 4 + 5 * 8;

impl Ivf {
    /// Har row `(id, zinda?)`, file wale kram mein.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (u64, bool)> + '_ {
        self.lists
            .iter()
            .flat_map(|l| l.ids.iter().enumerate().map(|(i, &id)| (id, !l.is_dead(i))))
    }

    /// Har list mein kitni rows.
    pub(crate) fn sizes(&self) -> Vec<usize> {
        self.lists.iter().map(List::len).collect()
    }

    /// CENTROIDS aur LISTS. Iske dauran index nahi badalna chahiye.
    pub(crate) fn write_lists(&self, w: &mut Writer) -> io::Result<()> {
        let nlist = self.lists.len();
        w.begin(tag::CENTROIDS, HEAD + (nlist * self.dim * 4) as u64)?;
        w.u32(nlist as u32)?;
        let d = &self.drift;
        w.u64(d.trained)?;
        w.u64(d.base.to_bits())?;
        w.u64(d.base_imbalance.to_bits())?;
        w.u64(d.added)?;
        w.u64(d.added_error.to_bits())?;
        for c in 0..nlist {
            for x in self.centroids.get(c) {
                w.put(&x.to_le_bytes())?;
            }
        }
        w.end()?;
        w.begin(tag::LISTS, (nlist * 4 + self.nodes() * 9) as u64)?;
        for list in &self.lists {
            w.u32(list.len() as u32)?;
            for &id in &list.ids {
                w.u64(id)?;
            }
            for i in 0..list.len() {
                w.u8(u8::from(list.is_dead(i)))?;
            }
        }
        w.end()
    }

    /// List `l` ki rows `from..to` ke vectors ke bytes `out` mein jodo.
    pub(crate) fn copy_vectors(&self, l: usize, from: usize, to: usize, out: &mut Vec<u8>) {
        for i in from..to {
            let v = self.lists[l].vectors.get(i);
            out.extend(v.iter().flat_map(|x| x.to_le_bytes()));
        }
    }

    /// File se wapas; KEYS section `keys` padhta hai (rows ka kram [`Self::rows`] wala). Nateeja poora jaancha hua.
    pub(crate) fn read_lists(
        r: &mut Reader,
        meta: &Meta,
        metric: Metric,
        params: IvfParams,
        keys: impl FnOnce(&mut Reader, &Self) -> io::Result<()>,
    ) -> io::Result<Self> {
        let dim = meta.dim as usize;
        let mut ivf = Self::new(dim, metric, params).map_err(|e| bad(e.to_string()))?;
        let len = r.begin(tag::CENTROIDS)?;
        let nlist = r.u32()? as usize;
        // Lambai file ke size ke andar hai, to itni memory maangna surakshit.
        if nlist == 0 || len != HEAD + nlist as u64 * dim as u64 * 4 {
            return Err(bad("centroids ki lambai galat"));
        }
        ivf.drift.trained = r.u64()?;
        ivf.drift.base = f64::from_bits(r.u64()?);
        ivf.drift.base_imbalance = f64::from_bits(r.u64()?);
        ivf.drift.added = r.u64()?;
        ivf.drift.added_error = f64::from_bits(r.u64()?);
        ivf.centroids = Aligned::new(dim);
        ivf.centroids.reserve_exact(nlist);
        let mut v = Vec::with_capacity(dim);
        for _ in 0..nlist {
            read_vector(r, dim, &mut v)?;
            ivf.centroids.push(&v);
        }
        r.end()?;

        let len = r.begin(tag::LISTS)?;
        if len != nlist as u64 * 4 + meta.nodes * 9 {
            return Err(bad("lists ki lambai galat"));
        }
        let mut rows = Vec::with_capacity(nlist);
        let mut left = meta.nodes;
        for _ in 0..nlist {
            let n = r.u32()?;
            left = left
                .checked_sub(u64::from(n))
                .ok_or_else(|| bad("lists mein nodes se zyada rows"))?;
            let ids: Vec<u64> = (0..n).map(|_| r.u64()).collect::<io::Result<_>>()?;
            let mut dead = vec![0u8; n as usize];
            r.take(&mut dead)?;
            rows.push((ids, dead));
        }
        r.end()?;

        // Pehle ids (KEYS inhi par chalta hai), phir vectors.
        ivf.lists = Vec::with_capacity(nlist);
        ivf.places.reserve(meta.nodes as usize);
        for (l, (ids, dead)) in rows.into_iter().enumerate() {
            let mut list = List::new(dim);
            list.dead = vec![0; ids.len().div_ceil(64)];
            for (i, &id) in ids.iter().enumerate() {
                list.ids.push(id);
                if dead[i] != 0 {
                    list.kill(i);
                    continue;
                }
                let place = Place {
                    list: l as u32,
                    at: i as u32,
                };
                if ivf.places.insert(id, place).is_some() {
                    return Err(bad("node id do baar"));
                }
            }
            ivf.lists.push(list);
        }
        keys(r, &ivf)?;

        if r.begin(tag::VECTORS)? != meta.nodes * dim as u64 * 4 {
            return Err(bad("vectors ki lambai galat"));
        }
        for l in 0..nlist {
            let n = ivf.lists[l].ids.len();
            ivf.lists[l].vectors.reserve_exact(n);
            for _ in 0..n {
                read_vector(r, dim, &mut v)?;
                let norm = ivf.norm(&v);
                ivf.lists[l].vectors.push(&v);
                ivf.lists[l].norms.extend(norm);
            }
        }
        r.end()?;
        ivf.check_invariants().map_err(bad)?;
        Ok(ivf)
    }
}

fn read_vector(r: &mut Reader, dim: usize, out: &mut Vec<f32>) -> io::Result<()> {
    let mut bytes = vec![0u8; dim * 4];
    r.take(&mut bytes)?;
    out.clear();
    let words = bytes.as_chunks::<4>().0.iter();
    out.extend(words.map(|b| f32::from_le_bytes(*b)));
    Ok(())
}
