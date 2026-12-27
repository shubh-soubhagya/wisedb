//! SSTable reader: `sstable.rs` ki likhi file ko kholta hai aur keys dhoondhta / scan karta hai.
//!
//! # Lookup ka rasta (`get`) aur har kadam KYON
//! 1. **Key range**: key `[first_key, last_key]` ke bahar ho to turant `None` (disk nahi, bloom bhi nahi).
//! 2. **Bloom filter**: "pakka nahi hai" ho to `None`, disk nahi padhte.
//! 3. **Index par binary search**: sirf ek block chuno.
//! 4. **Ek block padho** (~4 KB), crc check karo, usme dhoondho.
//!
//! Zyadatar lookups (jo keys is file mein nahi hain) kadam 1-2 par hi khatam ho jaate hain.
//!
//! # Safety
//! File ko bharose ke laayak nahi maana jaata: har hissa crc se check hota hai, har length bounds-check
//! hoti hai, aur kharab file par `Corruption` error aata hai (panic ya bada allocation nahi).
//!
//! # Threads
//! Saare methods `&self` lete hain aur file ko *positional read* se padhte hain (seek nahi), isliye
//! `Arc<SsTable>` ko kai threads bina lock ke share kar sakte hain.

use std::borrow::Borrow;
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::cache::BlockCache;
use crate::metrics::Metrics;

use bytes::Bytes;

use crate::bloom::{key_hash, Bloom};
use crate::codec::{le_u32, le_u64, Reader};
use crate::error::{Result, StorageError};
use crate::memtable::Entry;
use crate::sstable::{
    BlockMeta, TableProperties, CRC_LEN, FOOTER_LEN, FOOTER_V3_LEN, MAGIC, MAGIC_V3, PROPS_LEN,
    PROPS_VERSION, TAG_DELETE, TAG_PUT,
};

#[cfg(not(any(unix, windows)))]
compile_error!(
    "SsTable reader sirf unix aur windows par supported hai (positional file read chahiye)"
);

// Ek entry ka minimum size: key_len (4) + tag (1) + val_len (4), khaali key aur value ke saath.
const MIN_ENTRY_LEN: usize = 9;
// Index ke ek record ka minimum size: key_len (4) + offset (8) + len (4), khaali first_key ke saath.
const MIN_INDEX_RECORD_LEN: usize = 16;

// Ek readahead read adhiktam itna bada (bytes).
const MAX_READAHEAD: usize = 128 * 1024;

fn corruption(msg: impl Into<String>) -> StorageError {
    StorageError::Corruption(msg.into())
}

// `offset` se `buf` bharne tak padho, file ka cursor chhue bina (isliye threads ek saath padh sakte hain).
#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

// Windows ka `seek_read` ek baar mein kam bytes de sakta hai, isliye loop.
#[cfg(windows)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut done = 0;
    while done < buf.len() {
        let n = file.seek_read(&mut buf[done..], offset + done as u64)?;
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        done += n;
    }
    Ok(())
}

// `read_exact_at`, par "file chhoti nikli" ko Corruption batata hai (open ke baad file kat gayi ho sakti hai).
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> Result<()> {
    read_exact_at(file, buf, offset).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            corruption("SSTable file apni jaankari se chhoti hai")
        } else {
            e.into()
        }
    })
}

// `buf` ke aakhri 4 bytes ko crc maan kar baaki par check karta hai; theek ho to crc hatakar payload lautata hai.
fn strip_and_verify_crc(mut buf: Vec<u8>, what: &str) -> Result<Vec<u8>> {
    if buf.len() < CRC_LEN {
        return Err(corruption(format!("{what} crc se bhi chhota hai")));
    }
    let payload_len = buf.len() - CRC_LEN;
    if crc32fast::hash(&buf[..payload_len]) != le_u32(&buf[payload_len..]) {
        return Err(corruption(format!("{what} ka crc match nahi hua")));
    }
    buf.truncate(payload_len);
    Ok(buf)
}

// Block ke andar ki ek entry, bina copy ke (block ke bytes ko borrow karti hai).
struct RawEntry<'b> {
    key: &'b [u8],
    tag: u8,
    value: &'b [u8],
}

// Cache wale block ko `Bytes` ka maalik banata hai: uske slices block ko zinda rakhte hain, copy nahi karte.
struct BlockOwner(Arc<Vec<u8>>);

impl AsRef<[u8]> for BlockOwner {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl RawEntry<'_> {
    // `to_entry`, par value `block` ka hi slice (copy nahi).
    fn to_shared_entry(&self, block: &Bytes) -> Entry {
        if self.tag == TAG_PUT {
            Entry::Put(block.slice_ref(self.value))
        } else {
            Entry::Delete
        }
    }

    // Owned `Entry`: Put ki value ki copy, Delete mein kuch nahi.
    fn to_entry(&self) -> Entry {
        if self.tag == TAG_PUT {
            Entry::Put(Bytes::copy_from_slice(self.value))
        } else {
            Entry::Delete
        }
    }
}

// Reader se ek entry padho aur uska format check karo.
fn parse_entry<'b>(r: &mut Reader<'b>) -> Result<RawEntry<'b>> {
    let key = r.len_prefixed()?;
    let tag = r.u8()?;
    let value = r.len_prefixed()?;
    match tag {
        TAG_PUT => {}
        // Tombstone ki value hamesha khaali hoti hai.
        TAG_DELETE if value.is_empty() => {}
        TAG_DELETE => return Err(corruption("tombstone ke saath value hai")),
        other => return Err(corruption(format!("anjaan entry tag {other}"))),
    }
    Ok(RawEntry { key, tag, value })
}

// Properties block ka payload (crc hata hua). Anjaana version ya galat length = Corruption.
fn parse_properties(payload: &[u8]) -> Result<TableProperties> {
    if payload.len() != PROPS_LEN || payload[0] != PROPS_VERSION {
        return Err(corruption("properties block ka format galat"));
    }
    let n = |i: usize| le_u64(&payload[1 + i * 8..9 + i * 8]);
    Ok(TableProperties {
        tombstones: n(0),
        expiring: n(1),
        min_expire_at: n(2),
        max_expire_at: n(3),
    })
}

// Index block ka payload parse karke (blocks ki list, last_key) lautata hai. Har cheez ko validate karta hai.
fn parse_index(payload: &[u8], index_offset: u64) -> Result<(Vec<BlockMeta>, Bytes)> {
    let mut r = Reader::new(payload);
    let count = r.u32()? as usize;
    // Count itne records ke liye bytes hi nahi hain to galat hai. Ye check bade allocation se bachata hai.
    if count > r.remaining() / MIN_INDEX_RECORD_LEN {
        return Err(corruption("index ki count bytes se zyada hai"));
    }
    let mut index: Vec<BlockMeta> = Vec::with_capacity(count);
    let mut expected_offset = 0u64;
    for _ in 0..count {
        let first_key = r.bytes()?;
        let offset = r.u64()?;
        let len = r.u32()?;
        // Blocks bina gap ke, file ki shuruaat se ek ke baad ek hone chahiye.
        if offset != expected_offset {
            return Err(corruption("data blocks contiguous nahi hain"));
        }
        if (len as usize) < CRC_LEN + MIN_ENTRY_LEN {
            return Err(corruption("data block bahut chhota hai"));
        }
        // first_keys strictly badhti honi chahiye, warna binary search galat hogi.
        if let Some(prev) = index.last() {
            if first_key <= prev.first_key {
                return Err(corruption("index ki keys sorted nahi hain"));
            }
        }
        expected_offset = offset
            .checked_add(len as u64)
            .ok_or_else(|| corruption("block offset overflow"))?;
        index.push(BlockMeta {
            first_key,
            offset,
            len,
        });
    }
    // Aakhri data block index se theek pehle khatam hona chahiye.
    if expected_offset != index_offset {
        return Err(corruption("data blocks index_offset par khatam nahi hote"));
    }
    let last_key = r.bytes()?;
    if !r.is_done() {
        return Err(corruption("index block mein faltu bytes"));
    }
    match index.last() {
        None if !last_key.is_empty() => return Err(corruption("khaali table mein last_key hai")),
        Some(last_block) if last_key < last_block.first_key => {
            return Err(corruption(
                "last_key aakhri block ki first_key se chhoti hai",
            ))
        }
        _ => {}
    }
    Ok((index, last_key))
}

