//! SSTable writer: MemTable ke sorted data ko disk par ek immutable file mein likhta hai.
//!
//! SSTable = Sorted String Table. File ek baar likhi jaati hai aur kabhi badli nahi jaati
//! (immutable), isliye isko padhna aasaan aur surakshit hai.
//!
//! # File layout
//!
//! ```text
//! [ Data block 0 ][ Data block 1 ] ... [ Data block N ]
//! [ Index block ]
//! [ Bloom filter block ]          <- Day 4 mein khaali, Day 5 mein bharega
//! [ Footer: index_offset (8B) | bloom_offset (8B) | magic (8B) ]
//! ```
//!
//! - **Data block** (~4 KB): entries ek ke baad ek: `key_len (4B) | key | tag (1B) | val_len (4B) | val`.
//!   `tag` 1 = Put, 2 = Delete (tombstone; `val_len` 0 hota hai).
//! - **Index block**: `count (4B)`, phir har block ke liye `key_len (4B) | first_key | offset (8B) | len (4B)`.
//! - **Footer** (24 bytes, file ke bilkul aakhir mein): reader sabse pehle yahi padhta hai,
//!   isliye iski jagah fixed hai. Saare numbers little-endian.
//!
//! KYON blocks aur index: key dhoondhne ke liye poori file nahi padhni padti. Index (chhota, RAM mein)
//! par binary search se pata chalta hai ki kaun sa ek block padhna hai.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use bytes::Bytes;

use crate::error::{Result, StorageError};
use crate::memtable::{Entry, MemTable};

/// Data block ka target size. Block iske barabar ya bada hote hi band ho jaata hai.
pub const BLOCK_SIZE: usize = 4096;
/// Footer ke aakhri 8 bytes: ASCII "WISEDBST". Galat file kholne par turant pakad mein aa jaata hai.
pub const MAGIC: u64 = 0x5749_5345_4442_5354;
/// Footer ki length: index_offset (8) + bloom_offset (8) + magic (8).
pub const FOOTER_LEN: usize = 24;

// Entry ke tag bytes. Disk format ka hissa hain, kabhi badalna mat.
const TAG_PUT: u8 = 1;
const TAG_DELETE: u8 = 2;

/// Ek data block ka index mein record: kaun si key se shuru, file mein kahan, kitna bada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockMeta {
    /// Block ki sabse chhoti (pehli) key.
    pub first_key: Bytes,
    /// File mein block ki shuruaat (byte offset).
    pub offset: u64,
    /// Block ki length bytes mein.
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

// Galat input ke liye error (jaise keys sorted nahi hain). Ye disk ki kharabi nahi, caller ki galti hai.
fn invalid_input(msg: &str) -> StorageError {
    StorageError::Io(io::Error::new(io::ErrorKind::InvalidInput, msg.to_string()))
}

// `usize` ko `u32` mein badlo, 4 GiB se bada ho to saaf error.
fn to_u32(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| invalid_input("length u32 mein nahi samaati"))
}

/// SSTable file ko banane wala builder. Keys **sorted aur unique** order mein `add` karni hoti hain.
#[derive(Debug, Default)]
pub struct SsTableBuilder {
    // Ab tak poore ho chuke data blocks ke bytes, ek ke baad ek.
    blocks: Vec<u8>,
    // Har poore block ka record (index block isi se banega).
    index: Vec<BlockMeta>,
    // Abhi bhar raha block.
    cur: Vec<u8>,
    // Abhi wale block ki pehli key (block band hote waqt index mein jaayegi).
    cur_first_key: Option<Bytes>,
    // Sabse recent key, taaki sorted-ness check ho sake.
    last_key: Option<Vec<u8>>,
    // Ab tak kitni entries aayi.
    entries: u64,
}

