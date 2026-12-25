//! SSTable writer: MemTable ke sorted data ko disk par ek immutable file mein likhta hai.
//!
//! SSTable = Sorted String Table. File ek baar likhi jaati hai aur kabhi badli nahi jaati
//! (immutable), isliye isko padhna aasaan aur surakshit hai. Padhne wala hissa `SsTable`
//! (sstable_reader.rs) mein hai.
//!
//! # File layout (v2)
//!
//! ```text
//! [ Data block 0 ][ Data block 1 ] ... [ Data block N ]
//! [ Index block ]
//! [ Bloom filter block ]
//! [ Footer (36 bytes) ]
//! ```
//!
//! - **Data block** (~4 KB): `entries | crc32 (4B)`. Entry: `key_len (4B) | key | tag (1B) | val_len (4B) | val`.
//!   `tag` 1 = Put, 2 = Delete (tombstone; `val_len` 0). crc sirf `entries` par.
//! - **Index block**: `count (4B)`, phir har block ke liye `key_len (4B) | first_key | offset (8B) | len (4B)`,
//!   phir `last_key_len (4B) | last_key`, phir `crc32 (4B)`. `len` mein block ka crc bhi shaamil hai.
//! - **Bloom block**: `k (1B) | bits`, phir `crc32 (4B)` (dekho bloom.rs).
//! - **Footer**: `index_offset (8B) | bloom_offset (8B) | entries (8B) | footer_crc (4B) | magic (8B)`.
//!   `footer_crc` pehle 24 bytes par. Reader sabse pehle yahi padhta hai, isliye iski jagah fixed hai.
//!
//! # v3 (Day 51): properties block
//! File mein tombstone ya TTL entry ho tabhi: bloom ke baad `version (1B) | tombstones | expiring | min_expire |
//! max_expire` (har ek 8B) `| crc32`, aur footer 44 bytes ka: `index_offset | bloom_offset | entries | props_offset |
//! footer_crc (pehle 32 bytes) | magic "WISEDBS3"`. Aisi entries na hon to file byte-ba-byte v2 hi rehti hai.
//!
//! Saare numbers little-endian. Har hissa apne crc se bandha hai, isliye disk ki kharabi
//! (bit rot, adhoori likhai) padhte waqt pakdi jaati hai, chupchaap galat data nahi milta.
//!
//! KYON blocks aur index: key dhoondhne ke liye poori file nahi padhni padti. Index (chhota, RAM mein)
//! par binary search se pata chalta hai ki kaun sa ek block padhna hai.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use bytes::Bytes;

use crate::bloom::{key_hash, Bloom};
use crate::error::{Result, StorageError};
use crate::filter::{CompactionFilter, EntryClass};
use crate::fsutil::sync_dir;
use crate::memtable::{Entry, MemTable};

/// Data block ka default target size. Block iske barabar ya bada hote hi band ho jaata hai.
pub const BLOCK_SIZE: usize = 4096;
/// Bloom filter ke liye default bits per key (~1% false positive).
pub const DEFAULT_BLOOM_BITS_PER_KEY: usize = 10;
/// Footer ke aakhri 8 bytes: ASCII "WISEDBS2" (v2 format). Galat file kholne par turant pakad mein aata hai.
pub const MAGIC: u64 = u64::from_le_bytes(*b"WISEDBS2");
/// Footer ki length: index_offset (8) + bloom_offset (8) + entries (8) + crc (4) + magic (8).
pub const FOOTER_LEN: usize = 36;
/// v3 footer ke aakhri 8 bytes: ASCII "WISEDBS3" (properties block wali file, Day 51).
pub const MAGIC_V3: u64 = u64::from_le_bytes(*b"WISEDBS3");
/// v3 footer ki length: v2 + props_offset (8).
pub const FOOTER_V3_LEN: usize = 44;
/// Properties block ka apna format version.
pub(crate) const PROPS_VERSION: u8 = 1;
/// Properties block ka payload (crc ke bina): version + 4 `u64`.
pub(crate) const PROPS_LEN: usize = 33;
/// Har block/index/bloom ke aakhir mein crc32 ke bytes.
pub const CRC_LEN: usize = 4;

// Entry ke tag bytes. Disk format ka hissa hain, kabhi badalna mat.
pub(crate) const TAG_PUT: u8 = 1;
pub(crate) const TAG_DELETE: u8 = 2;

/// Ek data block ka index mein record: kaun si key se shuru, file mein kahan, kitna bada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockMeta {
    /// Block ki sabse chhoti (pehli) key.
    pub first_key: Bytes,
    /// File mein block ki shuruaat (byte offset).
    pub offset: u64,
    /// Block ki length bytes mein, aakhir ke crc samet.
    pub len: u32,
}

