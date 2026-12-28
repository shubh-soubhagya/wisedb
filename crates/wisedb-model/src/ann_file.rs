//! HNSW graph ki checkpoint file ka dhaancha (Day 61): `<data dir>/ann/<index_id>.hnsw`.
//!
//! ```text
//! magic "WDBHNSW\0" (8) | format version (1) | sections ...
//! section = tag (1) | payload length (u64 LE) | payload | crc32(tag + length + payload) (u32 LE)
//! ```
//! Sections isi kram mein: META, NODES, LINKS0, UPPER, KEYS, VECTORS, END (khaali). Saare numbers little-endian.
//!
//! Version 2 (Day 62) = jis index par quantization maangi gayi hai. Codec train ho chuka ho to VECTORS ki jagah QUANT
//! (parameters + drift ka hisaab) aur CODES. Bina quantization wali files version 1 hi rehti hain, byte-dar-byte
//! pehle jaisi: purana binary bhi unhe padhta hai, aur version 2 ko saaf mana karke graph dobara banata hai.
//!
//! Version 3 (Day 63) = partition column wala index: UPPER ke baad GROUPS (har group ka entry, har node ka group), aur
//! KEYS ke baad PARTS (har group ki partition value).
//!
//! Version 4 (Day 64) = IVF index (`ivf/persist.rs`): META, CENTROIDS, LISTS, KEYS, VECTORS, END. META ke aakhri do
//! khaali bytes mein se pehla index ki kism hai (HNSW = 0, isliye purani files wahi).
//!
//! Version 5 (Day 65) = DiskANN index (`vamana/live.rs`): META, DISK (kaunsi `.dann` file, uske tombstones), phir RAM wale naye
//! vectors ka graph: NODES, LINKS0, UPPER, KEYS (sab rows ki), VECTORS, END.
//!
//! File sirf **cache** hai: source of truth storage ke vectors hain. Isliye kuch bhi shak ho (version, crc, lambai,
//! params, epoch) to file chhod di jaati hai aur graph vectors se dobara banta hai.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use wisedb_storage::sync_dir;

use crate::schema::{Metric, Quantization, VectorColDef};

const MAGIC: &[u8; 8] = b"WDBHNSW\0";
/// File format ka version. Dhaancha badle to badhao: anjaane version ki file chhod di jaati hai (dobara build).
const FORMAT_V1: u8 = 1;
/// Quantization wale index ki file.
const FORMAT_V2: u8 = 2;
/// Partition column wale index ki file.
const FORMAT_V3: u8 = 3;
/// IVF index ki file.
const FORMAT_V4: u8 = 4;
/// DiskANN index ki file.
const FORMAT_V5: u8 = 5;
// Disk IO itne bade tukdon mein.
const IO_BUFFER: usize = 1 << 20;

/// Sections ke tags.
pub(crate) mod tag {
    pub(crate) const META: u8 = 1;
    pub(crate) const NODES: u8 = 2;
    pub(crate) const LINKS0: u8 = 3;
    pub(crate) const UPPER: u8 = 4;
    pub(crate) const KEYS: u8 = 5;
    pub(crate) const VECTORS: u8 = 6;
    pub(crate) const END: u8 = 7;
    pub(crate) const QUANT: u8 = 8;
    pub(crate) const CODES: u8 = 9;
    pub(crate) const GROUPS: u8 = 10;
    pub(crate) const PARTS: u8 = 11;
    pub(crate) const CENTROIDS: u8 = 12;
    pub(crate) const LISTS: u8 = 13;
    pub(crate) const DISK: u8 = 14;
}

/// Kharab / na samajh aane wali file ka error.
pub(crate) fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Graph files wala folder.
pub(crate) fn dir_of(data_dir: &Path) -> PathBuf {
    data_dir.join("ann")
}

/// Ek index ki file.
pub(crate) fn path_of(dir: &Path, index_id: u32) -> PathBuf {
    dir.join(format!("{index_id}.hnsw"))
}

/// File ke naam se index id (`7.hnsw` -> 7).
pub(crate) fn id_of(name: &str) -> Option<u32> {
    name.strip_suffix(".hnsw")?.parse().ok()
}