impl SsTableBuilder {
    /// Naya khaali builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ek entry jodta hai. `key` pichhli key se **strictly badi** honi chahiye, warna error.
    ///
    /// Sorted order isliye zaroori hai ki index ka binary search tabhi chalta hai.
    pub fn add(&mut self, key: &[u8], entry: &Entry) -> Result<()> {
        // Pichhli key se badi honi chahiye (barabar bhi galat: ek key ki ek hi entry).
        if let Some(last) = &self.last_key {
            if key <= last.as_slice() {
                return Err(invalid_input(
                    "keys strictly increasing order mein nahi hain",
                ));
            }
        }
        // Naye block ki pehli entry: uski key index ke liye yaad rakho.
        if self.cur.is_empty() {
            self.cur_first_key = Some(Bytes::copy_from_slice(key));
        }
        // Tag aur value: Delete mein value khaali hoti hai.
        let (tag, value): (u8, &[u8]) = match entry {
            Entry::Put(value) => (TAG_PUT, value.as_ref()),
            Entry::Delete => (TAG_DELETE, &[]),
        };
        // Entry encode karo: key_len | key | tag | val_len | val.
        self.cur
            .extend_from_slice(&to_u32(key.len())?.to_le_bytes());
        self.cur.extend_from_slice(key);
        self.cur.push(tag);
        self.cur
            .extend_from_slice(&to_u32(value.len())?.to_le_bytes());
        self.cur.extend_from_slice(value);
        // last_key ko usi buffer mein update karo (har baar naya Vec banane se bachne ke liye).
        match &mut self.last_key {
            Some(last) => {
                last.clear();
                last.extend_from_slice(key);
            }
            None => self.last_key = Some(key.to_vec()),
        }
        self.entries += 1;
        // Block bhar gaya to band karo. Entry kabhi do blocks mein nahi bantati.
        if self.cur.len() >= BLOCK_SIZE {
            self.finish_block()?;
        }
        Ok(())
    }

