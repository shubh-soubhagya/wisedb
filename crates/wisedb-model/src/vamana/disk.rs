//! Graph ki disk file aur us par search (DiskANN).
//!
//! ```text
//! block 0 (4096)  : header (magic, version, ginti, lambai ..), aakhri 4 bytes crc32
//! node blocks     : har block 4096 ka guna, 4096 par aligned; aakhri 4 bytes crc32 (file number + block number samet)
//! tail            : entries (u32 ..) | PQ codec | PQ codes | crc32
//! node            : asli f32 vector | padosi ginti (u32) | padosi (r x u32)
//! ```
//! - Node 4092 bytes mein aa jaaye to ek block = ek sector, aur jitne poore nodes aayein utne (SIFT 128d, r 64: 5).
//! - Na aaye (1536d f32 akela 6 KB hai) to ek node = kai lagataar sectors (1536d: 2), **ek hi read** mein. Vector chhota
//!   karke (sq8) ek sector mein thunsna sasta hota, par tab lautaya distance asli nahi rehta.
//!
//! File ek baar banti hai, phir kabhi nahi badalti. Header, tail aur lambai khulte waqt jaanche jaate hain, har node block har
//! read par: kharab file se error aata hai, galat nateeja nahi. Saare numbers little-endian.
//!
//! **Search:** RAM ke PQ codes se beam (`l`); har kadam sabse paas ke `beam` nodes ke blocks padho, unke asli vectors se
//! distance (rerank muft) aur unke padosi beam mein. Reads abhi ek ke baad ek hain (simple pread).

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::build::Beam;
use super::space::Space;
use super::{check_vec, DiskTarget, VamanaParams};
use crate::ann_file::{bad, metric_code};
use crate::error::Result;
use crate::quant::{Codec, Quantizer, Table};
use crate::schema::{Metric, Quantization};
use crate::simd::prefetch;

const MAGIC: &[u8; 8] = b"WDBDANN\0";
/// File format ka version. Dhaancha badle to badhao: anjaane version par index storage se dobara banta hai.
const VERSION: u8 = 1;
/// SSD ka sector, aur bina OS cache wale read ki sabse chhoti ikaai.
pub(super) const SECTOR: usize = 4096;
// Garam nodes: kul ka itna hissa, zyada se zyada itne.
const CACHE_SHARE: usize = 100;
const CACHE_MAX: usize = 10_000;
// Ek file ke zyada se zyada itne handles.
const MAX_HANDLES: usize = 16;

/// Nodes blocks mein kaise baithte hain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub(super) dim: usize,
    pub(super) r: usize,
    /// Ek block ke bytes.
    pub(super) block: usize,
    /// Ek block mein nodes.
    pub(super) per: usize,
}

impl Layout {
    pub(super) fn new(dim: usize, r: usize) -> Self {
        let node = Self::node_len(dim, r);
        let per = (SECTOR - 4) / node;
        Self {
            dim,
            r,
            block: if per > 0 {
                SECTOR
            } else {
                (node + 4).div_ceil(SECTOR) * SECTOR
            },
            per: per.max(1),
        }
    }

    fn node_len(dim: usize, r: usize) -> usize {
        (dim + 1 + r) * 4
    }

    pub(super) fn node(&self) -> usize {
        Self::node_len(self.dim, self.r)
    }

    /// `n` nodes ke blocks.
    pub(super) fn blocks(&self, n: usize) -> usize {
        n.div_ceil(self.per)
    }

    // Node `n` ka block, aur us block mein uske bytes.
    fn place(&self, n: u32) -> (usize, std::ops::Range<usize>) {
        let (block, i) = (n as usize / self.per, n as usize % self.per);
        (block, i * self.node()..(i + 1) * self.node())
    }

    /// Block `b` file mein kahan.
    pub(super) fn offset(&self, b: usize) -> u64 {
        SECTOR as u64 + b as u64 * self.block as u64
    }
}

