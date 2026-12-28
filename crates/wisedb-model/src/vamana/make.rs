//! Disk graph file banana.
//!
//! 1. Vectors aate hi ek temporary file mein (RAM mein nahi rukte).
//! 2. Sample se PQ codec.
//! 3. Graph: sab vectors `memory` mein aa jaayein to ek saath. Warna **sharded**: k-means se shards, har vector apne do sabse
//!    paas wale shards mein, har shard ka graph alag (RAM mein ek waqt mein ek), phir har node ki do lists ka jod. Do
//!    shards wale vectors hi shards ko aapas mein jodte hain; har shard ka medoid bhi search ki entry hai.
//! 4. Vectors + links blocks mein, PQ codes; `.tmp` -> fsync -> rename -> folder sync.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::build::{build, Graph, SLACK};
use super::disk::{block_crc, DiskIndex, DiskOptions, Head, Layout, SECTOR};
use super::space::Space;
use super::{check_vec, VamanaParams};
use crate::ann_file::{bad, metric_code, publish};
use crate::error::{ModelError, Result};
use crate::hnsw_store::Aligned;
use crate::ivf::{spread, KMeans};
use crate::quant::{Codec, Pq, Quantizer, Work};
use crate::schema::Metric;

// Ek baar mein itne vectors padho.
const CHUNK: usize = 4_096;
// Codec aur shards isi sample se.
const SAMPLE: usize = 65_536;
// Encode mein ek thread ek baar mein itne.
const ENCODE: usize = 64;
const IO_BUFFER: usize = 1 << 20;
// Graph banate waqt RAM ki default seema: isse bade data par shards.
const DEFAULT_MEMORY: usize = 4 << 30;
// Isse chhote shard banane ka koi matlab nahi.
const MIN_SHARD: usize = 256;

/// File kahan, aur kiski.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskTarget {
    /// Folder (pehle se ho).
    pub dir: PathBuf,
    /// Vector index ka id.
    pub index_id: u32,
    /// Is file ka number: har naye build ka alag.
    pub number: u64,
}

impl DiskTarget {
    /// File ka poora path: `<index id>.<number>.dann`.
    pub fn path(&self) -> PathBuf {
        let name = format!("{}.{}.dann", self.index_id, self.number);
        self.dir.join(name)
    }

    fn tmp(&self, what: &str) -> PathBuf {
        let name = format!("{}.{}.{what}.tmp", self.index_id, self.number);
        self.dir.join(name)
    }
}

// Drop par hatne wali file.
#[derive(Debug)]
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0); // na hate to agli baar khulte waqt `.tmp` ki safai
    }
}

// f32 vectors ki temporary file: ek ke baad ek, sirf isi process ke liye.
#[derive(Debug)]
struct Spill {
    // `temp` se pehle drop ho: khuli file Windows par der se hatti hai.
    out: BufWriter<File>,
    temp: Temp,
    dim: usize,
    n: usize,
}

impl Spill {
    fn create(path: PathBuf, dim: usize) -> io::Result<Self> {
        let out = BufWriter::with_capacity(IO_BUFFER, File::create(&path)?);
        Ok(Self {
            out,
            temp: Temp(path),
            dim,
            n: 0,
        })
    }

    fn push(&mut self, v: &[f32]) -> io::Result<()> {
        for x in v {
            self.out.write_all(&x.to_le_bytes())?;
        }
        self.n += 1;
        Ok(())
    }

    // Saare vectors shuru se, tukdon mein: `f(pehla number, vectors)`. `false` = roka gaya.
    fn scan(
        &mut self,
        work: &Work<'_>,
        mut f: impl FnMut(usize, &[f32]) -> io::Result<()>,
    ) -> io::Result<bool> {
        self.out.flush()?;
        let mut input = File::open(&self.temp.0)?;
        let mut bytes = Vec::new();
        let mut rows = Vec::new();
        for first in (0..self.n).step_by(CHUNK) {
            if work.stopped() {
                return Ok(false);
            }
            bytes.resize(CHUNK.min(self.n - first) * self.dim * 4, 0);
            input.read_exact(&mut bytes)?;
            rows.clear();
            let words = bytes.as_chunks::<4>().0.iter();
            rows.extend(words.map(|b| f32::from_le_bytes(*b)));
            f(first, &rows)?;
        }
        Ok(true)
    }

    // `self` ke saare vectors `space` mein, RAM mein.
    fn load(&mut self, space: &Space, work: &Work<'_>) -> io::Result<Option<Aligned>> {
        let dim = self.dim;
        let mut points = Aligned::new(space.dims());
        points.reserve_exact(self.n);
        let mut buf = Vec::new();
        let done = self.scan(work, |_, rows| {
            for v in rows.chunks_exact(dim) {
                space.place(v, &mut buf);
                points.push(&buf);
            }
            Ok(())
        })?;
        Ok(done.then_some(points))
    }
}