/// File hatao; pehle se na ho to theek.
pub(crate) fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// META section: file kis index ki hai, kis waqt tak ki hai, aur graph ke chhote numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Meta {
    pub(crate) index_id: u32,
    pub(crate) dim: u32,
    pub(crate) metric: u8,
    /// HNSW ka `M`; IVF mein DDL wala `nlist` (0 = khud chuna).
    pub(crate) m: u32,
    pub(crate) ef_construction: u32,
    pub(crate) seed: u64,
    /// Poora data badalne (restore) par badhne wala number. Alag ho to file kisi purane data ki hai.
    pub(crate) epoch: u64,
    /// Is commit ts tak ke saare badlav file mein hain; iske baad ke index log se lagte hain.
    pub(crate) last_applied_ts: u64,
    pub(crate) nodes: u64,
    /// Entry node aur uska level (`nodes == 0` par bekaar).
    pub(crate) entry: (u32, u32),
    /// HNSW ka rng; DiskANN mein uski `.dann` file ka number (0 = file nahi).
    pub(crate) rng_state: u64,
    pub(crate) next_node: u64,
    /// `ef` kis recall target (percent) ke liye tune hua; 0 = koi target nahi.
    pub(crate) recall: u8,
    pub(crate) tuned_ef: u64,
    pub(crate) tuned_rows: u64,
    /// Index par kaunsi quantization maangi gayi hai.
    pub(crate) quantization: Quantization,
    /// Codec train ho chuka: file mein f32 vectors nahi, codes hain. (Bahut kam rows wala index f32 par hi rehta hai.)
    pub(crate) coded: bool,
    /// Partition column (`columns` mein jagah).
    pub(crate) partition: Option<u32>,
    /// Index ki kism.
    pub(crate) kind: Kind,
}

/// META mein index ki kism; number file mein jaata hai.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Hnsw = 0,
    Ivf = 1,
    Disk = 2,
}

/// Metric ka file wala number.
pub(crate) fn metric_code(m: Metric) -> u8 {
    match m {
        Metric::L2 => 0,
        Metric::Dot => 1,
        Metric::Cosine => 2,
    }
}

/// Quantization ka file wala number.
fn quantization_code(q: Quantization) -> u8 {
    match q {
        Quantization::None => 0,
        Quantization::Sq8 => 1,
        Quantization::Pq => 2,
        Quantization::Binary => 3,
    }
}

fn quantization_of(code: u8) -> io::Result<Quantization> {
    [
        Quantization::None,
        Quantization::Sq8,
        Quantization::Pq,
        Quantization::Binary,
    ]
    .into_iter()
    .find(|&q| quantization_code(q) == code)
    .ok_or_else(|| bad("anjaani quantization"))
}

/// Schema ka recall target file wale roop mein.
pub(crate) fn recall_code(vc: &VectorColDef) -> u8 {
    vc.hnsw.and_then(|h| h.recall).unwrap_or(0)
}

impl Meta {
    const LEN: u64 = 98;

    // Is index ki file ka version.
    fn version(&self) -> u8 {
        if self.kind == Kind::Disk {
            FORMAT_V5
        } else if self.kind == Kind::Ivf {
            FORMAT_V4
        } else if self.partition.is_some() {
            FORMAT_V3
        } else if self.quantization.is_none() {
            FORMAT_V1
        } else {
            FORMAT_V2
        }
    }

    fn write(&self, w: &mut Writer) -> io::Result<()> {
        w.begin(tag::META, Self::LEN)?;
        w.u32(self.index_id)?;
        w.u32(self.dim)?;
        w.u8(self.metric)?;
        w.u32(self.m)?;
        w.u32(self.ef_construction)?;
        w.u64(self.seed)?;
        w.u64(self.epoch)?;
        w.u64(self.last_applied_ts)?;
        w.u64(self.nodes)?;
        w.u32(self.entry.0)?;
        w.u32(self.entry.1)?;
        w.u64(self.rng_state)?;
        w.u64(self.next_node)?;
        w.u8(self.recall)?;
        w.u64(self.tuned_ef)?;
        w.u64(self.tuned_rows)?;
        w.u8(quantization_code(self.quantization))?;
        w.u8(u8::from(self.coded))?;
        // 0 = partition nahi (purani files mein yahan zero hi hain), warna column + 1.
        w.u32(self.partition.map_or(0, |c| c + 1))?;
        w.u8(self.kind as u8)?;
        w.u8(0)?; // aage ke liye khaali jagah
        w.end()
    }