// `range`/`iter` ka saanjha hissa. Shuru mein hi pata chal jaaye ki kuch nahi milega to iterator khatam.
fn scan_table<T: Borrow<SsTable>>(
    table: T,
    start: Option<Bytes>,
    end: Option<Bytes>,
    use_cache: bool,
) -> SsTableIter<T> {
    let mut it = SsTableIter {
        table,
        start,
        end,
        next_block: 0,
        block: Bytes::new(),
        ahead: VecDeque::new(),
        reads: 0,
        use_cache,
        pos: 0,
        done: false,
    };
    let t: &SsTable = it.table.borrow();
    // Khaali table.
    if t.index.is_empty() {
        it.done = true;
        return it;
    }
    // Ulti ya khaali range.
    if let (Some(s), Some(e)) = (&it.start, &it.end) {
        if s >= e {
            it.done = true;
            return it;
        }
    }
    // start table ki sabse badi key ke baad hai: kuch nahi milega.
    if let Some(s) = &it.start {
        if s[..] > t.last_key[..] {
            it.done = true;
            return it;
        }
        // Seedha us block se shuru karo jisme start ho sakti hai (pehle ke blocks padhne ki zaroorat nahi).
        it.next_block = t.block_for(s).unwrap_or(0);
    }
    // end table ki sabse chhoti key se pehle (ya barabar) hai: kuch nahi milega.
    if let Some(e) = &it.end {
        if e[..] <= t.index[0].first_key[..] {
            it.done = true;
        }
    }
    it
}

/// Ek khuli, padhne ke liye taiyaar SSTable.
#[derive(Debug)]
pub struct SsTable {
    // File handle (positional reads ke liye).
    file: File,
    // Saare data blocks ka index, RAM mein.
    index: Vec<BlockMeta>,
    // Table ki sabse badi key (khaali table mein khaali).
    last_key: Bytes,
    // Bloom filter, RAM mein.
    bloom: Bloom,
    // Footer mein likhi entries ki ginti.
    entries: u64,
    // File ka size.
    file_size: u64,
    // Tombstone / TTL ki ginti (v2 file mein sab 0).
    properties: TableProperties,
    // Index + Bloom ke RAM bytes ka andaaza (open par ek baar nikala; memory accounting, Day 44).
    meta_bytes: usize,
    // Ab tak disk se kitne data blocks padhe gaye (bloom/range ka fayda naapne ke liye). Cache hit isme nahi ginta.
    block_reads: AtomicU64,
    // Shared block cache aur is table ki file id (cache key ke liye). `None` = cache nahi.
    cache: Option<(Arc<BlockCache>, u64)>,
    // Counters (Bloom checks/skips). `None` = ginti nahi.
    metrics: Option<Arc<Metrics>>,
}