    // Abhi wale block ko band karke `blocks` mein jodo aur index mein uska record likho.
    fn finish_block(&mut self) -> Result<()> {
        // Khaali block ka koi index entry nahi banta.
        let Some(first_key) = self.cur_first_key.take() else {
            return Ok(());
        };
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

    /// Aakhri block, index, (khaali) bloom block aur footer jodkar file `path` par likhta hai.
    ///
    /// File pehle `path.tmp` mein likhi jaati hai, `sync_all` hota hai, phir rename. Isse crash par
    /// adhoori file kabhi asli naam par nahi dikhti.
    pub fn finish(mut self, path: &Path) -> Result<SsTableInfo> {
        // Bacha hua aakhri block band karo.
        self.finish_block()?;

        // Index block banao: count, phir har block ka record.
        let mut index_bytes = Vec::new();
        index_bytes.extend_from_slice(&to_u32(self.index.len())?.to_le_bytes());
        for meta in &self.index {
            index_bytes.extend_from_slice(&to_u32(meta.first_key.len())?.to_le_bytes());
            index_bytes.extend_from_slice(&meta.first_key);
            index_bytes.extend_from_slice(&meta.offset.to_le_bytes());
            index_bytes.extend_from_slice(&meta.len.to_le_bytes());
        }

        // Offsets: index data blocks ke turant baad, bloom index ke turant baad (abhi khaali).
        let index_offset = self.blocks.len() as u64;
        let bloom_offset = index_offset + index_bytes.len() as u64;

        // Footer: index_offset | bloom_offset | magic.
        let mut footer = Vec::with_capacity(FOOTER_LEN);
        footer.extend_from_slice(&index_offset.to_le_bytes());
        footer.extend_from_slice(&bloom_offset.to_le_bytes());
        footer.extend_from_slice(&MAGIC.to_le_bytes());

        // tmp file mein likho, disk par pakka karo, phir asli naam par rename karo.
        let tmp = tmp_path(path);
        let write_result = (|| -> Result<()> {
            let mut file = File::create(&tmp)?;
            file.write_all(&self.blocks)?;
            file.write_all(&index_bytes)?;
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

        Ok(SsTableInfo {
            entries: self.entries,
            blocks: self.index.len(),
            file_size: index_offset + index_bytes.len() as u64 + FOOTER_LEN as u64,
        })
    }
}

// `path` ke aage ".tmp" jodkar asthaayi file ka naam.
fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Poori MemTable (tombstones samet) ko SSTable file mein likhta hai.
///
/// Tombstones **jaanbujh kar** likhe jaate hain: neeche ki purani SSTable mein wahi key ho sakti hai,
/// aur use dabane ke liye tombstone chahiye.
pub fn write_memtable(memtable: &MemTable, path: &Path) -> Result<SsTableInfo> {
    let mut builder = SsTableBuilder::new();
    // `MemTable::iter` sorted order mein deta hai, jo builder ko chahiye.
    for (key, entry) in memtable.iter() {
        builder.add(&key, &entry)?;
    }
    builder.finish(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use tempfile::tempdir;

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    fn le_u32(b: &[u8]) -> u32 {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    fn le_u64(b: &[u8]) -> u64 {
        let mut a = [0u8; 8];
        a.copy_from_slice(&b[..8]);
        u64::from_le_bytes(a)
    }

    // Test ke liye ek chhota decoder: file padhke footer, index aur sab entries wapas nikalta hai.
    // (Asli reader Day 5 mein aayega; ye sirf format sahi hone ki jaanch hai.)
    struct Parsed {
        entries: Vec<(Vec<u8>, Entry)>,
        index: Vec<BlockMeta>,
        index_offset: u64,
        bloom_offset: u64,
        file_len: u64,
    }

    fn parse(path: &Path) -> Parsed {
        let data = fs::read(path).unwrap();
        // Footer: aakhri 24 bytes.
        let footer = &data[data.len() - FOOTER_LEN..];
        let index_offset = le_u64(&footer[0..8]);
        let bloom_offset = le_u64(&footer[8..16]);
        assert_eq!(le_u64(&footer[16..24]), MAGIC, "magic galat");
        // Index block: index_offset..bloom_offset.
        let idx = &data[index_offset as usize..bloom_offset as usize];
        let count = le_u32(&idx[0..4]) as usize;
        let mut pos = 4;
        let mut index = Vec::new();
        for _ in 0..count {
            let klen = le_u32(&idx[pos..]) as usize;
            pos += 4;
            let first_key = Bytes::copy_from_slice(&idx[pos..pos + klen]);
            pos += klen;
            let offset = le_u64(&idx[pos..]);
            pos += 8;
            let len = le_u32(&idx[pos..]);
            pos += 4;
            index.push(BlockMeta {
                first_key,
                offset,
                len,
            });
        }
        assert_eq!(pos, idx.len(), "index block mein faltu bytes");
        // Bloom block Day 4 mein khaali: bloom_offset footer ki shuruaat par hi hona chahiye.
        assert_eq!(bloom_offset as usize, data.len() - FOOTER_LEN);
        // Data blocks: contiguous hone chahiye aur index_offset par khatam.
        let mut expected_offset = 0u64;
        let mut entries = Vec::new();
        for meta in &index {
            assert_eq!(meta.offset, expected_offset, "blocks ke beech gap");
            let block = &data[meta.offset as usize..(meta.offset + meta.len as u64) as usize];
            let mut p = 0;
            let mut first = true;
            while p < block.len() {
                let klen = le_u32(&block[p..]) as usize;
                p += 4;
                let key = block[p..p + klen].to_vec();
                p += klen;
                let tag = block[p];
                p += 1;
                let vlen = le_u32(&block[p..]) as usize;
                p += 4;
                let val = &block[p..p + vlen];
                p += vlen;
                if first {
                    assert_eq!(meta.first_key.as_ref(), key.as_slice(), "first_key galat");
                    first = false;
                }
                let entry = match tag {
                    TAG_PUT => Entry::Put(Bytes::copy_from_slice(val)),
                    TAG_DELETE => {
                        assert_eq!(vlen, 0, "tombstone ki value khaali honi chahiye");
                        Entry::Delete
                    }
                    other => panic!("anjaan tag {other}"),
                };
                entries.push((key, entry));
            }
            assert_eq!(p, block.len(), "block ke andar entry adhoori");
            expected_offset += meta.len as u64;
        }
        assert_eq!(
            expected_offset, index_offset,
            "data blocks index_offset par khatam nahi hue"
        );
        Parsed {
            entries,
            index,
            index_offset,
            bloom_offset,
            file_len: data.len() as u64,
        }
    }

    // Test: 100k sorted keys, file size sensible, footer magic sahi, sab entries wapas milein.
    #[test]
    fn hundred_thousand_keys_roundtrip_with_sensible_size() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("big.sst");
        let mut builder = SsTableBuilder::new();
        let mut raw_bytes = 0usize;
        let mut expected = Vec::new();
        for i in 0..100_000u32 {
            let key = format!("key{i:08}");
            let value = format!("value-{i}");
            raw_bytes += key.len() + value.len();
            builder.add(key.as_bytes(), &Entry::Put(b(&value))).unwrap();
            expected.push((key.into_bytes(), Entry::Put(b(&value))));
        }
        let info = builder.finish(&path).unwrap();
        assert_eq!(info.entries, 100_000);
        assert_eq!(info.file_size, fs::metadata(&path).unwrap().len());

        let parsed = parse(&path);
        assert_eq!(parsed.entries, expected);
        assert_eq!(parsed.index.len(), info.blocks);
        // File size: data se badi (har entry ka 9 bytes overhead hai), par hadd se zyada nahi.
        let overhead = info.file_size as usize - raw_bytes;
        assert!(overhead >= 9 * 100_000, "overhead bahut kam: {overhead}");
        assert!(
            (info.file_size as usize) < raw_bytes * 2,
            "file {} bytes, data {raw_bytes} bytes: bahut bhaari",
            info.file_size
        );
        // Blocks ~4 KB ke hone chahiye: ek block BLOCK_SIZE se thoda hi bada (ek entry jitna).
        for meta in &parsed.index {
            assert!(
                meta.len as usize >= BLOCK_SIZE
                    || meta.offset + meta.len as u64 == parsed.index_offset
            );
            assert!(
                (meta.len as usize) < BLOCK_SIZE + 64,
                "block bahut bada: {}",
                meta.len
            );
        }
        // Index ki first_keys sorted aur unique.
        assert!(parsed
            .index
            .windows(2)
            .all(|w| w[0].first_key < w[1].first_key));
        assert_eq!(
            parsed.bloom_offset as usize,
            parsed.file_len as usize - FOOTER_LEN
        );
    }

    // Tombstone aur khaali key/value bhi sahi likhe jaayein.
    #[test]
    fn tombstones_and_empty_values_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("t.sst");
        let mut builder = SsTableBuilder::new();
        builder.add(b"a", &Entry::Put(b("1"))).unwrap();
        builder.add(b"b", &Entry::Delete).unwrap();
        builder.add(b"c", &Entry::Put(Bytes::new())).unwrap();
        builder.finish(&path).unwrap();
        assert_eq!(
            parse(&path).entries,
            vec![
                (b"a".to_vec(), Entry::Put(b("1"))),
                (b"b".to_vec(), Entry::Delete),
                (b"c".to_vec(), Entry::Put(Bytes::new())),
            ]
        );
    }

    // Unsorted ya duplicate key par error, aur builder phir bhi theek chale.
    #[test]
    fn out_of_order_and_duplicate_keys_are_rejected() {
        let mut builder = SsTableBuilder::new();
        builder.add(b"m", &Entry::Delete).unwrap();
        assert!(builder.add(b"a", &Entry::Delete).is_err());
        assert!(builder.add(b"m", &Entry::Delete).is_err());
        // Sahi key abhi bhi chalti hai.
        builder.add(b"z", &Entry::Delete).unwrap();
    }

    // Khaali builder: valid khaali file (0 blocks), footer phir bhi sahi.
    #[test]
    fn empty_table_is_valid() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("empty.sst");
        let info = SsTableBuilder::new().finish(&path).unwrap();
        assert_eq!(info.entries, 0);
        assert_eq!(info.blocks, 0);
        let parsed = parse(&path);
        assert!(parsed.entries.is_empty());
        // Index mein sirf count (4 bytes), footer 24.
        assert_eq!(parsed.file_len, 4 + FOOTER_LEN as u64);
    }

    // Block se badi ek entry apna alag block le leti hai aur do blocks mein nahi bantti.
    #[test]
    fn huge_entry_gets_its_own_block() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("huge.sst");
        let big = Bytes::from(vec![7u8; BLOCK_SIZE * 3]);
        let mut builder = SsTableBuilder::new();
        builder.add(b"a", &Entry::Put(b("small"))).unwrap();
        builder.add(b"b", &Entry::Put(big.clone())).unwrap();
        builder.add(b"c", &Entry::Put(b("small"))).unwrap();
        let info = builder.finish(&path).unwrap();
        let parsed = parse(&path);
        assert_eq!(parsed.entries[1], (b"b".to_vec(), Entry::Put(big)));
        assert_eq!(parsed.entries.len(), 3);
        assert!(info.blocks >= 2);
    }

    // finish ke baad .tmp file nahi bachni chahiye, aur purani file par rename chalna chahiye (Windows bhi).
    #[test]
    fn finish_leaves_no_tmp_file_and_replaces_existing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("x.sst");
        fs::write(&path, b"purani file").unwrap();
        let mut builder = SsTableBuilder::new();
        builder.add(b"k", &Entry::Put(b("v"))).unwrap();
        builder.finish(&path).unwrap();
        assert!(!tmp_path(&path).exists());
        assert_eq!(
            parse(&path).entries,
            vec![(b"k".to_vec(), Entry::Put(b("v")))]
        );
    }

