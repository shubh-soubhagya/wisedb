//! Day 63: ek hi `Hnsw` ke andar kai alag chhote graphs (partition column ki har value ka ek).
//!
//! Vectors, codes, links, deleted flags sab ke saath-saath hi rehte hain; bas **links kabhi group se bahar nahi jaate**
//! aur har group ka apna entry point hai. Isse checkpoint file, cleanup, quantization aur indexer ka saara kaam ek
//! graph jaisa hi rehta hai, aur codec poore data par seekhta hai (chhote group ke liye alag training nahi).

use std::io;

use super::{Hnsw, SearchStats, MAX_LEVEL};
use crate::ann_file::{bad, tag, Reader, Writer};
use crate::error::Result;

/// Ek group.
#[derive(Clone, Debug, Default)]
struct Group {
    /// Saare nodes (deleted samet), badhte kram mein.
    members: Vec<u32>,
    live: usize,
    entry: Option<(u32, usize)>,
}

/// Node -> group, aur groups.
#[derive(Clone, Debug, Default)]
pub(super) struct Groups {
    of: Vec<u32>,
    all: Vec<Group>,
}

// File mein "is group ka koi entry nahi".
const NO_ENTRY: u32 = u32::MAX;

impl Hnsw {
    /// Khaali graph ko groups wala banao: iske baad har vector kisi group mein judta hai.
    pub(crate) fn enable_groups(&mut self) {
        self.groups = Some(Groups::default());
    }

    /// Groups wala graph?
    pub(crate) fn is_grouped(&self) -> bool {
        self.groups.is_some()
    }

    /// Kitne groups (khaali ho chuke samet).
    pub(crate) fn group_count(&self) -> usize {
        self.groups.as_ref().map_or(0, |g| g.all.len())
    }

    // Is group ka entry point; bina groups wale graph ka ek hi hai.
    pub(super) fn entry_of(&self, group: u32) -> Option<(u32, usize)> {
        match &self.groups {
            None => self.entry,
            Some(g) => g.all.get(group as usize)?.entry,
        }
    }

    pub(super) fn set_entry(&mut self, group: u32, entry: (u32, usize)) {
        match &mut self.groups {
            None => self.entry = Some(entry),
            Some(g) => {
                if let Some(g) = g.all.get_mut(group as usize) {
                    g.entry = Some(entry);
                }
            }
        }
    }

    pub(super) fn group_of(&self, n: u32) -> u32 {
        self.groups.as_ref().map_or(0, |g| g.of[n as usize])
    }

    // Naya node `n` (arrays mein judte waqt).
    pub(super) fn join_group(&mut self, n: u32, group: u32) {
        if let Some(g) = &mut self.groups {
            if g.all.len() <= group as usize {
                g.all.resize_with(group as usize + 1, Group::default);
            }
            g.of.push(group);
            let g = &mut g.all[group as usize];
            g.members.push(n);
            g.live += 1;
        }
    }

    pub(super) fn leave_group(&mut self, n: u32) {
        if let Some(g) = &mut self.groups {
            g.all[g.of[n as usize] as usize].live -= 1;
        }
    }

    // `first` se aage ke nodes, group ke hisaab se: links group ke andar hi bante hain.
    pub(super) fn batches(&self, first: u32) -> Vec<Vec<u32>> {
        match &self.groups {
            None => vec![(first..self.ids.len() as u32).collect()],
            Some(g) => g
                .all
                .iter()
                .map(|g| g.members[g.members.partition_point(|&n| n < first)..].to_vec())
                .filter(|nodes| !nodes.is_empty())
                .collect(),
        }
    }

    /// Group mein kitne live vectors.
    pub(crate) fn group_len(&self, group: u32) -> usize {
        self.groups
            .as_ref()
            .and_then(|g| g.all.get(group as usize))
            .map_or(0, |g| g.live)
    }

    /// Group ke saare live ids. (Chhota group: graph ki zaroorat hi nahi.)
    pub(crate) fn group_ids(&self, group: u32) -> Vec<u64> {
        let members = self
            .groups
            .as_ref()
            .and_then(|g| g.all.get(group as usize))
            .map_or(&[][..], |g| &g.members);
        members
            .iter()
            .filter(|&&n| !self.deleted[n as usize])
            .map(|&n| self.ids[n as usize])
            .collect()
    }