// Taiyaar links, node ke kram mein padhne ke liye.
enum Links {
    Whole(Graph),
    Merged(Vec<ShardLinks>),
}

// Ek shard ke links: `[node, ginti, padosi ..]` (poore data ke numbers), node ke kram mein.
struct ShardLinks {
    input: BufReader<File>,
    _temp: Temp,
    left: usize,
    // Agla node aur uske padosi.
    head: Option<(u32, Vec<u32>)>,
}

impl ShardLinks {
    fn advance(&mut self) -> io::Result<()> {
        self.head = None;
        if self.left == 0 {
            return Ok(());
        }
        self.left -= 1;
        let mut word = || {
            let mut b = [0; 4];
            self.input.read_exact(&mut b)?;
            io::Result::Ok(u32::from_le_bytes(b))
        };
        let (node, count) = (word()?, word()?);
        let list = (0..count).map(|_| word()).collect::<io::Result<_>>()?;
        self.head = Some((node, list));
        Ok(())
    }
}

impl Links {
    // Node `n` ke padosi (`n` ek-ek karke badhna chahiye).
    fn next(&mut self, n: u32, r: usize, out: &mut Vec<u32>) -> io::Result<()> {
        out.clear();
        let shards = match self {
            Self::Whole(graph) => {
                out.extend_from_slice(graph.get(n));
                return Ok(());
            }
            Self::Merged(shards) => shards,
        };
        let mut lists = Vec::with_capacity(2);
        for s in shards {
            if s.head.as_ref().is_some_and(|h| h.0 == n) {
                lists.extend(s.head.take().map(|h| h.1));
                s.advance()?;
            }
        }
        // Har list paas wale pehle: baari-baari se lo, taaki kaatna pade to dono ke door wale katein.
        let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
        for i in 0..longest {
            for &x in lists.iter().filter_map(|l| l.get(i)) {
                if out.len() < r && x != n && !out.contains(&x) {
                    out.push(x);
                }
            }
        }
        Ok(())
    }
}

/// Vectors ek-ek karke lo, phir [`Self::finish`] par file. Beech mein chhod do to sab temporary files hat jaati hain.
#[derive(Debug)]
pub struct DiskBuilder {
    target: DiskTarget,
    params: VamanaParams,
    space: Space,
    spill: Spill,
    memory: usize,
}

impl DiskBuilder {
    /// Naya build `target` ke liye.
    pub fn new(
        target: DiskTarget,
        dim: usize,
        metric: Metric,
        params: VamanaParams,
    ) -> Result<Self> {
        let params = params.checked()?;
        let space = Space::new(dim, metric)?;
        let spill = Spill::create(target.tmp("vectors"), dim)?;
        Ok(Self {
            target,
            params,
            space,
            spill,
            memory: DEFAULT_MEMORY,
        })
    }

    /// Graph banate waqt RAM ki lagbhag seema (bytes); data isse bada ho to shards.
    pub fn set_memory(&mut self, bytes: usize) {
        self.memory = bytes;
    }

    /// Agla vector (id = ab tak ki ginti).
    pub fn push(&mut self, v: &[f32]) -> Result<()> {
        check_vec(self.space.dim, v)?;
        if self.spill.n >= u32::MAX as usize {
            return Err(ModelError::InvalidSchema(
                "disk graph mein 2^32 se kam vectors".into(),
            ));
        }
        self.space.note(v);
        self.spill.push(v)?;
        Ok(())
    }

    /// Kitne vectors aa chuke.
    pub fn len(&self) -> usize {
        self.spill.n
    }

    /// Koi vector nahi aaya?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    // Ek shard (ya poora data) mein kitne vectors `memory` mein aate hain: vector + build ki list + aakhri graph.
    fn fits(&self) -> usize {
        let vector = self.space.dims().div_ceil(16) * 64;
        let list = 32 + (self.params.r as f64 * SLACK) as usize * 4 + (self.params.r + 1) * 4 + 8;
        (self.memory / (vector + list)).max(MIN_SHARD)
    }

    /// Kitne shards banenge (1 = sab ek saath).
    pub fn shards(&self) -> usize {
        let fits = self.fits();
        if self.len() <= fits {
            1
        } else {
            // Har vector do jagah, aur 10% khaali jagah taaki aakhri vectors ko bhi paas ka shard mile.
            (self.len() as f64 * 2.2 / fits as f64).ceil() as usize
        }
    }