/// File ka header.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Head {
    pub(super) index_id: u32,
    pub(super) number: u64,
    pub(super) metric: u8,
    pub(super) dim: u32,
    pub(super) n: u32,
    pub(super) params: VamanaParams,
    pub(super) reach: f32,
    pub(super) entries: u32,
    pub(super) codec_len: u32,
    pub(super) code_len: u32,
}

impl Head {
    pub(super) fn to_bytes(self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend([
            VERSION,
            self.metric,
            u8::from(self.params.two_pass),
            0, // aage ke liye khaali
        ]);
        out.extend(self.index_id.to_le_bytes());
        out.extend(self.number.to_le_bytes());
        out.extend(self.params.seed.to_le_bytes());
        for x in [
            self.dim,
            self.n,
            self.params.r as u32,
            self.params.l as u32,
            self.params.alpha.to_bits(),
            self.reach.to_bits(),
            self.entries,
            self.codec_len,
            self.code_len,
        ] {
            out.extend(x.to_le_bytes());
        }
        out.resize(SECTOR - 4, 0);
        out.extend(crc32fast::hash(&out).to_le_bytes());
        out
    }

    fn from_bytes(b: &[u8; SECTOR]) -> io::Result<Self> {
        if &b[..8] != MAGIC {
            return Err(bad("disk graph: magic galat"));
        }
        if b[8] != VERSION {
            return Err(bad(format!("disk graph: anjaana version {}", b[8])));
        }
        let u32_at = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let u64_at = |at: usize| u64::from(u32_at(at)) | u64::from(u32_at(at + 4)) << 32;
        if crc32fast::hash(&b[..SECTOR - 4]) != u32_at(SECTOR - 4) {
            return Err(bad("disk graph: header ka crc nahi mila"));
        }
        let head = Self {
            metric: b[9],
            index_id: u32_at(12),
            number: u64_at(16),
            dim: u32_at(32),
            n: u32_at(36),
            params: VamanaParams {
                r: u32_at(40) as usize,
                l: u32_at(44) as usize,
                alpha: f32::from_bits(u32_at(48)),
                two_pass: b[10] != 0,
                seed: u64_at(24),
            },
            reach: f32::from_bits(u32_at(52)),
            entries: u32_at(56),
            codec_len: u32_at(60),
            code_len: u32_at(64),
        };
        // Crc sahi hone par bhi: aage ki lambaiyan inhi se nikalti hain.
        if head.n == 0 || head.dim == 0 || head.entries == 0 || head.code_len == 0 {
            return Err(bad("disk graph: header mein bekaar ginti"));
        }
        Ok(head)
    }

    fn tail_len(&self) -> u64 {
        u64::from(self.entries) * 4
            + u64::from(self.codec_len)
            + u64::from(self.n) * u64::from(self.code_len)
    }
}

/// Block ka crc: apni jagah aur file number samet, taaki kisi aur jagah ka sahi block yahan na chale.
pub(super) fn block_crc(number: u64, block: usize, data: &[u8]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(&number.to_le_bytes());
    h.update(&(block as u64).to_le_bytes());
    h.update(data);
    h.finalize()
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, at)
}

// `seek_read` ek baar mein kam bytes de sakta hai, isliye loop.
#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut done = 0;
    while done < buf.len() {
        let n = file.seek_read(&mut buf[done..], at + done as u64)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        done += n;
    }
    Ok(())
}

#[cfg(windows)]
fn open_blocks(path: &Path, direct: bool) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    let flags = if direct { FILE_FLAG_NO_BUFFERING } else { 0 };
    OpenOptions::new().read(true).custom_flags(flags).open(path)
}

// Linux par O_DIRECT ka number CPU ke hisaab se badalta hai; `libc` ke bina wahan hamesha OS cache ke saath.
#[cfg(not(windows))]
fn open_blocks(path: &Path, _direct: bool) -> io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