    fn read(r: &mut Reader) -> io::Result<Self> {
        if r.begin(tag::META)? != Self::LEN {
            return Err(bad("meta ki lambai galat"));
        }
        let meta = Self {
            index_id: r.u32()?,
            dim: r.u32()?,
            metric: r.u8()?,
            m: r.u32()?,
            ef_construction: r.u32()?,
            seed: r.u64()?,
            epoch: r.u64()?,
            last_applied_ts: r.u64()?,
            nodes: r.u64()?,
            entry: (r.u32()?, r.u32()?),
            rng_state: r.u64()?,
            next_node: r.u64()?,
            recall: r.u8()?,
            tuned_ef: r.u64()?,
            tuned_rows: r.u64()?,
            quantization: quantization_of(r.u8()?)?,
            coded: r.u8()? != 0,
            partition: r.u32()?.checked_sub(1),
            kind: match r.u8()? {
                0 => Kind::Hnsw,
                1 => Kind::Ivf,
                2 => Kind::Disk,
                _ => return Err(bad("anjaani index ki kism")),
            },
        };
        r.u8()?; // khaali jagah
        r.end()?;
        Ok(meta)
    }
}

/// Section-wise likhne wala. Pehle `.tmp` mein, [`Writer::finish`] par fsync; asli naam [`publish`] deta hai.
pub(crate) struct Writer {
    out: BufWriter<File>,
    crc: crc32fast::Hasher,
    left: u64, // chalte section mein itne bytes aur aane hain
}

impl Writer {
    /// `tmp` file banao aur header + META likho.
    pub(crate) fn create(tmp: &Path, meta: &Meta) -> io::Result<Self> {
        let mut w = Self {
            // Purani bachi tmp file ho to khaali ho jaati hai.
            out: BufWriter::with_capacity(IO_BUFFER, File::create(tmp)?),
            crc: crc32fast::Hasher::new(),
            left: 0,
        };
        w.out.write_all(MAGIC)?;
        w.out.write_all(&[meta.version()])?;
        meta.write(&mut w)?;
        Ok(w)
    }

    pub(crate) fn begin(&mut self, tag: u8, len: u64) -> io::Result<()> {
        self.crc = crc32fast::Hasher::new();
        self.left = 9 + len;
        self.put(&[tag])?;
        self.put(&len.to_le_bytes())
    }

    pub(crate) fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Batayi hui lambai se zyada likhna hamara bug hai: aisi file kabhi publish na ho.
        self.left = self
            .left
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| bad("section lambai se zyada"))?;
        self.crc.update(bytes);
        self.out.write_all(bytes)
    }

    pub(crate) fn u8(&mut self, x: u8) -> io::Result<()> {
        self.put(&[x])
    }
    pub(crate) fn u32(&mut self, x: u32) -> io::Result<()> {
        self.put(&x.to_le_bytes())
    }
    pub(crate) fn u64(&mut self, x: u64) -> io::Result<()> {
        self.put(&x.to_le_bytes())
    }

    pub(crate) fn end(&mut self) -> io::Result<()> {
        if self.left != 0 {
            return Err(bad("section lambai se chhota"));
        }
        let crc = self.crc.clone().finalize();
        self.out.write_all(&crc.to_le_bytes())
    }

    /// END section, phir data disk par pakka (fsync).
    pub(crate) fn finish(mut self) -> io::Result<()> {
        self.begin(tag::END, 0)?;
        self.end()?;
        self.out.flush()?;
        self.out.get_ref().sync_all()
    }
}

/// `tmp` ko ek hi kadam mein asli naam do, aur naam bhi disk par pakka karo.
pub(crate) fn publish(tmp: &Path, path: &Path) -> io::Result<()> {
    std::fs::rename(tmp, path)?;
    sync_dir(path.parent().unwrap_or_else(|| Path::new("")))
}

