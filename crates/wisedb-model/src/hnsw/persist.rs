//! Day 61: graph ko checkpoint file mein likhna aur wapas padhna (file ka dhaancha: `ann_file.rs`).
//!
//! Likhna do hisson mein hai. [`Hnsw::write_graph`] wo likhta hai jo badal sakta hai (deleted flags, links): iske dauran
//! graph nahi badalna chahiye. Vectors ek baar judne ke baad kabhi nahi badalte, isliye unhe [`Hnsw::copy_vectors`] se
//! baad mein, tukdon mein likh sakte hain jab indexer aage badh raha ho.

use std::io;

use super::{Codes, Hnsw, HnswParams, MAX_LEVEL};
use crate::ann_file::{bad, tag, Meta, Reader, Writer};
use crate::schema::Metric;

// Ek node ka NODES section mein hissa: id (8) + deleted (1) + level (1).
const NODE_BYTES: u64 = 10;

impl Hnsw {
    /// Saare nodes (soft-deleted samet).
    pub(crate) fn nodes(&self) -> usize {
        self.ids.len()
    }

    /// Node `n` ka bahar wala id aur wo zinda hai ya nahi.
    pub(crate) fn node(&self, n: usize) -> (u64, bool) {
        (self.ids[n], !self.deleted[n])
    }

    pub(crate) fn params(&self) -> HnswParams {
        self.params
    }

    pub(crate) fn rng_state(&self) -> u64 {
        self.rng_state
    }

    /// Entry node aur uska level.
    pub(crate) fn entry_point(&self) -> Option<(u32, u32)> {
        self.entry.map(|(n, level)| (n, level as u32))
    }

    /// NODES, LINKS0, UPPER, aur groups ho to GROUPS sections.
    pub(crate) fn write_graph(&self, w: &mut Writer) -> io::Result<()> {
        let count = self.ids.len() as u32;
        w.begin(tag::NODES, u64::from(count) * NODE_BYTES)?;
        for n in 0..count {
            w.u64(self.ids[n as usize])?;
            w.u8(u8::from(self.deleted[n as usize]))?;
            w.u8(self.links.level(n) as u8)?; // level <= MAX_LEVEL (32)
        }
        w.end()?;

        // Layer 0: har node ke barabar slots (ginti + 2M), bache hue zero. Lambai pehle se pata rehti hai.
        let row = (self.max_links(0) + 1) * 4;
        w.begin(tag::LINKS0, u64::from(count) * row as u64)?;
        let mut buf = Vec::with_capacity(row);
        for n in 0..count {
            let list = self.links.get(n, 0);
            buf.clear();
            buf.extend_from_slice(&(list.len() as u32).to_le_bytes());
            list.iter()
                .for_each(|x| buf.extend_from_slice(&x.to_le_bytes()));
            buf.resize(row, 0);
            w.put(&buf)?;
        }
        w.end()?;

        // Upar ki layers: sirf un nodes ki lists jo wahan hain, node ke kram mein.
        let lists = |n: u32| (1..=self.links.level(n)).map(move |l| self.links.get(n, l));
        let len: u64 = (0..count)
            .flat_map(lists)
            .map(|list| 4 + list.len() as u64 * 4)
            .sum();
        w.begin(tag::UPPER, len)?;
        for list in (0..count).flat_map(lists) {
            w.u32(list.len() as u32)?;
            for &x in list {
                w.u32(x)?;
            }
        }
        w.end()?;
        self.write_groups(w)
    }

    /// Vectors codes ke roop mein hain?
    pub(crate) fn is_quantized(&self) -> bool {
        self.codes.is_some()
    }

    /// QUANT section (quantized graph mein hi): codec ke parameters aur drift ka hisaab. `write_graph` ki tarah iske
    /// dauran bhi graph nahi badalna chahiye.
    pub(crate) fn write_codec(&self, w: &mut Writer) -> io::Result<()> {
        let Some(codes) = &self.codes else {
            return Ok(());
        };
        let bytes = codes.header();
        w.begin(tag::QUANT, bytes.len() as u64)?;
        w.put(&bytes)?;
        w.end()
    }

    /// File mein vectors wale section ka tag, aur ek node ke bytes.
    pub(crate) fn vector_section(&self) -> (u8, usize) {
        match &self.codes {
            None => (tag::VECTORS, self.dim * 4),
            Some(codes) => (tag::CODES, codes.bytes_per_node()),
        }
    }