// Bina OS cache wale read ko buffer bhi sector par aligned chahiye.
#[derive(Clone, Copy, Debug)]
#[repr(C, align(4096))]
struct Page([u8; SECTOR]);

#[derive(Debug, Default)]
struct Pages(Vec<Page>);

impl Pages {
    // `len` (sector ka guna) bytes; purana data bacha ho sakta hai.
    fn bytes(&mut self, len: usize) -> &mut [u8] {
        let pages = len.div_ceil(SECTOR);
        if self.0.len() < pages {
            self.0.resize(pages, Page([0; SECTOR]));
        }
        let pages = &mut self.0[..pages];
        // SAFETY: `Page` `repr(C)` hai aur sirf `[u8; SECTOR]` (size = align = 4096, padding nahi), to `pages` lagataar
        // `pages.len() * SECTOR` shuru kiye hue bytes hain. Slice usi udhaar se bandha hai.
        let all = unsafe {
            std::slice::from_raw_parts_mut(pages.as_mut_ptr().cast::<u8>(), pages.len() * SECTOR)
        };
        &mut all[..len]
    }
}

// Node numbers ka sasta hash (std wala SipHash yahan har padosi par bhaari).
#[derive(Default)]
struct NodeHasher(u64);

impl Hasher for NodeHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u32(u32::from(b) ^ (self.0 >> 32) as u32);
        }
    }
    fn write_u32(&mut self, x: u32) {
        let h = u64::from(x).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ (h >> 32); // hashbrown upar aur neeche dono bits dekhta hai
    }
}

type NodeMap<V> = HashMap<u32, V, BuildHasherDefault<NodeHasher>>;
type NodeSet = HashSet<u32, BuildHasherDefault<NodeHasher>>;

/// Ek ya zyada searches ke counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskStats {
    /// File se padhe gaye blocks (har ek ek read; OS cache se aaye to bhi).
    pub reads: u64,
    /// Padhe gaye bytes.
    pub bytes: u64,
    /// Kitne kadmon mein reads hue. Reads saath-saath chalte to deri lagbhag itne reads jitni hoti.
    pub rounds: u64,
    /// RAM wale garam nodes se mile.
    pub cache_hits: u64,
    /// PQ code se nikle distances.
    pub code_distances: u64,
}

/// File kaise khole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskOptions {
    /// OS cache ke bina padho (sirf Windows): asli disk ka naap.
    pub direct: bool,
    /// RAM mein itne garam nodes (entry ke paas wale). `None` = 1%, zyada se zyada 10,000.
    pub cache_nodes: Option<usize>,
}

/// Ek search ki settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSearch {
    /// Kitne nateeje.
    pub k: usize,
    /// Beam mein kitne candidates (`max(l, k)`): recall aur reads dono isi se.
    pub l: usize,
    /// Har kadam kitne nodes ek saath padho.
    pub beam: usize,
}

// Ek search ka saamaan.
#[derive(Default)]
struct Desk {
    seen: NodeSet,
    beam: Beam,
    table: Table,
    aim: Vec<f32>,
    vector: Vec<f32>,
    near: Vec<u32>,
    pages: Pages,
    scored: Vec<(f32, u32)>,
    picked: Vec<u32>,
    jobs: Vec<(usize, u32)>,
}

thread_local! {
    static DESK: Cell<Option<Box<Desk>>> = const { Cell::new(None) };
    // Ye thread file ka kaunsa handle le.
    static HANDLE: usize = {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed)
    };
}

/// Khuli hui disk graph file. Kai threads ek saath search kar sakte hain.
#[derive(Debug)]
pub struct DiskIndex {
    // Windows ek handle par ek waqt mein ek hi read chalne deta hai, isliye kai handles.
    files: Vec<File>,
    target: DiskTarget,
    // `false` = kisi checkpoint mein iska zikr nahi: drop par file bhi hatao.
    keep: AtomicBool,
    head: Head,
    layout: Layout,
    space: Space,
    entries: Vec<u32>,
    codec: Codec,
    codes: Vec<u8>,
    // Garam nodes ke bytes, file jaise.
    cache: NodeMap<Box<[u8]>>,
}