    /// Graph banao, file likho aur kholo. `None` = `work.stop` se roka gaya. Nayi file [`DiskIndex::set_keep`] tak
    /// temporary hai.
    pub fn finish(mut self, work: &Work<'_>, options: &DiskOptions) -> Result<Option<DiskIndex>> {
        if self.is_empty() {
            return Err(ModelError::InvalidSchema(
                "khaali disk graph nahi banta".into(),
            ));
        }
        let Some(sample) = self.sample(work)? else {
            return Ok(None);
        };
        let dims = self.space.dims();
        let mut pq = Pq::new(dims, Pq::default_m(dims));
        let rows: Vec<&[f32]> = (0..sample.len()).map(|i| sample.get(i)).collect();
        if !pq.train(&rows, work) {
            return Ok(None);
        }
        drop(rows);
        let made = if self.shards() == 1 {
            drop(sample);
            self.whole(work)?
        } else {
            self.sharded(sample, work)?
        };
        let Some((links, entries)) = made else {
            return Ok(None);
        };
        let temp = Temp(self.target.tmp("graph"));
        if !self.write(&temp.0, Codec::Pq(pq), links, &entries, work)? {
            return Ok(None);
        }
        publish(&temp.0, &self.target.path())?;
        let index = DiskIndex::open(&self.target, options);
        match &index {
            Ok(index) => index.set_keep(false),
            Err(_) => drop(Temp(self.target.path())),
        }
        index.map(Some)
    }

    fn sample(&mut self, work: &Work<'_>) -> io::Result<Option<Aligned>> {
        let dim = self.space.dim;
        // Bahut lambe vectors par sample hi seema na tod de.
        let most = (self.memory / 4 / (dim * 4)).clamp(1_024, SAMPLE);
        let picked = spread(self.len(), most, self.params.seed);
        let mut out = Aligned::new(self.space.dims());
        out.reserve_exact(picked.len());
        let mut wanted = picked.into_iter().peekable();
        let (space, mut buf) = (self.space, Vec::new());
        let done = self.spill.scan(work, |first, rows| {
            while let Some(i) = wanted.next_if(|&i| (i - first) * dim < rows.len()) {
                space.place(&rows[(i - first) * dim..][..dim], &mut buf);
                out.push(&buf);
            }
            Ok(())
        })?;
        Ok(done.then_some(out))
    }

    fn whole(&mut self, work: &Work<'_>) -> io::Result<Option<(Links, Vec<u32>)>> {
        let Some(points) = self.spill.load(&self.space, work)? else {
            return Ok(None);
        };
        let graph = build(&points, &self.params, self.space.kernels, work);
        Ok(graph.map(|g| {
            let entry = g.entry;
            (Links::Whole(g), vec![entry])
        }))
    }