/// Section-wise padhne wala. [`Reader::end`] safal hone se pehle us section ke data par bharosa mat karo.
pub(crate) struct Reader {
    input: BufReader<File>,
    crc: crc32fast::Hasher,
    left: u64,      // chalte section mein itne bytes baaki
    file_left: u64, // file mein itne bytes baaki
}

impl Reader {
    /// File kholo, header aur META jaancho.
    pub(crate) fn open(path: &Path) -> io::Result<(Self, Meta)> {
        let file = File::open(path)?;
        let file_left = file.metadata()?.len();
        let mut r = Self {
            input: BufReader::with_capacity(IO_BUFFER, file),
            crc: crc32fast::Hasher::new(),
            left: 0,
            file_left,
        };
        let mut head = [0u8; 9];
        r.raw(&mut head)?;
        if &head[..8] != MAGIC {
            return Err(bad("magic galat"));
        }
        if !(FORMAT_V1..=FORMAT_V5).contains(&head[8]) {
            return Err(bad(format!("anjaana format version {}", head[8])));
        }
        let meta = Meta::read(&mut r)?;
        if head[8] != meta.version() {
            return Err(bad("format version aur index ki settings mel nahi khaate"));
        }
        Ok((r, meta))
    }

    fn raw(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.file_left = self
            .file_left
            .checked_sub(buf.len() as u64)
            .ok_or_else(|| bad("file adhoori hai"))?;
        self.input.read_exact(buf)
    }

    /// Agla section; `tag` wala hi hona chahiye. Lautata hai payload ki lambai (file se badi kabhi nahi, isliye itni
    /// memory maangna surakshit hai).
    pub(crate) fn begin(&mut self, tag: u8) -> io::Result<u64> {
        let mut head = [0u8; 9];
        self.raw(&mut head)?;
        let len = head[1..]
            .iter()
            .rev()
            .fold(0u64, |n, &b| (n << 8) | u64::from(b));
        if head[0] != tag || len > self.file_left {
            return Err(bad(format!("section {tag} ka header galat")));
        }
        self.crc = crc32fast::Hasher::new();
        self.crc.update(&head);
        self.left = len;
        Ok(len)
    }

    pub(crate) fn take(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.left = self
            .left
            .checked_sub(buf.len() as u64)
            .ok_or_else(|| bad("section chhota hai"))?;
        self.raw(buf)?;
        self.crc.update(buf);
        Ok(())
    }

    pub(crate) fn u8(&mut self) -> io::Result<u8> {
        let mut b = [0; 1];
        self.take(&mut b)?;
        Ok(b[0])
    }
    pub(crate) fn u32(&mut self) -> io::Result<u32> {
        let mut b = [0; 4];
        self.take(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    pub(crate) fn u64(&mut self) -> io::Result<u64> {
        let mut b = [0; 8];
        self.take(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    /// Length-prefixed bytes (u32 lambai pehle). Lambai section se badi ho to memory maange bina error.
    pub(crate) fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let len = self.u32()?;
        if u64::from(len) > self.left {
            return Err(bad("key ki lambai galat"));
        }
        let mut out = vec![0; len as usize];
        self.take(&mut out)?;
        Ok(out)
    }

    /// Section khatam: poora padha gaya ho aur crc mile.
    pub(crate) fn end(&mut self) -> io::Result<()> {
        if self.left != 0 {
            return Err(bad("section mein faaltu bytes"));
        }
        let want = self.crc.clone().finalize();
        let mut b = [0; 4];
        self.raw(&mut b)?;
        if u32::from_le_bytes(b) != want {
            return Err(bad("crc nahi mila"));
        }
        Ok(())
    }

    /// END section aur uske baad kuch nahi.
    pub(crate) fn finish(mut self) -> io::Result<()> {
        self.begin(tag::END)?;
        self.end()?;
        if self.file_left != 0 {
            return Err(bad("file ke ant mein faaltu bytes"));
        }
        Ok(())
    }
}