impl Drop for DiskIndex {
    fn drop(&mut self) {
        if !*self.keep.get_mut() {
            self.files.clear();
            let _ = std::fs::remove_file(self.target.path()); // na hate to agli baar khulte waqt safai
        }
    }
}

impl DiskIndex {
    /// `target` ki file kholo aur jaancho. Node blocks yahan nahi, padhte waqt jaanche jaate hain.
    pub fn open(target: &DiskTarget, options: &DiskOptions) -> Result<Self> {
        Ok(Self::open_file(target, options)?)
    }

    fn open_file(target: &DiskTarget, options: &DiskOptions) -> io::Result<Self> {
        let path = target.path();
        let mut file = File::open(&path)?;
        let len = file.metadata()?.len();
        let mut raw = [0u8; SECTOR];
        file.read_exact(&mut raw)?;
        let head = Head::from_bytes(&raw)?;
        if (head.index_id, head.number) != (target.index_id, target.number) {
            return Err(bad("disk graph: kisi aur index ki file"));
        }
        let metric = [Metric::L2, Metric::Dot, Metric::Cosine]
            .into_iter()
            .find(|&m| metric_code(m) == head.metric)
            .ok_or_else(|| bad("disk graph: anjaana metric"))?;
        let layout = Layout::new(head.dim as usize, head.params.r);
        let at = layout.offset(layout.blocks(head.n as usize));
        // Aage ki saari memory isi lambai ke andar hai.
        if len != at + head.tail_len() + 4 {
            return Err(bad("disk graph: file ki lambai galat"));
        }
        file.seek(SeekFrom::Start(at))?;
        let mut crc = crc32fast::Hasher::new();
        let mut take = |len: usize| -> io::Result<Vec<u8>> {
            let mut out = vec![0; len];
            file.read_exact(&mut out)?;
            crc.update(&out);
            Ok(out)
        };
        let entries: Vec<u32> = take(head.entries as usize * 4)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        let codec = take(head.codec_len as usize)?;
        let codes = take(head.n as usize * head.code_len as usize)?;
        let mut want = [0; 4];
        file.read_exact(&mut want)?;
        if crc.finalize() != u32::from_le_bytes(want) {
            return Err(bad("disk graph: codes ka crc nahi mila"));
        }
        let mut space = Space::new(head.dim as usize, metric).map_err(|e| bad(e.to_string()))?;
        space.reach = head.reach;
        let codec = Codec::from_bytes(Quantization::Pq, space.dims(), &codec)
            .map_err(|e| bad(e.to_string()))?;
        if codec.code_len() != head.code_len as usize || entries.iter().any(|&e| e >= head.n) {
            return Err(bad("disk graph: codec ya entry galat"));
        }
        let handles = std::thread::available_parallelism().map_or(1, |n| n.get());
        let files = (0..handles.min(MAX_HANDLES))
            .map(|_| open_blocks(&path, options.direct))
            .collect::<io::Result<_>>()?;
        let mut index = Self {
            files,
            target: target.clone(),
            keep: AtomicBool::new(true),
            head,
            layout,
            space,
            entries,
            codec,
            codes,
            cache: NodeMap::default(),
        };
        let share = (index.len() / CACHE_SHARE).min(CACHE_MAX);
        index.warm(options.cache_nodes.unwrap_or(share))?;
        Ok(index)
    }