    fn sharded(
        &mut self,
        sample: Aligned,
        work: &Work<'_>,
    ) -> io::Result<Option<(Links, Vec<u32>)>> {
        let (space, dim, fits) = (self.space, self.space.dim, self.fits());
        let kmeans = KMeans {
            k: self.shards(),
            seed: self.params.seed,
            spherical: false,
            mini_batch: false,
            kernels: space.kernels,
        };
        let Some(centers) = kmeans.train(&sample, work) else {
            return Ok(None);
        };
        drop(sample);
        // Har vector apne do paas wale shards ki files mein.
        let mut shards = (0..centers.len())
            .map(|s| {
                let path = self.target.tmp(&format!("shard{s}"));
                Ok((Spill::create(path, dim)?, Vec::new()))
            })
            .collect::<io::Result<Vec<(Spill, Vec<u32>)>>>()?;
        let (mut buf, mut near) = (Vec::new(), Vec::new());
        let done = self.spill.scan(work, |first, rows| {
            for (i, v) in rows.chunks_exact(dim).enumerate() {
                space.place(v, &mut buf);
                near.clear();
                near.extend((0..centers.len()).map(|s| {
                    // Bhare hue shard sabse aakhir mein: RAM ki seema bani rahe.
                    let full = shards[s].0.n >= fits;
                    (full, (space.kernels.l2sq)(&buf, centers.get(s)), s)
                }));
                near.sort_unstable_by(|a, b| {
                    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2))
                });
                for &(_, _, s) in near.iter().take(2) {
                    shards[s].0.push(v)?;
                    shards[s].1.push((first + i) as u32);
                }
            }
            Ok(())
        })?;
        if !done {
            return Ok(None);
        }
        // Do lists judengi: har ek thodi chhoti.
        let params = VamanaParams {
            r: (self.params.r * 2 / 3).max(2),
            ..self.params
        };
        let (mut parts, mut entries) = (Vec::new(), Vec::new());
        for (s, (mut spill, ids)) in shards.into_iter().enumerate() {
            if ids.is_empty() {
                continue;
            }
            let Some(points) = spill.load(&space, work)? else {
                return Ok(None);
            };
            drop(spill); // is shard ki file ab nahi chahiye
            let Some(graph) = build(&points, &params, space.kernels, work) else {
                return Ok(None);
            };
            drop(points);
            entries.push(ids[graph.entry as usize]);
            let temp = Temp(self.target.tmp(&format!("links{s}")));
            let mut out = BufWriter::with_capacity(IO_BUFFER, File::create(&temp.0)?);
            for (n, &id) in ids.iter().enumerate() {
                let list = graph.get(n as u32);
                out.write_all(&id.to_le_bytes())?;
                out.write_all(&(list.len() as u32).to_le_bytes())?;
                for &x in list {
                    out.write_all(&ids[x as usize].to_le_bytes())?;
                }
            }
            out.flush()?;
            drop(out);
            let mut part = ShardLinks {
                input: BufReader::with_capacity(IO_BUFFER, File::open(&temp.0)?),
                _temp: temp,
                left: ids.len(),
                head: None,
            };
            part.advance()?;
            parts.push(part);
        }
        entries.sort_unstable();
        entries.dedup();
        Ok(Some((Links::Merged(parts), entries)))
    }

    // `false` = roka gaya.
    fn write(
        &mut self,
        path: &Path,
        codec: Codec,
        mut links: Links,
        entries: &[u32],
        work: &Work<'_>,
    ) -> io::Result<bool> {
        let (space, dim, r, n) = (self.space, self.space.dim, self.params.r, self.len());
        let layout = Layout::new(dim, r);
        let code_len = codec.code_len();
        let mut codes = vec![0u8; n * code_len];
        let mut out = BufWriter::with_capacity(IO_BUFFER, File::create(path)?);
        out.write_all(&[0; SECTOR])?; // header sabse aakhir mein: aadhi file kabhi sahi na lage
        let mut block = Vec::with_capacity(layout.block);
        let mut written = 0;
        let mut near = Vec::new();
        let number = self.target.number;
        let done = self.spill.scan(work, |first, rows| {
            let count = rows.len() / dim;
            let mine = &mut codes[first * code_len..(first + count) * code_len];
            let jobs = mine.chunks_mut(ENCODE * code_len);
            work.each(jobs.zip(rows.chunks(ENCODE * dim)), |(codes, rows)| {
                let mut buf = Vec::new();
                for (code, v) in codes.chunks_mut(code_len).zip(rows.chunks(dim)) {
                    space.place(v, &mut buf);
                    codec.encode(&buf, code);
                }
            });
            for (i, v) in rows.chunks_exact(dim).enumerate() {
                let id = first + i;
                links.next(id as u32, r, &mut near)?;
                let end = block.len() + layout.node();
                block.extend(v.iter().flat_map(|x| x.to_le_bytes()));
                block.extend((near.len() as u32).to_le_bytes());
                block.extend(near.iter().flat_map(|x| x.to_le_bytes()));
                block.resize(end, 0);
                if (id + 1) % layout.per == 0 || id + 1 == n {
                    block.resize(layout.block - 4, 0);
                    let crc = block_crc(number, written, &block);
                    out.write_all(&block)?;
                    out.write_all(&crc.to_le_bytes())?;
                    block.clear();
                    written += 1;
                }
            }
            Ok(())
        })?;
        if !done || work.stopped() {
            return Ok(false); // encode beech mein ruka ho sakta hai
        }
        if written != layout.blocks(n) {
            return Err(bad("disk graph: blocks ki ginti galat"));
        }
        let mut tail: Vec<u8> = entries.iter().flat_map(|e| e.to_le_bytes()).collect();
        let codec_bytes = codec.to_bytes();
        tail.extend_from_slice(&codec_bytes);
        let mut crc = crc32fast::Hasher::new();
        for part in [&tail, &codes] {
            crc.update(part);
            out.write_all(part)?;
        }
        out.write_all(&crc.finalize().to_le_bytes())?;
        let head = Head {
            index_id: self.target.index_id,
            number,
            metric: metric_code(space.metric),
            dim: dim as u32,
            n: n as u32,
            params: self.params,
            reach: space.reach,
            entries: entries.len() as u32,
            codec_len: codec_bytes.len() as u32,
            code_len: code_len as u32,
        };
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&head.to_bytes())?;
        out.flush()?;
        out.get_ref().sync_all()?;
        Ok(true)
    }
}