impl SsTable {
    /// `path` ki SSTable kholta hai: footer, index aur bloom padhkar check karta hai.
    ///
    /// Data blocks yahan nahi padhe jaate (wo `get`/`range` par, ek-ek karke). Kisi bhi hisse mein
    /// kharabi (galat magic, crc, offsets, sorted order) ho to `Err(Corruption)`.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_cache(path, None)
    }

    /// Jaise [`SsTable::open`], par data blocks `cache` (aur `file id`) ke through padhe jaate hain.
    ///
    /// `id` har table ke liye alag aur kabhi dobara use na hone wala hona chahiye.
    pub fn open_cached(path: &Path, cache: Arc<BlockCache>, id: u64) -> Result<Self> {
        Self::open_with_cache(path, Some((cache, id)))
    }

    /// Counters jodta hai (Bloom checks/skips); `Db` kholne ke baad table par lagata hai.
    pub(crate) fn with_metrics(mut self, metrics: Arc<Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    fn open_with_cache(path: &Path, cache: Option<(Arc<BlockCache>, u64)>) -> Result<Self> {
        let file = File::open(path)?;
        let file_size = file.metadata()?.len();
        if file_size < FOOTER_LEN as u64 {
            return Err(corruption("file footer se bhi chhoti hai"));
        }
        // Aakhri 8 bytes (magic) se tay hota hai footer v2 (36 bytes) hai ya v3 (44).
        let mut magic = [0u8; 8];
        read_at(&file, &mut magic, file_size - 8)?;
        let footer_len = match u64::from_le_bytes(magic) {
            MAGIC => FOOTER_LEN,
            MAGIC_V3 => FOOTER_V3_LEN,
            _ => {
                return Err(corruption(
                    "magic galat hai: ye WiseDB v2/v3 SSTable nahi hai",
                ))
            }
        };
        if file_size < footer_len as u64 {
            return Err(corruption("file footer se bhi chhoti hai"));
        }
        let footer_start = file_size - footer_len as u64;
        let mut footer = vec![0u8; footer_len];
        read_at(&file, &mut footer, footer_start)?;
        // Layout: index_offset 0..8, bloom_offset 8..16, entries 16..24, (v3: props_offset 24..32), crc, magic.
        let crc_at = footer_len - 12;
        if crc32fast::hash(&footer[..crc_at]) != le_u32(&footer[crc_at..crc_at + 4]) {
            return Err(corruption("footer ka crc match nahi hua"));
        }
        let index_offset = le_u64(&footer[0..8]);
        let bloom_offset = le_u64(&footer[8..16]);
        let entries = le_u64(&footer[16..24]);
        // v2 mein bloom footer tak; v3 mein properties block tak.
        let bloom_end = if footer_len == FOOTER_V3_LEN {
            le_u64(&footer[24..32])
        } else {
            footer_start
        };
        // Hisse (data | index | bloom | props) ek ke baad ek, footer se pehle khatam.
        if index_offset > bloom_offset || bloom_offset > bloom_end || bloom_end > footer_start {
            return Err(corruption("footer ke offsets galat hain"));
        }
        let properties = if footer_len == FOOTER_V3_LEN {
            // Size fixed hai: isse alag ho to padhne se pehle hi kharab (bada allocation nahi).
            if footer_start - bloom_end != (PROPS_LEN + CRC_LEN) as u64 {
                return Err(corruption("properties block ka size galat"));
            }
            let mut buf = vec![0u8; PROPS_LEN + CRC_LEN];
            read_at(&file, &mut buf, bloom_end)?;
            parse_properties(&strip_and_verify_crc(buf, "properties block")?)?
        } else {
            TableProperties::default()
        };

        // Index block padho aur parse karo.
        let mut index_buf = vec![0u8; (bloom_offset - index_offset) as usize];
        read_at(&file, &mut index_buf, index_offset)?;
        let (index, last_key) = parse_index(
            &strip_and_verify_crc(index_buf, "index block")?,
            index_offset,
        )?;

        // Bloom block padho aur parse karo.
        let mut bloom_buf = vec![0u8; (bloom_end - bloom_offset) as usize];
        read_at(&file, &mut bloom_buf, bloom_offset)?;
        let bloom = Bloom::decode(&strip_and_verify_crc(bloom_buf, "bloom block")?)?;

        // Footer ki entries ginti index se mel khaani chahiye: khaali table mein 0, warna kam se kam
        // utni jitne blocks hain (har block mein kam se kam ek entry).
        if (index.is_empty() && entries != 0) || entries < index.len() as u64 {
            return Err(corruption(
                "footer ki entries ginti index se mel nahi khaati",
            ));
        }

        // Har index entry: struct + key ke bytes; Bloom block ka decoded size file jitna hi.
        let meta_bytes = index
            .iter()
            .map(|m| std::mem::size_of::<BlockMeta>() + m.first_key.len())
            .sum::<usize>()
            + last_key.len()
            + (bloom_end - bloom_offset) as usize;

        Ok(Self {
            meta_bytes,
            properties,
            file,
            index,
            last_key,
            bloom,
            entries,
            file_size,
            block_reads: AtomicU64::new(0),
            cache,
            metrics: None,
        })
    }

    /// Is khuli table ka index aur Bloom filter RAM mein lagbhag kitne bytes leta hai.
    pub fn meta_bytes(&self) -> usize {
        self.meta_bytes
    }

    /// `key` ki entry lautata hai: `Some(Put)`, `Some(Delete)` (tombstone), ya `None` (is file mein nahi).
    ///
    /// `None` aur `Some(Delete)` ka farq MemTable jaisa hi hai: `Delete` ka matlab "ruk jao, key delete
    /// ho chuki hai", `None` ka matlab "is file ko nahi pata, neeche ki file dekho".
    pub fn get(&self, key: &[u8]) -> Result<Option<Entry>> {
        // 1. Key table ki range ke bahar: file padhne ki zaroorat hi nahi.
        if !self.in_key_range(key) {
            return Ok(None);
        }
        // 2. Bloom: "pakka nahi hai" to disk nahi. (Band filter par hash bhi nahi nikaalte.)
        if !self.bloom.is_disabled() {
            let maybe = self.bloom.may_contain(key_hash(key));
            if let Some(m) = &self.metrics {
                Metrics::inc(&m.bloom_checks);
                if !maybe {
                    Metrics::inc(&m.bloom_skips);
                }
            }
            if !maybe {
                return Ok(None);
            }
        }
        // 3. Index se wo ek block jisme key ho sakti hai.
        let Some(block_idx) = self.block_for(key) else {
            return Ok(None);
        };
        // 4. Block padho (crc check ke saath) aur usme dhoondho. Entries sorted hain, isliye
        //    jaise hi badi key mile, ruk jao.
        let block = self.read_block(block_idx, true)?;
        let mut r = Reader::new(&block);
        while !r.is_done() {
            let raw = parse_entry(&mut r)?;
            match raw.key.cmp(key) {
                std::cmp::Ordering::Less => {}
                std::cmp::Ordering::Equal => return Ok(Some(raw.to_entry())),
                std::cmp::Ordering::Greater => return Ok(None),
            }
        }
        Ok(None)
    }

    /// `start` (inclusive) se `end` (exclusive) tak ki entries sorted order mein (tombstones samet).
    ///
    /// `start >= end` par khaali iterator. Ek ke baad ek block padhta hai, poori file ek saath nahi.
    pub fn range(&self, start: &[u8], end: &[u8]) -> SsTableIter<&SsTable> {
        scan_table(
            self,
            Some(Bytes::copy_from_slice(start)),
            Some(Bytes::copy_from_slice(end)),
            true,
        )
    }

    /// Poori table sorted order mein (tombstones samet).
    pub fn iter(&self) -> SsTableIter<&SsTable> {
        // Poori table padhna (verify, compaction jaisa): cache mein bharne se garam blocks nikal jaate.
        scan_table(self, None, None, false)
    }

    /// `range`, par iterator table ko `Arc` se **apna bana leta hai** (kisi borrow se bandha nahi).
    ///
    /// KYON: `Db::scan` ka iterator `Db` ke borrow ke bina, aur flush/compaction ke baad bhi, chalna chahiye.
    /// `Arc` table ko tab tak zinda rakhta hai jab tak iterator hai.
    pub fn range_owned(
        table: &Arc<SsTable>,
        start: &[u8],
        end: &[u8],
    ) -> SsTableIter<Arc<SsTable>> {
        scan_table(
            Arc::clone(table),
            Some(Bytes::copy_from_slice(start)),
            Some(Bytes::copy_from_slice(end)),
            true,
        )
    }

    /// `iter`, par `Arc` se apna banaya hua iterator (dekho `range_owned`).
    pub fn iter_owned(table: &Arc<SsTable>) -> SsTableIter<Arc<SsTable>> {
        scan_table(Arc::clone(table), None, None, false)
    }

    /// Saare blocks ko padhkar crc check karta hai, aur dekhta hai ki keys sorted hain aur ginti
    /// footer se mel khaati hai. Dheema hai (poori file padhta hai): scrub/debugging ke liye.
    pub fn verify(&self) -> Result<()> {
        let mut count = 0u64;
        let mut prev: Option<Bytes> = None;
        for item in self.iter() {
            let (key, _) = item?;
            if let Some(p) = &prev {
                if key <= *p {
                    return Err(corruption("block ke andar keys sorted nahi hain"));
                }
            }
            prev = Some(key);
            count += 1;
        }
        if count != self.entries {
            return Err(corruption(format!(
                "footer {} entries kehta hai, par {count} mili",
                self.entries
            )));
        }
        // Aakhri key index ki last_key se mel khaani chahiye.
        if let Some(p) = prev {
            if p != self.last_key {
                return Err(corruption("aakhri key index ki last_key se alag hai"));
            }
        }
        Ok(())
    }

    /// Table ki sabse chhoti key (khaali table mein `None`).
    pub fn first_key(&self) -> Option<&Bytes> {
        self.index.first().map(|m| &m.first_key)
    }

    /// Table ki sabse badi key (khaali table mein `None`).
    pub fn last_key(&self) -> Option<&Bytes> {
        if self.index.is_empty() {
            None
        } else {
            Some(&self.last_key)
        }
    }

    /// Kul entries (tombstone milakar).
    pub fn entry_count(&self) -> u64 {
        self.entries
    }

    /// Tombstone / TTL ki ginti (v2 file mein sab 0).
    pub fn properties(&self) -> TableProperties {
        self.properties
    }

    /// Data blocks ki ginti.
    pub fn block_count(&self) -> usize {
        self.index.len()
    }

    /// File ka size bytes mein.
    pub fn file_size(&self) -> u64 {
        self.file_size
    }

    /// Bloom filter ke hisaab se: `false` = key pakka is table mein nahi hai.
    pub fn bloom_may_contain(&self, key: &[u8]) -> bool {
        self.in_key_range(key) && self.bloom.may_contain(key_hash(key))
    }

    /// Ab tak disk se kitne data blocks padhe gaye. Bloom aur range pruning ka fayda naapne ke liye.
    pub fn block_reads(&self) -> u64 {
        self.block_reads.load(Ordering::Relaxed)
    }

    // Key `[first_key, last_key]` ke andar hai?
    fn in_key_range(&self, key: &[u8]) -> bool {
        match self.index.first() {
            None => false,
            Some(first) => key >= first.first_key.as_ref() && key <= self.last_key.as_ref(),
        }
    }

    // Wo block jiski `first_key <= key` ho aur sabse badi ho. `None` agar key sabse chhoti first_key se bhi chhoti hai.
    fn block_for(&self, key: &[u8]) -> Option<usize> {
        // partition_point: kitne blocks ki first_key <= key hai (binary search).
        let n = self.index.partition_point(|m| m.first_key.as_ref() <= key);
        n.checked_sub(1)
    }

    // Block `i` cache mein ho to wahi.
    fn cached(&self, i: usize) -> Option<Arc<Vec<u8>>> {
        let (cache, id) = self.cache.as_ref()?;
        cache.get(*id, i)
    }

    // `range` ke blocks (file mein lagataar hote hain) ek hi disk read mein, cache dekhe bina. Kam se kam pehla block, warna
    // `Err`. Baad ka block kharab ho to use chhod kar ruk jaate hain: scan wahan pahunche to dobara padh kar error dega, aur
    // na pahunche (`limit`) to us kharabi se matlab nahi.
    fn read_blocks(
        &self,
        range: std::ops::Range<usize>,
        use_cache: bool,
    ) -> Result<VecDeque<Arc<Vec<u8>>>> {
        let metas = &self.index[range.clone()];
        let start = self.index[range.start].offset;
        let mut kept = 0;
        let mut len = 0usize;
        for m in metas {
            // Pehla block hamesha; baaki tabhi jab poora read seema mein rahe.
            if kept > 0 && len + m.len as usize > MAX_READAHEAD {
                break;
            }
            len += m.len as usize;
            kept += 1;
        }
        let mut buf = vec![0u8; len];
        if let Err(e) = read_at(&self.file, &mut buf, start) {
            // Bada read fail: shayad aage ka hissa hi kharab hai, sirf pehla block try karo.
            if kept == 1 {
                return Err(e);
            }
            return self.read_blocks(range.start..range.start + 1, use_cache);
        }
        let mut out = VecDeque::with_capacity(kept);
        let mut rest = buf.as_slice();
        for (at, m) in metas.iter().take(kept).enumerate() {
            let (raw, tail) = rest.split_at(m.len as usize);
            rest = tail;
            let i = range.start + at;
            // Aage ke block ki cache jaanch yahin (pehle ki ho chuki): hit / miss ki ginti wahi rahe jo ek-ek block padhne par
            // hoti, aur jo cache mein hai uska crc dobara na nikle.
            if at > 0 && use_cache {
                if let Some(hit) = self.cached(i) {
                    out.push_back(hit);
                    continue;
                }
            }
            let block = match strip_and_verify_crc(raw.to_vec(), &format!("data block {i}")) {
                Ok(block) => Arc::new(block),
                Err(e) if at == 0 => return Err(e),
                Err(_) => break,
            };
            self.block_reads.fetch_add(1, Ordering::Relaxed);
            if let Some((cache, id)) = self.cache.as_ref().filter(|_| use_cache) {
                cache.insert(*id, i, Arc::clone(&block));
            }
            out.push_back(block);
        }
        Ok(out)
    }

    // Block `i` padho, crc check karo, aur crc hatakar entries ke bytes lautao.
    //
    // `use_cache`: cache se do aur cache mein bharo. Compaction ek baar mein poori file padhti hai, aur wo
    // data cache mein bharne se kaam ke garam blocks nikal jaate, isliye wo `false` deti hai.
    fn read_block(&self, i: usize, use_cache: bool) -> Result<Arc<Vec<u8>>> {
        let cache = self.cache.as_ref().filter(|_| use_cache);
        if let Some((cache, id)) = cache {
            if let Some(hit) = cache.get(*id, i) {
                return Ok(hit);
            }
        }
        let meta = &self.index[i];
        let mut buf = vec![0u8; meta.len as usize];
        read_at(&self.file, &mut buf, meta.offset)?;
        self.block_reads.fetch_add(1, Ordering::Relaxed);
        let block = Arc::new(strip_and_verify_crc(buf, &format!("data block {i}"))?);
        if let Some((cache, id)) = cache {
            cache.insert(*id, i, Arc::clone(&block));
        }
        Ok(block)
    }
}