    // Entry se shuru karke hop ke kram mein `count` nodes RAM mein: har search inhi se guzarti hai.
    fn warm(&mut self, count: usize) -> io::Result<()> {
        let mut todo: VecDeque<u32> = self.entries.iter().copied().collect();
        let mut seen: NodeSet = todo.iter().copied().collect();
        let (mut pages, mut near) = (Pages::default(), Vec::new());
        while let Some(n) = todo.pop_front().filter(|_| self.cache.len() < count) {
            let (b, at) = self.layout.place(n);
            let block = pages.bytes(self.layout.block);
            self.read_block(b, block)?;
            near.clear();
            self.neighbours(&block[at.clone()], &mut near)?;
            todo.extend(near.iter().copied().filter(|&x| seen.insert(x)));
            self.cache.insert(n, block[at].into());
        }
        Ok(())
    }

    fn read_block(&self, b: usize, out: &mut [u8]) -> io::Result<()> {
        let file = &self.files[HANDLE.with(|h| h % self.files.len())];
        read_at(file, out, self.layout.offset(b))?;
        let (data, crc) = out.split_at(self.layout.block - 4);
        if block_crc(self.head.number, b, data).to_le_bytes() != crc {
            return Err(bad(format!("disk graph: block {b} ka crc nahi mila")));
        }
        Ok(())
    }