/// Likhi gayi SSTable ke baare mein jaankari.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsTableInfo {
    /// Kul entries (tombstone milakar).
    pub entries: u64,
    /// Data blocks ki ginti.
    pub blocks: usize,
    /// Poori file ka size bytes mein.
    pub file_size: u64,
}

/// SSTable ki properties (Day 51): tombstone / TTL compaction ka faisla inse, file padhe bina.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TableProperties {
    /// Delete markers (storage ya MVCC tombstone).
    pub tombstones: u64,
    /// TTL wali entries.
    pub expiring: u64,
    /// TTL entries mein sabse pehla `expire_at` (koi na ho to 0).
    pub min_expire_at: u64,
    /// TTL entries mein sabse aakhri `expire_at` (koi na ho to 0).
    pub max_expire_at: u64,
}

impl TableProperties {
    // Ek entry ko ginti mein jodo.
    fn add(&mut self, class: EntryClass) {
        self.tombstones += u64::from(class.tombstone);
        if class.expire_at != 0 {
            // Pehli TTL entry min tay karti hai.
            self.min_expire_at = if self.expiring == 0 {
                class.expire_at
            } else {
                self.min_expire_at.min(class.expire_at)
            };
            self.max_expire_at = self.max_expire_at.max(class.expire_at);
            self.expiring += 1;
        }
    }

    /// `horizon` tak kitni TTL entries expire ho chuki hongi (andaaza: min..max ke beech barabar phaili maan kar).
    pub fn expired_estimate(&self, horizon: u64) -> u64 {
        if self.expiring == 0 || horizon < self.min_expire_at {
            return 0;
        }
        if horizon >= self.max_expire_at {
            return self.expiring;
        }
        // Yahan min <= horizon < max, to hara (denominator) kabhi 0 nahi.
        let done = u128::from(horizon - self.min_expire_at);
        let span = u128::from(self.max_expire_at - self.min_expire_at);
        (u128::from(self.expiring) * done / span) as u64
    }

    // Disk ka roop (crc alag lagta hai).
    fn encode(&self) -> Vec<u8> {
        let mut out = vec![PROPS_VERSION];
        for n in [
            self.tombstones,
            self.expiring,
            self.min_expire_at,
            self.max_expire_at,
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out
    }
}

/// Writer ke settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SsTableOptions {
    /// Data block ka target size bytes mein. Bada block = kam index, par har lookup mein zyada padhna.
    pub block_size: usize,
    /// Bloom filter ke bits per key. `0` = filter band.
    pub bloom_bits_per_key: usize,
}

impl Default for SsTableOptions {
    fn default() -> Self {
        Self {
            block_size: BLOCK_SIZE,
            bloom_bits_per_key: DEFAULT_BLOOM_BITS_PER_KEY,
        }
    }
}

// Galat input ke liye error (jaise keys sorted nahi hain). Ye disk ki kharabi nahi, caller ki galti hai.
fn invalid_input(msg: &str) -> StorageError {
    StorageError::Io(io::Error::new(io::ErrorKind::InvalidInput, msg.to_string()))
}

// `usize` ko `u32` mein badlo, 4 GiB se bada ho to saaf error.
fn to_u32(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| invalid_input("length u32 mein nahi samaati"))
}

// Bytes ke aakhir mein unka crc32 jodta hai.
fn push_crc(buf: &mut Vec<u8>) {
    let crc = crc32fast::hash(buf);
    buf.extend_from_slice(&crc.to_le_bytes());
}

/// SSTable file ko banane wala builder. Keys **sorted aur unique** order mein `add` karni hoti hain.
#[derive(Debug)]
pub struct SsTableBuilder {
    // Settings.
    options: SsTableOptions,
    // Ab tak poore ho chuke data blocks ke bytes, ek ke baad ek.
    blocks: Vec<u8>,
    // Har poore block ka record (index block isi se banega).
    index: Vec<BlockMeta>,
    // Abhi bhar raha block (crc abhi nahi laga).
    cur: Vec<u8>,
    // Abhi wale block ki pehli key (block band hote waqt index mein jaayegi).
    cur_first_key: Option<Bytes>,
    // Sabse recent key: sorted-ness check ke liye, aur index mein `last_key` ke liye.
    last_key: Option<Vec<u8>>,
    // Har key ka hash (bloom ke liye). Bloom band ho to khaali rehta hai.
    hashes: Vec<u64>,
    // Ab tak kitni entries aayi.
    entries: u64,
    // Tombstone / TTL ki ginti (Day 51).
    properties: TableProperties,
}

impl Default for SsTableBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl SsTableBuilder {
    /// Default settings ke saath naya khaali builder.
    pub fn new() -> Self {
        Self::with_options(SsTableOptions::default())
    }