/// `SsTable::range` / `iter` (aur `_owned` roop) ka iterator. Ek ke baad ek block padhta hai.
///
/// Har item `Result` hai kyunki padhte waqt disk error ya kharabi mil sakti hai. Pehle error ke baad
/// iterator khatam ho jaata hai.
#[derive(Debug)]
pub struct SsTableIter<T> {
    // Jis table se padh rahe hain: `&SsTable` ya `Arc<SsTable>`.
    table: T,
    // Jab tak start se chhoti keys mil rahi hain unhe chhodna hai; pehli badi key ke baad `None`.
    start: Option<Bytes>,
    // Ye aur isse badi keys par ruk jaana hai.
    end: Option<Bytes>,
    // Agla padhne wala block.
    next_block: usize,
    // Abhi wale block ke bytes. Di gayi keys / values isi ke slices hain.
    block: Bytes,
    // Ek hi disk read mein aaye agle blocks (`next_block` se shuru).
    ahead: VecDeque<Arc<Vec<u8>>>,
    // Is scan ne ab tak kitni baar disk se padha (readahead ka size isi se badhta hai).
    reads: u32,
    // Block cache istemal karna hai? (compaction ke liye nahi.)
    use_cache: bool,
    // Abhi wale block mein kahan tak padha.
    pos: usize,
    // Khatam (ya error ke baad band).
    done: bool,
}

impl<T: Borrow<SsTable>> SsTableIter<T> {
    // `next_block` wala block: pehle readahead se, phir cache, phir disk.
    fn load_block(&mut self) -> Result<Arc<Vec<u8>>> {
        if let Some(block) = self.ahead.pop_front() {
            return Ok(block);
        }
        let table: &SsTable = self.table.borrow();
        if self.use_cache {
            if let Some(hit) = table.cached(self.next_block) {
                return Ok(hit);
            }
        }
        // Pehle do read ek-ek block ke (point lookup, chhota limit), phir 2, 4, 8 ... blocks.
        let want = 1usize << self.reads.saturating_sub(1).min(5);
        self.reads = self.reads.saturating_add(1);
        // `end` ke aage ke blocks is scan ko chahiye hi nahi (`next` pehla block jaanch chuka hai).
        let last = match &self.end {
            Some(end) => table
                .index
                .partition_point(|m| m.first_key.as_ref() < end.as_ref()),
            None => table.index.len(),
        };
        let upto = (self.next_block + want).min(last);
        self.ahead = table.read_blocks(self.next_block..upto, self.use_cache)?;
        self.ahead
            .pop_front()
            .ok_or_else(|| corruption("block read khaali aaya"))
    }
}