    // Node ke padosi `out` mein.
    fn neighbours(&self, node: &[u8], out: &mut Vec<u32>) -> io::Result<()> {
        let mut words = node[self.layout.dim * 4..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b));
        let count = words.next().unwrap_or(0) as usize;
        if count > self.layout.r {
            return Err(bad("disk graph: padosi zyada"));
        }
        for x in words.take(count) {
            if x >= self.head.n {
                return Err(bad("disk graph: padosi ginti se bahar"));
            }
            out.push(x);
        }
        Ok(())
    }

    /// Vectors ki ginti. Ids = `0..len`.
    pub fn len(&self) -> usize {
        self.head.n as usize
    }

    /// Kabhi khaali nahi hoti (khaali graph ki file banti hi nahi).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Graph ke parameters.
    pub fn params(&self) -> VamanaParams {
        self.head.params
    }

    /// Kaunsi file.
    pub fn target(&self) -> &DiskTarget {
        &self.target
    }

    /// Vectors ki lambai aur metric.
    pub(crate) fn shape(&self) -> (usize, Metric) {
        (self.space.dim, self.space.metric)
    }

    /// RAM: codes, codec, entries aur garam nodes. (OS ka file cache isme nahi.)
    pub fn memory_bytes(&self) -> usize {
        // Garam node: bytes + map ka khaana (number, pointer + lambai, control byte; 7/8 tak bharta hai).
        let hot = self.cache.len() * self.layout.node() + self.cache.capacity() * 8 / 7 * 25;
        self.codes.len() + self.codec.memory_bytes() + self.entries.len() * 4 + hot
    }

    /// File ke bytes.
    pub fn file_bytes(&self) -> u64 {
        let blocks = self.layout.blocks(self.len());
        self.layout.offset(blocks) + self.head.tail_len() + 4
    }

    /// Ek node ke read ke bytes, aur utne mein kitne nodes.
    pub fn block(&self) -> (usize, usize) {
        (self.layout.block, self.layout.per)
    }

    /// `false` = is value ke drop par file bhi hat jaaye (naya bana index shuru mein aisa hi hai).
    pub fn set_keep(&self, keep: bool) {
        self.keep.store(keep, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Sabse nazdeek `s.k`: `(id, asli distance)`, paas wala pehle (barabari par chhota id). `filter` sirf nateejon par
    /// lagta hai, raaste par nahi: maanne wale kam hon to `s.l` badhao. File kharab ho to error.
    pub fn search(
        &self,
        query: &[f32],
        s: &DiskSearch,
        filter: Option<&dyn Fn(u64) -> bool>,
        st: &mut DiskStats,
    ) -> Result<Vec<(u64, f32)>> {
        check_vec(self.space.dim, query)?;
        if s.k == 0 {
            return Ok(Vec::new());
        }
        let mut desk = DESK.with(Cell::take).unwrap_or_default();
        let done = self.walk(query, s, st, &mut desk);
        let scored = &mut desk.scored;
        scored.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let found = scored
            .iter()
            .map(|&(d, n)| (u64::from(n), d))
            .filter(|&(id, _)| filter.is_none_or(|f| f(id)))
            .take(s.k)
            .collect();
        DESK.with(|c| c.set(Some(desk)));
        done?;
        Ok(found)
    }

    // Nateeja `desk.scored`: har dekha gaya node, asli distance ke saath.
    fn walk(
        &self,
        query: &[f32],
        s: &DiskSearch,
        st: &mut DiskStats,
        desk: &mut Desk,
    ) -> io::Result<()> {
        self.space.aim(query, &mut desk.aim);
        self.codec.distance_table(&desk.aim, &mut desk.table);
        desk.seen.clear();
        desk.scored.clear();
        desk.beam.reset(s.l.max(s.k));
        desk.near.clear();
        desk.near.extend_from_slice(&self.entries);
        self.score_codes(desk, st);
        let size = self.layout.block;
        loop {
            desk.picked.clear();
            while desk.picked.len() < s.beam.max(1) {
                let Some((_, n)) = desk.beam.next() else {
                    break;
                };
                desk.picked.push(n);
            }
            if desk.picked.is_empty() {
                return Ok(());
            }
            desk.jobs.clear();
            for i in 0..desk.picked.len() {
                let n = desk.picked[i];
                if let Some(node) = self.cache.get(&n) {
                    st.cache_hits += 1;
                    self.visit(query, n, node, desk, st)?;
                } else {
                    desk.jobs.push((self.layout.place(n).0, n));
                }
            }
            if desk.jobs.is_empty() {
                continue;
            }
            st.rounds += 1;
            desk.jobs.sort_unstable(); // ek hi block ke do nodes ek read mein
            let mut pages = std::mem::take(&mut desk.pages);
            let buf = pages.bytes(desk.jobs.len() * size);
            let mut last = None;
            for (i, &(b, _)) in desk.jobs.iter().enumerate() {
                if last == Some(b) {
                    buf.copy_within((i - 1) * size..i * size, i * size);
                    continue;
                }
                self.read_block(b, &mut buf[i * size..(i + 1) * size])?;
                last = Some(b);
                st.reads += 1;
                st.bytes += size as u64;
            }
            for i in 0..desk.jobs.len() {
                let n = desk.jobs[i].1;
                let node = &buf[i * size..][self.layout.place(n).1];
                self.visit(query, n, node, desk, st)?;
            }
            desk.pages = pages;
        }
    }

    // Padha hua node: asli distance, aur naye padosi beam mein.
    fn visit(
        &self,
        query: &[f32],
        n: u32,
        node: &[u8],
        desk: &mut Desk,
        st: &mut DiskStats,
    ) -> io::Result<()> {
        desk.vector.clear();
        let words = node[..self.layout.dim * 4].as_chunks::<4>().0.iter();
        desk.vector.extend(words.map(|b| f32::from_le_bytes(*b)));
        let d = crate::vector::distance(self.space.metric, query, &desk.vector);
        desk.scored.push((d, n));
        desk.near.clear();
        self.neighbours(node, &mut desk.near)?;
        self.score_codes(desk, st);
        Ok(())
    }

    // `desk.near` ke pehli baar dikhe nodes, PQ ki doori se beam mein.
    fn score_codes(&self, desk: &mut Desk, st: &mut DiskStats) {
        let len = self.head.code_len as usize;
        let code = |n: u32| &self.codes[n as usize * len..][..len];
        let seen = &mut desk.seen;
        desk.near.retain(|&n| seen.insert(n));
        for &n in &desk.near {
            prefetch(code(n).as_ptr());
        }
        st.code_distances += desk.near.len() as u64;
        for &n in &desk.near {
            desk.beam.add(self.codec.dist(&desk.table, code(n)), n);
        }
    }
}