    /// [`Self::search`], sirf ek group ke andar.
    pub(crate) fn search_group(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        group: u32,
        filter: Option<&dyn Fn(u64) -> bool>,
    ) -> Result<Vec<(u64, f32)>> {
        self.check_vec(query)?;
        let Some(entry) = self.entry_of(group).filter(|_| k > 0) else {
            return Ok(Vec::new());
        };
        let mut st = SearchStats::default();
        let found = self.search_from(entry, query, (k, ef), filter, u64::MAX, &mut st);
        Ok(found.unwrap_or_default())
    }

    // Har group mein baari-baari, phir sabse paas ke `k`. Kharcha groups ki ginti ke saath badhta hai.
    pub(super) fn search_all_groups(
        &self,
        groups: &Groups,
        query: &[f32],
        (k, ef): (usize, usize),
        filter: Option<&dyn Fn(u64) -> bool>,
        st: &mut SearchStats,
    ) -> Vec<(u64, f32)> {
        let mut out = Vec::new();
        for g in groups.all.iter().filter(|g| g.live > 0) {
            if let Some(entry) = g.entry {
                let found = self.search_from(entry, query, (k, ef), filter, u64::MAX, st);
                out.extend(found.unwrap_or_default());
            }
        }
        out.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        out.truncate(k);
        out
    }

    // Groups ke niyam: links group ke andar, entry sabse oonche node par, ginti sahi.
    pub(super) fn check_groups(&self, groups: &Groups) -> std::result::Result<(), String> {
        if groups.of.len() != self.ids.len() {
            return Err("group list nodes jitni nahi".into());
        }
        for n in 0..self.ids.len() as u32 {
            for l in 0..=self.links.level(n) {
                let mut outside = self.links.get(n, l).iter();
                if outside.any(|&x| groups.of[x as usize] != groups.of[n as usize]) {
                    return Err(format!("node {n}: link group ke bahar"));
                }
            }
        }
        let mut nodes = 0;
        for (i, g) in groups.all.iter().enumerate() {
            nodes += g.members.len();
            if g.members
                .iter()
                .any(|&n| groups.of[n as usize] as usize != i)
            {
                return Err(format!("group {i}: member kisi aur group ka"));
            }
            let live = g.members.iter().filter(|&&n| !self.deleted[n as usize]);
            if live.count() != g.live {
                return Err(format!("group {i}: live ginti galat"));
            }
            let highest = g.members.iter().map(|&n| self.links.level(n)).max();
            let entry = g
                .entry
                .filter(|&(n, l)| self.group_of(n) as usize == i && self.links.level(n) == l);
            if entry.map(|e| e.1) != highest {
                return Err(format!("group {i}: entry galat"));
            }
        }
        if nodes != self.ids.len() {
            return Err("koi node do groups mein ya kisi mein nahi".into());
        }
        Ok(())
    }

    /// GROUPS section (groups wale graph mein hi): har group ka entry, phir har node ka group.
    pub(super) fn write_groups(&self, w: &mut Writer) -> io::Result<()> {
        let Some(groups) = &self.groups else {
            return Ok(());
        };
        w.begin(
            tag::GROUPS,
            4 + groups.all.len() as u64 * 8 + groups.of.len() as u64 * 4,
        )?;
        w.u32(groups.all.len() as u32)?;
        for g in &groups.all {
            let (n, level) = g.entry.unwrap_or((NO_ENTRY, 0));
            w.u32(n)?;
            w.u32(level as u32)?;
        }
        for &g in &groups.of {
            w.u32(g)?;
        }
        w.end()
    }