    /// Apni settings ke saath naya khaali builder.
    pub fn with_options(options: SsTableOptions) -> Self {
        Self {
            options,
            blocks: Vec::new(),
            index: Vec::new(),
            cur: Vec::new(),
            cur_first_key: None,
            last_key: None,
            hashes: Vec::new(),
            entries: 0,
            properties: TableProperties::default(),
        }
    }

    /// Ab tak jama data ka andaaza (bytes): compaction ise dekhkar output file ko ~target size par todta hai.
    pub fn estimated_size(&self) -> usize {
        self.blocks.len() + self.cur.len()
    }

    /// Ab tak kitni entries judi hain.
    pub fn entry_count(&self) -> u64 {
        self.entries
    }

    /// Ek entry jodta hai. `key` pichhli key se **strictly badi** honi chahiye, warna error.
    ///
    /// Sorted order isliye zaroori hai ki index ka binary search tabhi chalta hai.
    pub fn add(&mut self, key: &[u8], entry: &Entry) -> Result<()> {
        self.add_classified(key, entry, EntryClass::of(entry))
    }

    // `add`, par entry ki kism upar ki layer (compaction filter) batati hai.
    pub(crate) fn add_classified(
        &mut self,
        key: &[u8],
        entry: &Entry,
        class: EntryClass,
    ) -> Result<()> {
        // Pichhli key se badi honi chahiye (barabar bhi galat: ek key ki ek hi entry).
        if let Some(last) = &self.last_key {
            if key <= last.as_slice() {
                return Err(invalid_input(
                    "keys strictly increasing order mein nahi hain",
                ));
            }
        }
        // Tag aur value: Delete mein value khaali hoti hai.
        let (tag, value): (u8, &[u8]) = match entry {
            Entry::Put(value) => (TAG_PUT, value.as_ref()),
            Entry::Delete => (TAG_DELETE, &[]),
        };
        // Lengths pehle check karo, taaki error aaye to builder aadhi-adhoori halat mein na rahe.
        let key_len = to_u32(key.len())?;
        let value_len = to_u32(value.len())?;
        // Naye block ki pehli entry: uski key index ke liye yaad rakho.
        if self.cur.is_empty() {
            self.cur_first_key = Some(Bytes::copy_from_slice(key));
        }
        // Entry encode karo: key_len | key | tag | val_len | val.
        self.cur.extend_from_slice(&key_len.to_le_bytes());
        self.cur.extend_from_slice(key);
        self.cur.push(tag);
        self.cur.extend_from_slice(&value_len.to_le_bytes());
        self.cur.extend_from_slice(value);
        // Bloom band na ho to key ka hash yaad rakho.
        if self.options.bloom_bits_per_key > 0 {
            self.hashes.push(key_hash(key));
        }
        // last_key ko usi buffer mein update karo (har baar naya Vec banane se bachne ke liye).
        match &mut self.last_key {
            Some(last) => {
                last.clear();
                last.extend_from_slice(key);
            }
            None => self.last_key = Some(key.to_vec()),
        }
        self.entries += 1;
        self.properties.add(class);
        // Block bhar gaya to band karo. Entry kabhi do blocks mein nahi bantti.
        if self.cur.len() >= self.options.block_size {
            self.finish_block()?;
        }
        Ok(())
    }

    // Abhi wale block ko crc ke saath band karke `blocks` mein jodo aur index mein uska record likho.
    fn finish_block(&mut self) -> Result<()> {
        // Khaali block ka koi index entry nahi banta.
        let Some(first_key) = self.cur_first_key.take() else {
            return Ok(());
        };
        // Block ke aakhir mein crc.
        push_crc(&mut self.cur);
        self.index.push(BlockMeta {
            first_key,
            // Block wahan shuru hoga jahan tak `blocks` abhi pahunchi hai.
            offset: self.blocks.len() as u64,
            len: to_u32(self.cur.len())?,
        });
        self.blocks.extend_from_slice(&self.cur);
        self.cur.clear();
        Ok(())
    }