impl<T: Borrow<SsTable>> Iterator for SsTableIter<T> {
    type Item = Result<(Bytes, Entry)>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.done {
                return None;
            }
            // Abhi wala block khatam: agla block padho (ya table khatam).
            if self.pos >= self.block.len() {
                // Table khatam, ya agla block `end` se hi shuru hota hai: use padhna bekaar.
                let next = self.table.borrow().index.get(self.next_block);
                if next.is_none_or(|m| self.end.as_ref().is_some_and(|end| m.first_key >= *end)) {
                    self.done = true;
                    return None;
                }
                match self.load_block() {
                    Ok(block) => {
                        self.block = Bytes::from_owner(BlockOwner(block));
                        self.pos = 0;
                        self.next_block += 1;
                    }
                    Err(e) => {
                        self.done = true;
                        return Some(Err(e));
                    }
                }
                continue;
            }
            // Block ki agli entry decode karo. Pehle zaroori values nikaal lo (key copy), phir `pos` badhao.
            let mut r = Reader::new(&self.block[self.pos..]);
            let before = r.remaining();
            let parsed = parse_entry(&mut r).map(|raw| {
                (
                    self.block.slice_ref(raw.key),
                    raw.to_shared_entry(&self.block),
                )
            });
            let used = before - r.remaining();
            let (key, entry) = match parsed {
                Ok(item) => item,
                Err(e) => {
                    self.done = true;
                    return Some(Err(e));
                }
            };
            self.pos += used;
            // start se chhoti keys chhod do.
            if let Some(start) = &self.start {
                if key < *start {
                    continue;
                }
                // Pehli badi key mil gayi: ab comparison ki zaroorat nahi (keys sorted hain).
                self.start = None;
            }
            // end par ya uske baad: khatam.
            if let Some(end) = &self.end {
                if key >= *end {
                    self.done = true;
                    return None;
                }
            }
            return Some(Ok((key, entry)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::EntryClass;
    use crate::sstable::{SsTableBuilder, SsTableOptions};
    use proptest::prelude::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tempfile::{tempdir, TempDir};

    // (key, Some(value) = Put, None = Delete)
    type Item = (Vec<u8>, Option<Vec<u8>>);

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    fn entry_of(v: &Option<Vec<u8>>) -> Entry {
        match v {
            Some(v) => Entry::Put(Bytes::from(v.clone())),
            None => Entry::Delete,
        }
    }

    // Chhote blocks, taaki thodi keys mein bhi kai blocks bane.
    fn small_blocks() -> SsTableOptions {
        SsTableOptions {
            block_size: 64,
            bloom_bits_per_key: 10,
        }
    }

    // Sorted items se SSTable file banata hai.
    fn build(dir: &TempDir, name: &str, items: &[Item], options: SsTableOptions) -> PathBuf {
        let path = dir.path().join(name);
        let mut builder = SsTableBuilder::with_options(options);
        for (key, value) in items {
            builder.add(key, &entry_of(value)).unwrap();
        }
        builder.finish(&path).unwrap();
        path
    }

    // key0000..keyN-1 ke items, value "v<i>", har 10vi key tombstone.
    fn numbered(n: usize) -> Vec<Item> {
        (0..n)
            .map(|i| {
                let value = if i % 10 == 9 {
                    None
                } else {
                    Some(format!("v{i}").into_bytes())
                };
                (format!("key{i:06}").into_bytes(), value)
            })
            .collect()
    }

    fn flip_byte(path: &Path, offset: usize) {
        let mut data = fs::read(path).unwrap();
        data[offset] ^= 0xFF;
        fs::write(path, data).unwrap();
    }

    // Chhota deterministic random generator (test mein `rand` dependency ki zaroorat nahi).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    // Plan ka checkpoint: 100k keys, random 10k gets sahi.
    #[test]
    fn hundred_thousand_keys_random_gets() {
        let dir = tempdir().unwrap();
        let items = numbered(100_000);
        let path = build(&dir, "big.sst", &items, SsTableOptions::default());
        let table = SsTable::open(&path).unwrap();
        assert_eq!(table.entry_count(), 100_000);
        assert!(table.block_count() > 100);
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for _ in 0..10_000 {
            let i = (rng.next() % 100_000) as usize;
            assert_eq!(
                table.get(&items[i].0).unwrap(),
                Some(entry_of(&items[i].1)),
                "key index {i}"
            );
        }
        // Pehli aur aakhri key (block ke kinaare) bhi.
        assert_eq!(table.get(&items[0].0).unwrap(), Some(entry_of(&items[0].1)));
        assert_eq!(
            table.get(&items[99_999].0).unwrap(),
            Some(entry_of(&items[99_999].1))
        );
        // Poori table ek baar scan karke verify.
        table.verify().unwrap();
    }

    // Plan ka checkpoint: 100k absent keys par false positive 2% se kam, aur disk reads bhi utne hi kam.
    #[test]
    fn absent_keys_mostly_skip_disk_reads() {
        let dir = tempdir().unwrap();
        let path = build(
            &dir,
            "big.sst",
            &numbered(100_000),
            SsTableOptions::default(),
        );
        let table = SsTable::open(&path).unwrap();
        // "keyNNNNNNx": range ke andar, har present key ke thik baad: na range se, na order se bachti hain.
        let absent: Vec<String> = (0..100_000).map(|i| format!("key{i:06}x")).collect();
        let mut passed_bloom = 0;
        for k in &absent {
            if table.bloom_may_contain(k.as_bytes()) {
                passed_bloom += 1;
            }
            assert_eq!(table.get(k.as_bytes()).unwrap(), None, "{k}");
        }
        let rate = passed_bloom as f64 / absent.len() as f64;
        assert!(rate < 0.02, "false positive rate {rate}");
        // Disk reads bloom ke false positives se zyada nahi ho sakte.
        assert_eq!(table.block_reads(), passed_bloom as u64);
    }

    // Edge: bloom band ho to bhi sab sahi, bas har in-range lookup disk padhta hai.
    #[test]
    fn works_without_bloom() {
        let dir = tempdir().unwrap();
        let items = numbered(500);
        let options = SsTableOptions {
            block_size: 64,
            bloom_bits_per_key: 0,
        };
        let table = SsTable::open(&build(&dir, "nb.sst", &items, options)).unwrap();
        for (k, v) in &items {
            assert_eq!(table.get(k).unwrap(), Some(entry_of(v)));
        }
        assert_eq!(table.get(b"key000010x").unwrap(), None);
        table.verify().unwrap();
    }

    // Edge: khaali table.
    #[test]
    fn empty_table() {
        let dir = tempdir().unwrap();
        let table = SsTable::open(&build(&dir, "e.sst", &[], SsTableOptions::default())).unwrap();
        assert_eq!(table.entry_count(), 0);
        assert_eq!(table.block_count(), 0);
        assert!(table.first_key().is_none() && table.last_key().is_none());
        assert_eq!(table.get(b"anything").unwrap(), None);
        assert_eq!(table.get(b"").unwrap(), None);
        assert_eq!(table.iter().count(), 0);
        assert_eq!(table.range(b"a", b"z").count(), 0);
        table.verify().unwrap();
        assert_eq!(table.block_reads(), 0);
    }

    // Edge: ek hi entry, aur khaali key/value.
    #[test]
    fn single_entry_and_empty_key_and_value() {
        let dir = tempdir().unwrap();
        let items: Vec<Item> = vec![(vec![], Some(vec![]))];
        let table =
            SsTable::open(&build(&dir, "s.sst", &items, SsTableOptions::default())).unwrap();
        assert_eq!(table.get(b"").unwrap(), Some(Entry::Put(Bytes::new())));
        assert_eq!(table.get(b"a").unwrap(), None);
        assert_eq!(table.first_key().unwrap().as_ref(), b"");
        assert_eq!(table.last_key().unwrap().as_ref(), b"");
        assert_eq!(table.iter().count(), 1);
        table.verify().unwrap();
    }

    // Tombstone `Some(Delete)` deta hai, `None` nahi: dono ka matlab alag hai.
    #[test]
    fn tombstone_is_distinct_from_missing() {
        let dir = tempdir().unwrap();
        let items: Vec<Item> = vec![
            (b"a".to_vec(), Some(b"1".to_vec())),
            (b"b".to_vec(), None),
            (b"d".to_vec(), Some(b"4".to_vec())),
        ];
        let table =
            SsTable::open(&build(&dir, "t.sst", &items, SsTableOptions::default())).unwrap();
        assert_eq!(table.get(b"b").unwrap(), Some(Entry::Delete));
        // "c" key beech mein hai (range ke andar) par table mein nahi: None.
        assert_eq!(table.get(b"c").unwrap(), None);
    }

    // Edge: range ke bahar ki keys (chhoti/badi), aur blocks ke kinaare.
    #[test]
    fn keys_outside_range_and_at_block_boundaries() {
        let dir = tempdir().unwrap();
        let items = numbered(300);
        let table = SsTable::open(&build(&dir, "r.sst", &items, small_blocks())).unwrap();
        assert!(table.block_count() > 10);
        // Sabse chhoti se chhoti aur sabse badi se badi.
        assert_eq!(table.get(b"a").unwrap(), None);
        assert_eq!(table.get(b"zzz").unwrap(), None);
        assert_eq!(table.get(b"").unwrap(), None);
        // Bina disk read ke (range pruning).
        assert_eq!(table.block_reads(), 0);
        // Har block ki first_key aur uske theek pehle ki key (pichhle block ki aakhri) milni chahiye.
        for m in &table.index {
            let pos = items
                .iter()
                .position(|(k, _)| k.as_slice() == m.first_key.as_ref())
                .unwrap();
            assert_eq!(
                table.get(&items[pos].0).unwrap(),
                Some(entry_of(&items[pos].1))
            );
            if pos > 0 {
                assert_eq!(
                    table.get(&items[pos - 1].0).unwrap(),
                    Some(entry_of(&items[pos - 1].1))
                );
            }
        }
    }

    // Block se bhi badi value apne block mein, aur padhi bhi ja sake.
    #[test]
    fn huge_values_roundtrip() {
        let dir = tempdir().unwrap();
        let items: Vec<Item> = vec![
            (b"a".to_vec(), Some(vec![1; 10])),
            (b"b".to_vec(), Some(vec![2; 20_000])),
            (b"c".to_vec(), Some(vec![3; 10])),
        ];
        let table =
            SsTable::open(&build(&dir, "h.sst", &items, SsTableOptions::default())).unwrap();
        for (k, v) in &items {
            assert_eq!(table.get(k).unwrap(), Some(entry_of(v)));
        }
        table.verify().unwrap();
    }

    // iter(): sab kuch sorted order mein; range(): start inclusive, end exclusive, edge cases.
    #[test]
    fn iter_and_range_semantics() {
        let dir = tempdir().unwrap();
        let items = numbered(300);
        let table = SsTable::open(&build(&dir, "i.sst", &items, small_blocks())).unwrap();
        let all: Vec<(Vec<u8>, Entry)> = table
            .iter()
            .map(|r| r.map(|(k, e)| (k.to_vec(), e)).unwrap())
            .collect();
        let expected: Vec<(Vec<u8>, Entry)> = items
            .iter()
            .map(|(k, v)| (k.clone(), entry_of(v)))
            .collect();
        assert_eq!(all, expected);

        let range = |s: &[u8], e: &[u8]| -> Vec<Vec<u8>> {
            table.range(s, e).map(|r| r.unwrap().0.to_vec()).collect()
        };
        // start inclusive, end exclusive.
        assert_eq!(
            range(b"key000010", b"key000013"),
            vec![
                b"key000010".to_vec(),
                b"key000011".to_vec(),
                b"key000012".to_vec()
            ]
        );
        // start aisi key jo table mein nahi: agli badi key se shuru.
        assert_eq!(range(b"key000010x", b"key000012")[0], b"key000011".to_vec());
        // Ulti aur khaali range, panic nahi.
        assert!(range(b"key000020", b"key000010").is_empty());
        assert!(range(b"key000020", b"key000020").is_empty());
        // Poori table ko cover karne wali range.
        assert_eq!(range(b"", &[0xFF]).len(), 300);
        // Table se pehle aur baad ki ranges.
        assert!(range(b"a", b"b").is_empty());
        assert!(range(b"zzz", &[0xFF]).is_empty());
        // Pehle blocks ko skip karna (bahut aage se shuru): sirf kuch hi block padhe jaane chahiye.
        let before = table.block_reads();
        assert_eq!(range(b"key000290", &[0xFF]).len(), 10);
        assert!(
            table.block_reads() - before < 5,
            "start se pehle ke blocks padh liye"
        );
    }

    // Readahead ke blocks file ke kram mein, ek bhi chhoota / dohraya nahi; aur jitne blocks utni hi ginti.
    #[test]
    fn readahead_returns_every_block_once_in_order() {
        let dir = tempdir().unwrap();
        let items = numbered(5_000);
        let path = build(&dir, "ra.sst", &items, small_blocks());
        let cache = Arc::new(BlockCache::new(1 << 24));
        let table = Arc::new(SsTable::open_cached(&path, Arc::clone(&cache), 1).unwrap());
        let want: Vec<_> = items
            .iter()
            .map(|(k, v)| (Bytes::from(k.clone()), entry_of(v)))
            .collect();
        // Pehli baar disk se, doosri baar cache se, teesri (`iter`) bina cache ke.
        for pass in 0..2 {
            let got: Vec<_> = SsTable::range_owned(&table, b"", &[0xFF])
                .map(|r| r.unwrap())
                .collect();
            assert_eq!(got, want, "pass {pass}");
            assert_eq!(table.block_reads(), table.block_count() as u64);
            // Metrics: har block pehli baar miss, doosri baar hit.
            let n = table.block_count() as u64;
            assert_eq!((cache.misses(), cache.hits()), (n, n * pass));
        }
        assert_eq!(table.iter().map(|r| r.unwrap()).collect::<Vec<_>>(), want);
    }

    // `end` ke aage ke blocks aur pehle do block se aage bina maange kuch nahi padha jaata.
    #[test]
    fn readahead_stays_inside_the_range() {
        let dir = tempdir().unwrap();
        let items = numbered(5_000);
        let table = SsTable::open(&build(&dir, "re.sst", &items, small_blocks())).unwrap();
        // Ek item: ek hi block.
        assert!(table.range(b"", &[0xFF]).next().is_some());
        assert_eq!(table.block_reads(), 1);
        // Theek pehle 9 blocks wali range: readahead 9 se aage nahi jaata.
        let end = table.index[9].first_key.clone();
        let before = table.block_reads();
        assert!(table.range(b"", &end).count() > 9);
        assert_eq!(table.block_reads() - before, 9);
    }

    // Readahead mein aaya kharab block: uske pehle ka saara data mile, error theek usi jagah, aur `limit` jaisa scan jo
    // wahan tak jaata hi nahi use pata bhi na chale. Kata hua file bhi waisa hi.
    #[test]
    fn corrupt_block_inside_readahead_fails_only_when_reached() {
        let dir = tempdir().unwrap();
        let items = numbered(2_000);
        let path = build(&dir, "rc.sst", &items, small_blocks());
        let (bad, good_items) = {
            let table = SsTable::open(&path).unwrap();
            let bad = 40;
            let first = table.index[bad].first_key.clone();
            let n = items.iter().filter(|(k, _)| k[..] < first[..]).count();
            flip_byte(&path, table.index[bad].offset as usize + 5);
            (first, n)
        };
        let table = SsTable::open(&path).unwrap();
        let mut scan = table.range(b"", &[0xFF]);
        for (k, v) in &items[..good_items] {
            let (key, entry) = scan.next().unwrap().unwrap();
            assert_eq!((&key[..], entry), (&k[..], entry_of(v)));
        }
        assert!(matches!(
            scan.next(),
            Some(Err(StorageError::Corruption(_)))
        ));
        assert!(scan.next().is_none(), "error ke baad scan band");
        // `bad` se theek pehle tak ki range poori safal.
        assert_eq!(table.range(b"", &bad).filter(|r| r.is_err()).count(), 0);
    }

    // Di gayi key / value block ke slice hain: scan aage badhne, cache khaali hone aur table drop hone par bhi zinda.
    #[test]
    fn returned_slices_outlive_the_iterator_and_table() {
        let dir = tempdir().unwrap();
        let items = numbered(500);
        let path = build(&dir, "sl.sst", &items, small_blocks());
        let cache = Arc::new(BlockCache::new(1 << 20));
        let table = Arc::new(SsTable::open_cached(&path, Arc::clone(&cache), 1).unwrap());
        let kept: Vec<_> = SsTable::range_owned(&table, b"", &[0xFF])
            .step_by(7)
            .map(|r| r.unwrap())
            .collect();
        cache.set_capacity(0);
        drop(table);
        let want: Vec<_> = items
            .iter()
            .step_by(7)
            .map(|(k, v)| (Bytes::from(k.clone()), entry_of(v)))
            .collect();
        assert_eq!(kept, want);
    }

    // 8 threads ek saath padhein: sab sahi (bina lock ke).
    #[test]
    fn concurrent_reads() {
        let dir = tempdir().unwrap();
        let items = Arc::new(numbered(5_000));
        let path = build(&dir, "c.sst", &items, SsTableOptions::default());
        let table = Arc::new(SsTable::open(&path).unwrap());
        std::thread::scope(|s| {
            for t in 0..8usize {
                let (table, items) = (Arc::clone(&table), Arc::clone(&items));
                s.spawn(move || {
                    for i in (t..5_000).step_by(8) {
                        assert_eq!(table.get(&items[i].0).unwrap(), Some(entry_of(&items[i].1)));
                    }
                    assert_eq!(table.range(b"key000100", b"key000200").count(), 100);
                });
            }
        });
    }

    // Kharab data block: wahi block error de, baaki theek rahein; verify() pakde.
    #[test]
    fn corrupt_data_block_is_detected_only_where_it_is() {
        let dir = tempdir().unwrap();
        let items = numbered(300);
        let path = build(&dir, "d.sst", &items, small_blocks());
        let (bad_key, ok_key, offset) = {
            let t = SsTable::open(&path).unwrap();
            (
                t.index[2].first_key.to_vec(),
                t.index[5].first_key.to_vec(),
                t.index[2].offset as usize + 3,
            )
        };
        flip_byte(&path, offset);
        let table = SsTable::open(&path).unwrap();
        assert!(matches!(
            table.get(&bad_key),
            Err(StorageError::Corruption(_))
        ));
        assert!(table.get(&ok_key).unwrap().is_some());
        assert!(matches!(table.verify(), Err(StorageError::Corruption(_))));
        // iter() us block par error de aur uske baad ruk jaaye.
        let results: Vec<_> = table.iter().collect();
        assert!(results.last().unwrap().is_err());
        assert_eq!(results.iter().filter(|r| r.is_err()).count(), 1);
    }

    // Index, bloom, footer, magic mein koi bhi kharabi: open() hi fail.
    #[test]
    fn corrupt_index_bloom_or_footer_fails_open() {
        let dir = tempdir().unwrap();
        let path = build(&dir, "x.sst", &numbered(300), small_blocks());
        let size = fs::metadata(&path).unwrap().len() as usize;
        // `numbered` mein tombstones hain: v3 footer aur properties block.
        let (index_offset, bloom_offset, props_offset) = {
            let data = fs::read(&path).unwrap();
            let f = &data[size - FOOTER_V3_LEN..];
            (
                le_u64(&f[0..8]) as usize,
                le_u64(&f[8..16]) as usize,
                le_u64(&f[24..32]) as usize,
            )
        };
        for (what, offset) in [
            ("index", index_offset + 6),
            ("bloom", bloom_offset + 1),
            ("properties", props_offset + 3),
            ("footer offsets", size - FOOTER_V3_LEN + 2),
            ("footer crc", size - FOOTER_V3_LEN + 33),
            ("magic", size - 1),
        ] {
            let copy = dir.path().join(format!("copy-{what}.sst"));
            fs::copy(&path, &copy).unwrap();
            flip_byte(&copy, offset);
            assert!(
                matches!(SsTable::open(&copy), Err(StorageError::Corruption(_))),
                "{what} ki kharabi pakdi nahi gayi"
            );
        }
    }

    // Day 51 se pehle ki (v2) file, tombstones samet: waise hi padhi jaati hai, properties khaali. Nayi file mein
    // properties sahi; tombstone na ho to nayi file bhi v2 hi.
    #[test]
    fn old_v2_files_still_open_and_properties_are_recorded() {
        let dir = tempdir().unwrap();
        let magic = |path: &Path| {
            let data = fs::read(path).unwrap();
            le_u64(&data[data.len() - 8..])
        };
        // Purana writer tombstone ko bhi v2 mein likhta tha: kism "kuch nahi" batakar wahi bytes.
        let old = dir.path().join("old.sst");
        let mut builder = SsTableBuilder::new();
        builder
            .add_classified(b"a", &Entry::Delete, EntryClass::default())
            .unwrap();
        builder.finish(&old).unwrap();
        assert_eq!(magic(&old), MAGIC);
        let table = SsTable::open(&old).unwrap();
        assert_eq!(table.properties(), TableProperties::default());
        assert_eq!(table.get(b"a").unwrap(), Some(Entry::Delete));

        let new = dir.path().join("new.sst");
        let mut builder = SsTableBuilder::new();
        let put = Entry::Put(Bytes::from_static(b"v"));
        builder.add(b"a", &Entry::Delete).unwrap();
        for (key, expire_at) in [(&b"b"[..], 500), (b"c", 100), (b"d", 300)] {
            let class = EntryClass {
                tombstone: false,
                expire_at,
            };
            builder.add_classified(key, &put, class).unwrap();
        }
        let info = builder.finish(&new).unwrap();
        assert_eq!(magic(&new), MAGIC_V3);
        assert_eq!(info.file_size, fs::metadata(&new).unwrap().len());
        let table = SsTable::open(&new).unwrap();
        table.verify().unwrap();
        let props = table.properties();
        assert_eq!(
            props,
            TableProperties {
                tombstones: 1,
                expiring: 3,
                min_expire_at: 100,
                max_expire_at: 500,
            }
        );
        // Andaaza: min se pehle 0, max par saari, beech mein anupaat.
        assert_eq!(
            [99, 100, 300, 500, 900].map(|h| props.expired_estimate(h)),
            [0, 0, 1, 3, 3]
        );

        let plain = dir.path().join("plain.sst");
        let mut builder = SsTableBuilder::new();
        builder.add(b"a", &put).unwrap();
        builder.finish(&plain).unwrap();
        assert_eq!(magic(&plain), MAGIC);
    }

    // File ka koi bhi prefix (kata hua) kholne par error ho, panic nahi.
    #[test]
    fn every_truncation_fails_cleanly() {
        let dir = tempdir().unwrap();
        let path = build(&dir, "t.sst", &numbered(20), small_blocks());
        let data = fs::read(&path).unwrap();
        let cut_path = dir.path().join("cut.sst");
        for cut in 0..data.len() {
            fs::write(&cut_path, &data[..cut]).unwrap();
            assert!(SsTable::open(&cut_path).is_err(), "cut = {cut}");
        }
    }

    // Har ek byte ko alag-alag badlo: kharabi hamesha pakdi jaaye (open ya verify mein), kabhi panic nahi.
    #[test]
    fn every_single_byte_flip_is_detected() {
        let dir = tempdir().unwrap();
        let path = build(&dir, "f.sst", &numbered(12), small_blocks());
        let size = fs::metadata(&path).unwrap().len() as usize;
        let copy = dir.path().join("flip.sst");
        for offset in 0..size {
            fs::copy(&path, &copy).unwrap();
            flip_byte(&copy, offset);
            let detected = match SsTable::open(&copy) {
                Err(_) => true,
                Ok(table) => table.verify().is_err(),
            };
            assert!(detected, "offset {offset} ki kharabi pakdi nahi gayi");
        }
    }

    // Banawati file: crc aur magic sahi, par andar ka index jhootha. Bada allocation ya panic nahi, sirf error.
    #[test]
    fn hostile_index_is_rejected_without_huge_allocation() {
        let dir = tempdir().unwrap();
        let with_crc = |mut v: Vec<u8>| {
            let crc = crc32fast::hash(&v);
            v.extend_from_slice(&crc.to_le_bytes());
            v
        };
        // index_payload ke saath ek poori "valid-dikhne wali" file bana do.
        let make = |name: &str, index_payload: Vec<u8>| -> PathBuf {
            let index = with_crc(index_payload);
            let bloom = with_crc(Bloom::disabled().encode());
            let mut data = Vec::new();
            data.extend_from_slice(&index);
            data.extend_from_slice(&bloom);
            let mut footer = Vec::new();
            footer.extend_from_slice(&0u64.to_le_bytes());
            footer.extend_from_slice(&(index.len() as u64).to_le_bytes());
            footer.extend_from_slice(&1u64.to_le_bytes());
            let crc = crc32fast::hash(&footer);
            footer.extend_from_slice(&crc.to_le_bytes());
            footer.extend_from_slice(&MAGIC.to_le_bytes());
            data.extend_from_slice(&footer);
            let path = dir.path().join(name);
            fs::write(&path, data).unwrap();
            path
        };
        // count = u32::MAX par bytes kuch nahi.
        let mut huge = u32::MAX.to_le_bytes().to_vec();
        huge.extend_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            SsTable::open(&make("huge.sst", huge)),
            Err(StorageError::Corruption(_))
        ));
        // Ek block, par offset 5 (0 hona chahiye).
        let mut gap = 1u32.to_le_bytes().to_vec();
        gap.extend_from_slice(&1u32.to_le_bytes());
        gap.push(b'a');
        gap.extend_from_slice(&5u64.to_le_bytes());
        gap.extend_from_slice(&20u32.to_le_bytes());
        gap.extend_from_slice(&1u32.to_le_bytes());
        gap.push(b'a');
        assert!(matches!(
            SsTable::open(&make("gap.sst", gap)),
            Err(StorageError::Corruption(_))
        ));
    }