    // `write_groups` ka ulta; nodes padhe ja chuke hon. Baaki niyam `check_invariants` dekhta hai.
    pub(super) fn read_groups(&mut self, r: &mut Reader) -> io::Result<()> {
        let nodes = self.ids.len() as u64;
        let len = r.begin(tag::GROUPS)?;
        let count = r.u32()?;
        if len != 4 + u64::from(count) * 8 + nodes * 4 {
            return Err(bad("groups ki lambai galat"));
        }
        let mut groups = Groups::default();
        for _ in 0..count {
            let (n, level) = (r.u32()?, r.u32()? as usize);
            if n != NO_ENTRY && (u64::from(n) >= nodes || level > MAX_LEVEL) {
                return Err(bad("group ka entry galat"));
            }
            groups.all.push(Group {
                entry: (n != NO_ENTRY).then_some((n, level)),
                ..Group::default()
            });
        }
        for n in 0..nodes as u32 {
            let of = r.u32()?;
            let g = groups
                .all
                .get_mut(of as usize)
                .ok_or_else(|| bad("node ka group hai hi nahi"))?;
            g.members.push(n);
            g.live += usize::from(!self.deleted[n as usize]);
            groups.of.push(of);
        }
        r.end()?;
        self.groups = Some(groups);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hnsw::HnswParams;
    use crate::schema::{Metric, Quantization};
    use std::sync::atomic::AtomicBool;

    fn vector(i: u64) -> Vec<f32> {
        let mut x = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (0..8)
            .map(|_| {
                x ^= x >> 31;
                x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                (x >> 44) as f32 / 1e6
            })
            .collect()
    }

    // Ek bada group (parallel linking wala), kuch beech ke, aur kai ek-do vectors wale.
    fn group(i: u64) -> u32 {
        match i % 10 {
            0..=6 => 0,
            7 | 8 => 1 + (i / 10 % 3) as u32,
            _ => 4 + (i / 10 % 900) as u32,
        }
    }

    fn exact(items: &[(u64, u32)], q: &[f32], g: u32, k: usize) -> Vec<u64> {
        let mut all: Vec<(f32, u64)> = items
            .iter()
            .filter(|x| x.1 == g)
            .map(|x| (crate::vector::distance(Metric::L2, q, &vector(x.0)), x.0))
            .collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        all.into_iter().take(k).map(|x| x.1).collect()
    }

    #[test]
    fn every_group_is_its_own_graph() {
        let n = 16_000u64;
        for threads in [1, 4] {
            let mut h = Hnsw::new(8, Metric::L2, HnswParams::default()).unwrap();
            h.enable_groups();
            // Kuch bulk mein, kuch ek-ek karke (naye group samet), kuch delete.
            for i in 0..n {
                h.push_unlinked(i, &vector(i), group(i)).unwrap();
            }
            assert!(h.link_from(0, threads, &AtomicBool::new(false)));
            let mut items: Vec<(u64, u32)> = (0..n).map(|i| (i, group(i))).collect();
            for i in n..n + 200 {
                let g = if i % 2 == 0 { 0 } else { 5_000 };
                let plan = h.plan_insert(&vector(i), g).unwrap();
                h.finish_insert(i, plan).unwrap();
                items.push((i, g));
            }
            for i in (0..n).step_by(17) {
                assert!(h.delete(i));
            }
            items.retain(|x| x.0 % 17 != 0 || x.0 >= n);
            h.check_invariants().unwrap();
            for quantized in [false, true] {
                if quantized {
                    h.quantize(Quantization::Sq8, 4).unwrap();
                }
                for g in [0, 1, 3, 20, 5_000] {
                    let (mut found, mut wanted) = (0, 0);
                    for q in 0..20 {
                        let q = vector(1_000_000 + q);
                        let hits = h.search_group(&q, 10, 100, g, None).unwrap();
                        let want = exact(&items, &q, g, 10);
                        // Chhota group: jitne hain sab.
                        assert_eq!(hits.len(), want.len());
                        found += hits.iter().filter(|x| want.contains(&x.0)).count();
                        wanted += want.len();
                    }
                    assert!(found * 100 >= wanted * 95, "group {g}: {found}/{wanted}");
                    let all = h.group_ids(g);
                    assert_eq!(all.len(), h.group_len(g));
                    assert_eq!(all.len(), items.iter().filter(|x| x.1 == g).count());
                }
                // Bina group bataye: saare groups milakar.
                let q = vector(77);
                let hits = h.search(&q, 10, 64, None).unwrap();
                assert_eq!(hits.len(), 10);
                assert_eq!(hits[0].0, 77);
            }
            assert!(h
                .search_group(&vector(1), 10, 10, 999_999, None)
                .unwrap()
                .is_empty());
        }
    }
}