    // MemTable flush: tombstones samet sab kuch sorted order mein likha jaaye.
    #[test]
    fn write_memtable_includes_tombstones() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("m.sst");
        let mt = MemTable::new();
        mt.put(b("c"), b("3"));
        mt.put(b("a"), b("1"));
        mt.delete(b("b"));
        let info = write_memtable(&mt, &path).unwrap();
        assert_eq!(info.entries, 3);
        assert_eq!(
            parse(&path).entries,
            vec![
                (b"a".to_vec(), Entry::Put(b("1"))),
                (b"b".to_vec(), Entry::Delete),
                (b"c".to_vec(), Entry::Put(b("3"))),
            ]
        );
    }

    proptest! {
        // Har case mein asli file banti hai, isliye cases kam.
        #![proptest_config(ProptestConfig::with_cases(24))]

        // Random sorted unique keys (put/delete mix) likho; decoder wahi wapas de.
        #[test]
        fn random_tables_roundtrip(
            items in proptest::collection::btree_map(
                proptest::collection::vec(any::<u8>(), 1..20),
                proptest::option::of(proptest::collection::vec(any::<u8>(), 0..300)),
                0..120,
            )
        ) {
            let dir = tempdir().unwrap();
            let path = dir.path().join("p.sst");
            let mut builder = SsTableBuilder::new();
            let mut expected = Vec::new();
            // BTreeMap pehle se sorted + unique deta hai, jo builder ko chahiye.
            for (key, value) in &items {
                let entry = match value {
                    Some(v) => Entry::Put(Bytes::from(v.clone())),
                    None => Entry::Delete,
                };
                builder.add(key, &entry).unwrap();
                expected.push((key.clone(), entry));
            }
            builder.finish(&path).unwrap();
            prop_assert_eq!(parse(&path).entries, expected);
        }
    }
}