    // Galat/khaali file: error, panic nahi.
    #[test]
    fn non_sstable_files_are_rejected() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("junk.sst");
        fs::write(&path, b"").unwrap();
        assert!(SsTable::open(&path).is_err());
        fs::write(&path, vec![0u8; 500]).unwrap();
        assert!(SsTable::open(&path).is_err());
        assert!(SsTable::open(&dir.path().join("nahi-hai.sst")).is_err());
    }

    proptest! {
        // Har case mein asli files banti hain, isliye cases kam.
        #![proptest_config(ProptestConfig::with_cases(48))]

        // Random garbage kholne par kabhi panic nahi.
        #[test]
        fn open_never_panics_on_garbage(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            let dir = tempdir().unwrap();
            let path = dir.path().join("g.sst");
            fs::write(&path, &bytes).unwrap();
            let _ = SsTable::open(&path);
        }

        // Random table, random block/bloom settings, random gets aur ranges: BTreeMap model se match.
        #[test]
        fn matches_btreemap_model(
            table_items in proptest::collection::btree_map(
                proptest::collection::vec(0u8..4, 0..4),
                proptest::option::of(proptest::collection::vec(any::<u8>(), 0..40)),
                0..80,
            ),
            block_size in prop_oneof![Just(1usize), Just(32), Just(64), Just(4096)],
            bloom_bits in prop_oneof![Just(0usize), Just(10)],
            probes in proptest::collection::vec(proptest::collection::vec(0u8..4, 0..4), 0..30),
            ranges in proptest::collection::vec(
                (proptest::collection::vec(0u8..4, 0..4), proptest::collection::vec(0u8..4, 0..4)),
                0..15,
            ),
        ) {
            let dir = tempdir().unwrap();
            let items: Vec<Item> = table_items.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let options = SsTableOptions { block_size, bloom_bits_per_key: bloom_bits };
            let table = SsTable::open(&build(&dir, "p.sst", &items, options)).unwrap();
            prop_assert_eq!(table.entry_count(), items.len() as u64);
            // Present aur random (shayad absent) keys ke get.
            for key in items.iter().map(|(k, _)| k).chain(probes.iter()) {
                let expected = table_items.get(key).map(entry_of);
                prop_assert_eq!(table.get(key).unwrap(), expected);
            }
            // Ranges.
            for (start, end) in &ranges {
                let expected: Vec<(Vec<u8>, Entry)> = if start < end {
                    table_items
                        .range::<Vec<u8>, _>((std::ops::Bound::Included(start), std::ops::Bound::Excluded(end)))
                        .map(|(k, v)| (k.clone(), entry_of(v)))
                        .collect()
                } else {
                    Vec::new()
                };
                let actual: Vec<(Vec<u8>, Entry)> = table
                    .range(start, end)
                    .map(|r| r.map(|(k, e)| (k.to_vec(), e)).unwrap())
                    .collect();
                prop_assert_eq!(actual, expected);
            }
            // Poori table.
            let all: Vec<(Vec<u8>, Entry)> = table
                .iter()
                .map(|r| r.map(|(k, e)| (k.to_vec(), e)).unwrap())
                .collect();
            let expected_all: Vec<(Vec<u8>, Entry)> =
                table_items.iter().map(|(k, v)| (k.clone(), entry_of(v))).collect();
            prop_assert_eq!(all, expected_all);
            prop_assert!(table.verify().is_ok());
        }
    }

    // MemTable flush -> SsTable: MemTable ki har key (tombstone samet) wapas milti hai.
    #[test]
    fn memtable_flush_roundtrip() {
        use crate::memtable::MemTable;
        use crate::sstable::write_memtable;
        let dir = tempdir().unwrap();
        let path = dir.path().join("m.sst");
        let mt = MemTable::new();
        mt.put(b("a"), b("1"));
        mt.put(b("c"), b("3"));
        mt.delete(b("b"));
        write_memtable(&mt, &path).unwrap();
        let table = SsTable::open(&path).unwrap();
        assert_eq!(table.get(b"a").unwrap(), Some(Entry::Put(b("1"))));
        assert_eq!(table.get(b"b").unwrap(), Some(Entry::Delete));
        assert_eq!(table.get(b"c").unwrap(), Some(Entry::Put(b("3"))));
        assert_eq!(table.entry_count(), 3);
    }

    // Writer ke edge cases: unsorted/duplicate key par error, .tmp nahi bachti, purani file par rename.
    #[test]
    fn writer_rejects_unsorted_and_cleans_up() {
        let dir = tempdir().unwrap();
        let mut builder = SsTableBuilder::new();
        builder.add(b"m", &Entry::Delete).unwrap();
        assert!(builder.add(b"a", &Entry::Delete).is_err());
        assert!(builder.add(b"m", &Entry::Delete).is_err());
        // Galat add ke baad bhi builder theek chale.
        builder.add(b"z", &Entry::Put(b("v"))).unwrap();
        let path = dir.path().join("w.sst");
        fs::write(&path, b"purani file").unwrap();
        let info = builder.finish(&path).unwrap();
        assert_eq!(info.entries, 2);
        assert_eq!(info.file_size, fs::metadata(&path).unwrap().len());
        assert!(!crate::sstable::tmp_path(&path).exists());
        let table = SsTable::open(&path).unwrap();
        assert_eq!(table.get(b"m").unwrap(), Some(Entry::Delete));
        assert_eq!(table.get(b"z").unwrap(), Some(Entry::Put(b("v"))));
    }

    // File size sensible: data se badi (overhead) par data ke 2x se kam.
    #[test]
    fn file_size_is_sensible() {
        let dir = tempdir().unwrap();
        let items = numbered(100_000);
        let raw: usize = items
            .iter()
            .map(|(k, v)| k.len() + v.as_ref().map_or(0, Vec::len))
            .sum();
        let path = build(&dir, "s.sst", &items, SsTableOptions::default());
        let size = fs::metadata(&path).unwrap().len() as usize;
        assert!(size > raw && size < raw * 2, "file {size}, data {raw}");
    }

    // Cache wali table: ek block baar-baar padho to disk read sirf ek baar; jawab cache ke bina jaisa hi.
    #[test]
    fn cached_table_reads_each_block_from_disk_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.sst");
        let mut builder = SsTableBuilder::with_options(SsTableOptions {
            block_size: 128,
            bloom_bits_per_key: 10,
        });
        for i in 0..500u32 {
            builder
                .add(
                    format!("key{i:04}").as_bytes(),
                    &Entry::Put(Bytes::from(format!("v{i}"))),
                )
                .unwrap();
        }
        builder.finish(&path).unwrap();
        let cache = Arc::new(BlockCache::new(1 << 20));
        let cached = SsTable::open_cached(&path, Arc::clone(&cache), 7).unwrap();
        let plain = SsTable::open(&path).unwrap();
        for _ in 0..3 {
            for i in (0..500u32).step_by(7) {
                let key = format!("key{i:04}");
                assert_eq!(
                    cached.get(key.as_bytes()).unwrap(),
                    plain.get(key.as_bytes()).unwrap()
                );
            }
        }
        // Teen round ke baad bhi har block disk se kam se kam ek baar, par teen baar nahi.
        assert!(cached.block_reads() <= cached.block_count() as u64);
        assert!(cache.hits() > 0);
        // Range scan bhi wahi data de.
        let a: Vec<_> = cached
            .range(b"key0100", b"key0200")
            .map(|r| r.unwrap())
            .collect();
        let b: Vec<_> = plain
            .range(b"key0100", b"key0200")
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(a, b);
        // Poori table padhna (iter) cache ko nahi bharta.
        let before = cache.size_bytes();
        let n = cached.iter().count();
        assert_eq!(n, 500);
        assert_eq!(cache.size_bytes(), before);
    }
}