    /// Nodes `from..to` ke vectors (ya codes) ke bytes `out` mein jodo.
    pub(crate) fn copy_vectors(&self, from: usize, to: usize, out: &mut Vec<u8>) {
        if let Some(codes) = &self.codes {
            out.extend_from_slice(codes.rows(from, to));
            return;
        }
        let mut decode = Vec::new();
        for n in from..to {
            for x in self.vectors.get(n as u32, &mut decode) {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
    }

    /// `write_graph` + vectors ka ulta: KEYS section `keys` padhta hai (kram file wala hi hai). Nateeja poora jaancha hua.
    pub(crate) fn read_graph(
        r: &mut Reader,
        meta: &Meta,
        metric: Metric,
        params: HnswParams,
        keys: impl FnOnce(&mut Reader, &Self) -> io::Result<()>,
    ) -> io::Result<Self> {
        let dim = meta.dim as usize;
        let mut g = Self::new(dim, metric, params).map_err(|e| bad(e.to_string()))?;
        let count = u32::try_from(meta.nodes).map_err(|_| bad("nodes bahut zyada"))?;
        let expect = |got: u64, each: usize| {
            if got == u64::from(count) * each as u64 {
                Ok(())
            } else {
                Err(bad("section ki lambai nodes se mel nahi khaati"))
            }
        };

        expect(r.begin(tag::NODES)?, NODE_BYTES as usize)?;
        // Lambai file size ke andar hai, to itni jagah pehle se lena surakshit hai (beech mein dugna karke copy nahi).
        g.reserve_graph(count as usize);
        for n in 0..count {
            let id = r.u64()?;
            let deleted = r.u8()? != 0;
            let level = usize::from(r.u8()?);
            if level > MAX_LEVEL {
                return Err(bad("level bahut ooncha"));
            }
            g.ids.push(id);
            g.deleted.push(deleted);
            g.links.push_node(level);
            if !deleted {
                g.live += 1;
                if g.by_id.insert(id, n).is_some() {
                    return Err(bad("node id do baar"));
                }
            }
        }
        r.end()?;

        let max0 = g.max_links(0);
        let mut row = vec![0u8; (max0 + 1) * 4];
        let mut list = Vec::with_capacity(max0);
        expect(r.begin(tag::LINKS0)?, row.len())?;
        for n in 0..count {
            r.take(&mut row)?;
            let mut words = row
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_le_bytes(*b));
            let len = words.next().unwrap_or(0) as usize;
            if len > max0 {
                return Err(bad("layer 0 ki list bahut lambi"));
            }
            list.clear();
            list.extend(words.take(len));
            g.links.set(n, 0, &list);
        }
        r.end()?;

        r.begin(tag::UPPER)?;
        for n in 0..count {
            for l in 1..=g.links.level(n) {
                let len = r.u32()? as usize;
                if len > g.max_links(l) {
                    return Err(bad("upar ki list bahut lambi"));
                }
                list.clear();
                for _ in 0..len {
                    list.push(r.u32()?);
                }
                g.links.set(n, l, &list);
            }
        }
        r.end()?;

        if meta.partition.is_some() {
            g.read_groups(r)?;
        }
        keys(r, &g)?;

        if meta.coded {
            // Lambai file size ke andar hai, to itni memory maangna surakshit hai.
            let mut header = vec![0u8; r.begin(tag::QUANT)? as usize];
            r.take(&mut header)?;
            r.end()?;
            let mut codes = Codes::from_header(meta.quantization, dim, metric, &header)
                .map_err(|e| bad(e.to_string()))?;
            let len = r.begin(tag::CODES)?;
            expect(len, codes.bytes_per_node())?;
            let mut rows = vec![0u8; len as usize];
            r.take(&mut rows)?;
            r.end()?;
            codes.set_rows(metric, rows);
            g.codes = Some(codes);
        } else {
            let mut bytes = vec![0u8; dim * 4];
            let mut vector = Vec::with_capacity(dim);
            expect(r.begin(tag::VECTORS)?, bytes.len())?;
            g.vectors.reserve(count as usize);
            for _ in 0..count {
                r.take(&mut bytes)?;
                vector.clear();
                vector.extend(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b)),
                );
                g.vectors.push(&vector); // file mein pehle se andar wala (normalize) roop
            }
            r.end()?;
        }
        g.recount();

        g.entry = (count > 0 && !g.is_grouped()).then_some((meta.entry.0, meta.entry.1 as usize));
        g.rng_state = meta.rng_state;
        if g.entry.is_some_and(|(n, _)| n >= count) {
            return Err(bad("entry node hai hi nahi"));
        }
        // Crc sirf disk ki kharabi pakadta hai; galat links par search panic na kare isliye graph ke niyam bhi.
        g.check_invariants().map_err(bad)?;
        Ok(g)
    }

    /// `extra` aur nodes ke liye jagah: bharte waqt buffers baar-baar dugne hokar copy na hon.
    pub(crate) fn reserve(&mut self, extra: usize) {
        self.reserve_graph(extra);
        self.vectors.reserve(extra);
    }

    // Vectors ke siwa sab.
    fn reserve_graph(&mut self, extra: usize) {
        self.ids.reserve(extra);
        self.deleted.reserve(extra);
        self.by_id.reserve(extra);
        self.links.reserve(extra);
    }
}