    /// Aakhri block, index, bloom aur footer jodkar file `path` par likhta hai.
    ///
    /// File pehle `path.tmp` mein likhi jaati hai, `sync_all` hota hai, phir rename. Isse crash par
    /// adhoori file kabhi asli naam par nahi dikhti.
    pub fn finish(mut self, path: &Path) -> Result<SsTableInfo> {
        // Bacha hua aakhri block band karo.
        self.finish_block()?;

        // Index block: count, har block ka record, last_key, crc.
        let mut index_bytes = Vec::new();
        index_bytes.extend_from_slice(&to_u32(self.index.len())?.to_le_bytes());
        for meta in &self.index {
            index_bytes.extend_from_slice(&to_u32(meta.first_key.len())?.to_le_bytes());
            index_bytes.extend_from_slice(&meta.first_key);
            index_bytes.extend_from_slice(&meta.offset.to_le_bytes());
            index_bytes.extend_from_slice(&meta.len.to_le_bytes());
        }
        // Khaali table mein last_key nahi hoti: length 0.
        let last_key = self.last_key.as_deref().unwrap_or(&[]);
        index_bytes.extend_from_slice(&to_u32(last_key.len())?.to_le_bytes());
        index_bytes.extend_from_slice(last_key);
        push_crc(&mut index_bytes);

        // Bloom block: filter, crc.
        let mut bloom_bytes = Bloom::build(&self.hashes, self.options.bloom_bits_per_key).encode();
        push_crc(&mut bloom_bytes);

        // Offsets: index data blocks ke turant baad, bloom index ke turant baad.
        let index_offset = self.blocks.len() as u64;
        let bloom_offset = index_offset + index_bytes.len() as u64;
        // Properties sirf tab jab kuch batane ko ho (warna file v2 hi rehti hai).
        let props = self.properties;
        let v3 = props.tombstones > 0 || props.expiring > 0;
        let mut props_bytes = Vec::new();
        if v3 {
            props_bytes = props.encode();
            push_crc(&mut props_bytes);
        }

        // Footer: offsets | entries | (v3: props_offset) | crc | magic.
        let mut footer = Vec::with_capacity(FOOTER_V3_LEN);
        footer.extend_from_slice(&index_offset.to_le_bytes());
        footer.extend_from_slice(&bloom_offset.to_le_bytes());
        footer.extend_from_slice(&self.entries.to_le_bytes());
        if v3 {
            let props_offset = bloom_offset + bloom_bytes.len() as u64;
            footer.extend_from_slice(&props_offset.to_le_bytes());
        }
        push_crc(&mut footer);
        footer.extend_from_slice(&if v3 { MAGIC_V3 } else { MAGIC }.to_le_bytes());

        // tmp file mein likho, disk par pakka karo, phir asli naam par rename karo.
        let tmp = tmp_path(path);
        let write_result = (|| -> Result<()> {
            let mut file = File::create(&tmp)?;
            file.write_all(&self.blocks)?;
            file.write_all(&index_bytes)?;
            file.write_all(&bloom_bytes)?;
            file.write_all(&props_bytes)?;
            file.write_all(&footer)?;
            // sync_all: data sach mein disk par, rename se pehle.
            file.sync_all()?;
            Ok(())
        })();
        // Likhna fail hua to adhoori tmp file saaf karo (best effort) aur error lautao.
        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        // Rename: ek hi kadam mein file asli naam par aa jaati hai. (File handle upar band ho chuka hai.)
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        // Directory sync: rename ka record bhi disk par pakka ho (unix par; Windows par kuch nahi).
        sync_dir(path.parent().unwrap_or_else(|| Path::new("")))?;

        Ok(SsTableInfo {
            entries: self.entries,
            blocks: self.index.len(),
            file_size: bloom_offset + (bloom_bytes.len() + props_bytes.len() + footer.len()) as u64,
        })
    }
}

// `path` ke aage ".tmp" jodkar asthaayi file ka naam.
pub(crate) fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Poori MemTable (tombstones samet) ko SSTable file mein likhta hai.
///
/// Tombstones **jaanbujh kar** likhe jaate hain: neeche ki purani SSTable mein wahi key ho sakti hai,
/// aur use dabane ke liye tombstone chahiye.
pub fn write_memtable(memtable: &MemTable, path: &Path) -> Result<SsTableInfo> {
    write_memtable_with(memtable, path, SsTableOptions::default())
}

/// `write_memtable`, apni settings ke saath.
pub fn write_memtable_with(
    memtable: &MemTable,
    path: &Path,
    options: SsTableOptions,
) -> Result<SsTableInfo> {
    write_memtable_classified(memtable, path, options, None)
}

// `write_memtable_with`, properties ke liye upar ki layer se entry ki kism poochkar.
pub(crate) fn write_memtable_classified(
    memtable: &MemTable,
    path: &Path,
    options: SsTableOptions,
    filter: Option<&dyn CompactionFilter>,
) -> Result<SsTableInfo> {
    let mut builder = SsTableBuilder::with_options(options);
    // `MemTable::iter` sorted order mein deta hai, jo builder ko chahiye.
    for (key, entry) in memtable.iter() {
        let class = filter.map_or_else(|| EntryClass::of(&entry), |f| f.classify(&key, &entry));
        builder.add_classified(&key, &entry, class)?;
    }
    builder.finish(path)
}
