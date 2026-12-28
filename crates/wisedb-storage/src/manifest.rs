//! Manifest: "abhi kaun si SSTable files live hain aur kaun se WAL ab bekaar hain" ka append-only record.
//!
//! KYON: directory mein padi files dekhkar nahi bataya ja sakta ki kaun si SSTable asli hai (crash ke
//! baad adhoori ya bekaar files bhi ho sakti hain). Manifest ek chhota, crc-wala log hai jo har badlav
//! (flush, aage chalkar compaction) ko ek **atomic record** ki tarah likhta hai. Startup par isse replay
//! karke sahi state milti hai.
//!
//! # Files
//! - `MANIFEST`: purana (v1) layout: ek hi append-only file. Naya database isi se shuru hota hai.
//! - `CURRENT` + `MANIFEST-NNNNNN`: v2 layout. Jab manifest `max_manifest_bytes` se bada ho jaaye to abhi ki state
//!   ka ek naya manifest likhte hain (`sync_all`), phir `CURRENT` (ek line: file ka naam) ko `tmp + rename` se
//!   atomically badalte hain. Rename hi commit point hai: usse pehle crash = purana manifest, baad = naya.
//! - v2 mein `MANIFEST` sirf ek "version stub" reh jaata hai: purana binary use `Corruption` maan kar band ho jaata
//!   hai. Stub na ho to wo khaali state samajh kar saari SSTables orphan jaan kar **mita deta**.
//!
//! # Record format (little-endian)
//! `crc32 (4B) | len (4B) | payload`. crc `len | payload` par.
//! Payload: `flags (1B) | [min_log (8B)] | [next_file_id (8B)] | add_count (4B) | (id 8B, level 4B)* |
//! remove_count (4B) | (id 8B)*`. `flags` bit0 = min_log hai, bit1 = next_file_id hai.
//! `flags` bit3 (Day 47) = compact pointers: `count (4B) | (level 4B, len 4B, key bytes)*`, remove list ke baad.
//! Ek edit mein pehle remove, phir add laagu hota hai: table ko ek level se doosre mein "khiskana" isi se hota hai.
//! Version header (v2+, `MANIFEST-*` ka pehla record aur stub): payload `0x04 | version (4B)`.
//!
//! # Version 3 (leveled)
//! Level 2+ ya compact pointer wala pehla edit likhne se **pehle** manifest v3 header ke saath naya likha jaata hai,
//! taaki purana binary saaf error de (khiskaayi table ko "hataayi gayi" na samjhe). Sirf L0/L1 wala database v1/v2
//! hi rehta hai.
//!
//! # Version 4 (column families, Day 49-50)
//! `flags` bit4 = family section, compact pointers ke baad:
//! - `count | (family 4B, strategy tag 1B, window_secs 8B, prefix count 4B, (len 4B, bytes)*)*` (family ki paribhasha)
//! - `count | (table id 8B, family 4B, age 8B, time 8B)*` (added tables mein se jo default family ki nahi)
//! - `count | (family 4B, log number 8B)*` (is family ka is se purana WAL data SSTable mein hai)
//! - `count | (family 4B, level 4B, len 4B, key)*` (us family ka compact pointer)
//!
//! Pehla family wala edit likhne se pehle manifest v4 header ke saath naya likha jaata hai. Purane manifest (bit4 nahi)
//! ki saari tables default family ki hain.
//!
//! # Replay ke niyam (WAL jaise)
//! Aakhri record adhoora ya bad-crc ho aur uske baad kuch na ho: crash, wahin ruko aur use kaat do.
//! Bad-crc ke baad bhi sahi record ho: beech ki kharabi, `Corruption`.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::codec::{le_u32, Reader};
use crate::error::{Result, StorageError};
use crate::family::CompactionStrategy;
use crate::fsutil::sync_dir;

// Frame ka header: crc (4) + len (4).
const HEADER_LEN: usize = 8;
// Purane (v1) manifest ka naam; v2 mein yahan stub rehta hai.
const LEGACY_FILE: &str = "MANIFEST";
// Is file mein likha naam hi asli manifest hai (v2).
const CURRENT_FILE: &str = "CURRENT";
// Version header ka pehla byte (purane decoder ke liye anjaan flag, isliye wo saaf error deta hai).
const FLAG_VERSION: u8 = 0b100;
// Edit ke flags mein compact pointers wala bit.
const FLAG_POINTERS: u8 = 0b1000;
// L0/L1 wale database ka rewrite isi version mein (purane binary bhi padh sakein).
const BASE_VERSION: u32 = 2;
// Level 2+ / compact pointers wala format.
const LEVELED_VERSION: u32 = 3;
// Column families wala format. Isse bade version samajh nahi aate.
const FAMILY_VERSION: u32 = 4;
// Edit ke flags mein family section wala bit.
const FLAG_FAMILIES: u8 = 0b1_0000;

/// Ek atomic badlav: kuch tables jodna/hatana, aur "is WAL se pehle ke sab WAL bekaar" batana.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct VersionEdit {
    /// Naye live tables: `(file id, level)`.
    pub add_tables: Vec<(u64, u32)>,
    /// Jo tables ab live nahi hain.
    pub remove_tables: Vec<u64>,
    /// Is id se chhote saare WAL bekaar hain (unka data SSTable mein pahunch chuka hai).
    pub min_log: Option<u64>,
    /// Agla free file id (taaki restart par id dobara use na ho).
    pub next_file_id: Option<u64>,
    /// `(level, key)`: is level mein agli compaction is key ke baad wali file se (round-robin). Default family.
    pub compact_pointers: Vec<(u32, Vec<u8>)>,
    /// Column family wale badlav (Day 49).
    pub families: FamilyEdit,
}

/// Ek family ki paribhasha: id, strategy, aur uske key prefixes (naya likhna purani ko badal deta hai).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FamilyDef {
    /// Family id (1 se).
    pub id: u32,
    /// Compaction strategy.
    pub strategy: CompactionStrategy,
    /// Storage key prefixes jo is family mein jaate hain.
    pub prefixes: Vec<Vec<u8>>,
}

/// Non-default family ki table ki extra jaankari.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TableFamily {
    /// Family id.
    pub family: u32,
    /// Data kitna naya (run ka order).
    pub age: u64,
    /// Disk par kab aaya (unix seconds).
    pub time: u64,
}

/// Edit ka family wala hissa.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FamilyEdit {
    /// Nayi / badli paribhashayein.
    pub defs: Vec<FamilyDef>,
    /// `(table id, jaankari)`.
    pub tables: Vec<(u64, TableFamily)>,
    /// `(family, log number)`: is se chhote WAL ka is family ka data SSTable mein hai. Default (0) bhi.
    pub logs: Vec<(u32, u64)>,
    /// `(family, level, key)` compact pointers.
    pub pointers: Vec<(u32, u32, Vec<u8>)>,
}

impl FamilyEdit {
    fn is_empty(&self) -> bool {
        self.defs.is_empty()
            && self.tables.is_empty()
            && self.logs.is_empty()
            && self.pointers.is_empty()
    }

    // Section ke bytes `out` mein.
    fn encode(&self, out: &mut Vec<u8>) {
        let put_u32 =
            |out: &mut Vec<u8>, v: usize| out.extend_from_slice(&(v as u32).to_le_bytes());
        let put_bytes = |out: &mut Vec<u8>, b: &[u8]| {
            put_u32(out, b.len());
            out.extend_from_slice(b);
        };
        put_u32(out, self.defs.len());
        for def in &self.defs {
            let (tag, window) = def.strategy.to_parts();
            out.extend_from_slice(&def.id.to_le_bytes());
            out.push(tag);
            out.extend_from_slice(&window.to_le_bytes());
            put_u32(out, def.prefixes.len());
            for p in &def.prefixes {
                put_bytes(out, p);
            }
        }
        put_u32(out, self.tables.len());
        for (id, t) in &self.tables {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&t.family.to_le_bytes());
            out.extend_from_slice(&t.age.to_le_bytes());
            out.extend_from_slice(&t.time.to_le_bytes());
        }
        put_u32(out, self.logs.len());
        for (family, log) in &self.logs {
            out.extend_from_slice(&family.to_le_bytes());
            out.extend_from_slice(&log.to_le_bytes());
        }
        put_u32(out, self.pointers.len());
        for (family, level, key) in &self.pointers {
            out.extend_from_slice(&family.to_le_bytes());
            out.extend_from_slice(&level.to_le_bytes());
            put_bytes(out, key);
        }
    }

    // Section padho. Jhoota count `with_capacity` ke bina hi padhne ki error par ruk jaata hai.
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let mut out = Self::default();
        for _ in 0..r.u32()? {
            let id = r.u32()?;
            let tag = r.u8()?;
            let window = r.u64()?;
            let strategy = CompactionStrategy::from_parts(tag, window).ok_or_else(|| {
                StorageError::Corruption("manifest mein anjaani compaction strategy".into())
            })?;
            let mut prefixes = Vec::new();
            for _ in 0..r.u32()? {
                prefixes.push(r.bytes()?.to_vec());
            }
            out.defs.push(FamilyDef {
                id,
                strategy,
                prefixes,
            });
        }
        for _ in 0..r.u32()? {
            let id = r.u64()?;
            let t = TableFamily {
                family: r.u32()?,
                age: r.u64()?,
                time: r.u64()?,
            };
            out.tables.push((id, t));
        }
        for _ in 0..r.u32()? {
            out.logs.push((r.u32()?, r.u64()?));
        }
        for _ in 0..r.u32()? {
            let (family, level) = (r.u32()?, r.u32()?);
            out.pointers.push((family, level, r.bytes()?.to_vec()));
        }
        Ok(out)
    }
}

impl VersionEdit {
    // Is edit ko likhne ke liye manifest kam se kam kis version ka ho.
    fn needs_version(&self) -> u32 {
        if !self.families.is_empty() {
            FAMILY_VERSION
        } else if !self.compact_pointers.is_empty()
            || self.add_tables.iter().any(|&(_, level)| level > 1)
        {
            LEVELED_VERSION
        } else {
            1
        }
    }

    // Edit ke payload bytes.
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut flags =
            u8::from(self.min_log.is_some()) | (u8::from(self.next_file_id.is_some()) << 1);
        // Pointer na ho to bit nahi: purane jaisa hi byte-for-byte record.
        if !self.compact_pointers.is_empty() {
            flags |= FLAG_POINTERS;
        }
        if !self.families.is_empty() {
            flags |= FLAG_FAMILIES;
        }
        out.push(flags);
        if let Some(v) = self.min_log {
            out.extend_from_slice(&v.to_le_bytes());
        }
        if let Some(v) = self.next_file_id {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(self.add_tables.len() as u32).to_le_bytes());
        for (id, level) in &self.add_tables {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&level.to_le_bytes());
        }
        out.extend_from_slice(&(self.remove_tables.len() as u32).to_le_bytes());
        for id in &self.remove_tables {
            out.extend_from_slice(&id.to_le_bytes());
        }
        if !self.compact_pointers.is_empty() {
            out.extend_from_slice(&(self.compact_pointers.len() as u32).to_le_bytes());
            for (level, key) in &self.compact_pointers {
                out.extend_from_slice(&level.to_le_bytes());
                // Key: lambai + bytes.
                out.extend_from_slice(&(key.len() as u32).to_le_bytes());
                out.extend_from_slice(key);
            }
        }
        if !self.families.is_empty() {
            self.families.encode(&mut out);
        }
        out
    }

    // Payload bytes se edit. Crc sahi hone ke baad bhi format galat ho to Corruption.
    fn decode(payload: &[u8]) -> Result<Self> {
        let mut r = Reader::new(payload);
        let flags = r.u8()?;
        if flags & !(0b11 | FLAG_POINTERS | FLAG_FAMILIES) != 0 {
            return Err(StorageError::Corruption("manifest flags galat hain".into()));
        }
        let min_log = if flags & 1 != 0 { Some(r.u64()?) } else { None };
        let next_file_id = if flags & 2 != 0 { Some(r.u64()?) } else { None };
        // Count se bade allocation se bachne ke liye bytes se mel khao (har add record 12 bytes ka).
        let add_count = r.u32()? as usize;
        if add_count > r.remaining() / 12 {
            return Err(StorageError::Corruption(
                "manifest add count galat hai".into(),
            ));
        }
        let mut add_tables = Vec::with_capacity(add_count);
        for _ in 0..add_count {
            add_tables.push((r.u64()?, r.u32()?));
        }
        let remove_count = r.u32()? as usize;
        if remove_count > r.remaining() / 8 {
            return Err(StorageError::Corruption(
                "manifest remove count galat hai".into(),
            ));
        }
        let mut remove_tables = Vec::with_capacity(remove_count);
        for _ in 0..remove_count {
            remove_tables.push(r.u64()?);
        }
        let mut compact_pointers = Vec::new();
        if flags & FLAG_POINTERS != 0 {
            let count = r.u32()?;
            // `with_capacity` nahi: jhoota count pehle hi `u32()` error par ruk jaata hai.
            for _ in 0..count {
                let level = r.u32()?;
                compact_pointers.push((level, r.bytes()?.to_vec()));
            }
        }
        let families = if flags & FLAG_FAMILIES != 0 {
            FamilyEdit::decode(&mut r)?
        } else {
            FamilyEdit::default()
        };
        if !r.is_done() {
            return Err(StorageError::Corruption(
                "manifest record mein faltu bytes".into(),
            ));
        }
        Ok(Self {
            families,
            add_tables,
            remove_tables,
            min_log,
            next_file_id,
            compact_pointers,
        })
    }
}

/// Saare edits replay karne ke baad ki state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ManifestState {
    /// Live tables: file id -> level.
    pub tables: BTreeMap<u64, u32>,
    /// Is id se chhote WAL bekaar hain.
    pub min_log: u64,
    /// Agla free file id.
    pub next_file_id: u64,
    /// Level -> pichhli compaction ki aakhri key (round-robin). Default family.
    pub compact_pointers: BTreeMap<u32, Vec<u8>>,
    /// Non-default families (id -> paribhasha).
    pub families: BTreeMap<u32, FamilyDef>,
    /// Non-default family ki tables (file id -> jaankari). Jo yahan nahi wo default ki.
    pub table_families: BTreeMap<u64, TableFamily>,
    /// Family -> log number. Na ho to `min_log` hi seema.
    pub family_logs: BTreeMap<u32, u64>,
    /// (family, level) -> compact pointer.
    pub family_pointers: BTreeMap<(u32, u32), Vec<u8>>,
}

impl ManifestState {
    // Ek edit ko state par laagu karo.
    fn apply(&mut self, edit: &VersionEdit) {
        // Pehle remove, phir add: ek hi id dono mein ho to matlab "level badla" (purane edits mein aisa nahi hota).
        for id in &edit.remove_tables {
            self.tables.remove(id);
            self.table_families.remove(id);
        }
        for (id, level) in &edit.add_tables {
            self.tables.insert(*id, *level);
        }
        for (level, key) in &edit.compact_pointers {
            self.compact_pointers.insert(*level, key.clone());
        }
        for def in &edit.families.defs {
            self.families.insert(def.id, def.clone());
        }
        for (id, t) in &edit.families.tables {
            self.table_families.insert(*id, *t);
        }
        for (family, log) in &edit.families.logs {
            let slot = self.family_logs.entry(*family).or_insert(0);
            *slot = (*slot).max(*log);
        }
        for (family, level, key) in &edit.families.pointers {
            self.family_pointers.insert((*family, *level), key.clone());
        }
        // max: ye number kabhi peeche nahi jaane chahiye.
        if let Some(v) = edit.min_log {
            self.min_log = self.min_log.max(v);
        }
        if let Some(v) = edit.next_file_id {
            self.next_file_id = self.next_file_id.max(v);
        }
    }
}

// Ek edit ko frame (`crc | len | payload`) mein badlo.
fn encode_frame(edit: &VersionEdit) -> Result<Vec<u8>> {
    let payload = edit.encode();
    let len = u32::try_from(payload.len()).map_err(|_| {
        StorageError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "manifest edit bahut bada",
        ))
    })?;
    let mut frame = Vec::with_capacity(HEADER_LEN + payload.len());
    frame.extend_from_slice(&[0u8; 4]);
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&payload);
    let crc = crc32fast::hash(&frame[4..]);
    frame[0..4].copy_from_slice(&crc.to_le_bytes());
    Ok(frame)
}

// Frame ka nateeja: (record ki total length, crc sahi hai ya nahi), ya None agar bytes poore nahi.
fn peek_frame(buf: &[u8]) -> Option<(usize, bool)> {
    if buf.len() < HEADER_LEN {
        return None;
    }
    let total = HEADER_LEN.checked_add(le_u32(&buf[4..8]) as usize)?;
    if buf.len() < total {
        return None;
    }
    Some((total, crc32fast::hash(&buf[4..total]) == le_u32(&buf[0..4])))
}

// Version header record.
fn version_frame(version: u32) -> Vec<u8> {
    let mut payload = vec![FLAG_VERSION];
    payload.extend_from_slice(&version.to_le_bytes());
    let mut frame = vec![0u8; 4];
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(&payload);
    let crc = crc32fast::hash(&frame[4..]);
    frame[0..4].copy_from_slice(&crc.to_le_bytes());
    frame
}

// "MANIFEST-000007" -> 7. Sirf yahi shakal maanya hai (CURRENT mein koi raasta/`..` nahi chal sakta).
fn parse_generation(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("MANIFEST-")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn manifest_name(generation: u64) -> String {
    format!("MANIFEST-{generation:06}")
}

// File ko `tmp + sync + rename` se atomically badlo (directory sync caller karta hai).
fn replace_file(path: &Path, data: &[u8]) -> io::Result<()> {
    // `.tmp` ant mein: crash mein bacha ho to startup par Db ki safai hata deti hai.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = File::create(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    // Windows par bhi `rename` maujooda file ko badal deta hai.
    fs::rename(&tmp, path)
}

// `data` ke records `state` par chalao. Return: sahi records ki byte length. `header` = padha hua version header
// (na ho to `None`).
fn replay(data: &[u8], state: &mut ManifestState, header: &mut Option<u32>) -> Result<usize> {
    let mut offset = 0usize;
    while offset < data.len() {
        match peek_frame(&data[offset..]) {
            // Bytes kam: aakhri record crash mein adhoora raha.
            None => break,
            Some((total, true)) => {
                let payload = &data[offset + HEADER_LEN..offset + total];
                if payload.first() == Some(&FLAG_VERSION) {
                    let mut r = Reader::new(&payload[1..]);
                    let version = r.u32()?;
                    // Aage ke version ko andaaze se padhna khatarnak hai.
                    let known = (BASE_VERSION..=FAMILY_VERSION).contains(&version);
                    if offset != 0 || !known || !r.is_done() {
                        return Err(StorageError::Corruption(format!(
                            "manifest version {version} samajh nahi aata (ya galat jagah)"
                        )));
                    }
                    *header = Some(version);
                } else {
                    state.apply(&VersionEdit::decode(payload)?);
                }
                offset += total;
            }
            Some((total, false)) => {
                // Bad crc: agar iske baad bhi sahi record hai to ye beech ki kharabi hai.
                let next = offset + total;
                if next < data.len() && matches!(peek_frame(&data[next..]), Some((_, true))) {
                    return Err(StorageError::Corruption(format!(
                        "manifest offset {offset} par crc galat hai, par uske baad sahi records hain"
                    )));
                }
                break;
            }
        }
    }
    Ok(offset)
}

/// Manifest file ka writer.
#[derive(Debug)]
pub(crate) struct Manifest {
    dir: PathBuf,
    // Append mode mein khuli file (legacy `MANIFEST` ya `MANIFEST-N`).
    file: File,
    // Ab tak ki replayed + appended state: rewrite isi ka snapshot likhta hai.
    state: ManifestState,
    // 0 = legacy layout, warna `MANIFEST-N` ka N.
    generation: u64,
    // Abhi ki file ka format version (legacy = 1).
    version: u32,
    // Abhi ki file ka size.
    size: u64,
    // Isse bada hote hi rewrite (0 = kabhi nahi).
    limit: u64,
    // Pichhle rewrite ke snapshot ka size: snapshot hi limit se bada ho to har edit par rewrite na chale.
    snapshot_size: u64,
    // Commit ke baad wali fail: `state` aur disk ka manifest ab mel nahi khaate, isliye dobara open tak koi edit nahi.
    failed: bool,
    // Sirf tests: rewrite ko kisi kadam par "crash" karwana.
    #[cfg(test)]
    crash_at: Option<CrashPoint>,
}

/// Rewrite ke kadam jahan test "crash" kar sakta hai.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CrashPoint {
    /// Naya manifest aadha likha.
    HalfWritten,
    /// Naya manifest poora, `CURRENT` abhi purana.
    BeforeCurrent,
    /// `CURRENT` badal gaya, stub aur purani file ki safai baaki.
    AfterCurrent,
}

impl Manifest {
    /// `dir` ka manifest kholta hai (na ho to banata hai), replay karta hai, aur aakhir ka adhoora tukda kaat deta hai.
    pub(crate) fn open(dir: &Path) -> Result<(Self, ManifestState)> {
        // CURRENT hai to v2, warna legacy.
        let generation = match fs::read_to_string(dir.join(CURRENT_FILE)) {
            Ok(text) => parse_generation(text.trim_end()).ok_or_else(|| {
                StorageError::Corruption(format!("CURRENT mein galat naam: {text:?}"))
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };
        let path = if generation == 0 {
            dir.join(LEGACY_FILE)
        } else {
            dir.join(manifest_name(generation))
        };
        let data = match fs::read(&path) {
            Ok(d) => d,
            // Sirf legacy file ka na hona theek hai (naya database). CURRENT jise dikhaye wo gayab = data khatre mein.
            Err(e) if e.kind() == io::ErrorKind::NotFound && generation == 0 => {
                if Self::has_generations(dir)? {
                    return Err(StorageError::Corruption(
                        "MANIFEST-* maujood hai par CURRENT aur MANIFEST dono gayab".into(),
                    ));
                }
                Vec::new()
            }
            Err(e) => {
                return Err(StorageError::Corruption(format!(
                    "{} padh nahi paaye: {e}",
                    path.display()
                )))
            }
        };
        let mut state = ManifestState::default();
        let mut header = None;
        let offset = replay(&data, &mut state, &mut header)?;
        if generation == 0 && header.is_some() {
            return Err(StorageError::Corruption(
                "MANIFEST v2 stub hai par CURRENT gayab hai".into(),
            ));
        }
        if generation != 0 && header.is_none() {
            return Err(StorageError::Corruption(format!(
                "{} mein version header nahi (khaali ya kharab file)",
                path.display()
            )));
        }
        // Adhoora tukda kaat do, warna naye records uske baad likhe jaate aur wo "beech ki kharabi" ban jaata.
        if (offset as u64) < data.len() as u64 {
            let f = OpenOptions::new().write(true).open(&path)?;
            f.set_len(offset as u64)?;
            f.sync_all()?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let manifest = Self {
            dir: dir.to_path_buf(),
            file,
            state: state.clone(),
            generation,
            version: header.unwrap_or(1),
            size: offset as u64,
            limit: 0,
            snapshot_size: 0,
            failed: false,
            #[cfg(test)]
            crash_at: None,
        };
        // Adhoore rewrite ki safai.
        manifest.cleanup()?;
        Ok((manifest, state))
    }

    /// Family `id` ke prefixes.
    pub(crate) fn family_prefixes(&self, id: u32) -> Vec<Vec<u8>> {
        self.state
            .families
            .get(&id)
            .map(|d| d.prefixes.clone())
            .unwrap_or_default()
    }

    /// Saare (prefix, family) routes.
    pub(crate) fn routes(&self) -> Vec<(Vec<u8>, u32)> {
        self.state
            .families
            .values()
            .flat_map(|d| d.prefixes.iter().map(|p| (p.clone(), d.id)))
            .collect()
    }

    /// Rewrite ki seema (bytes); 0 = band.
    pub(crate) fn set_limit(&mut self, limit: u64) {
        self.limit = limit;
    }

    /// Sirf tests: agla rewrite `point` par ruk kar `Err` de (jaise wahin crash hua).
    #[cfg(test)]
    pub(crate) fn crash_next_rewrite(&mut self, point: CrashPoint) {
        self.crash_at = Some(point);
    }

    /// Ek edit likhta hai aur `sync_all` se disk par pakka karta hai. Return hone ke baad edit crash-safe hai.
    /// `Ok(true)` = is edit ke baad manifest naya (chhota) likha gaya.
    pub(crate) fn append(&mut self, edit: &VersionEdit) -> Result<bool> {
        self.check_usable()?;
        // Pehla leveled / family edit: pehle naye version header wala manifest. Na ban paaye to edit likhna hi nahi.
        let need = edit.needs_version();
        let upgraded = need >= LEVELED_VERSION && self.version < need;
        if upgraded && !self.rewrite(need)? {
            return Err(io::Error::other("manifest ko naye version mein badal nahi paaye").into());
        }
        let frame = encode_frame(edit)?;
        self.file.write_all(&frame)?;
        // Manifest chhota aur kam badalne wala hai, isliye har edit par fsync sasta hai aur zaroori bhi.
        self.file.sync_all()?;
        self.state.apply(edit);
        self.size += frame.len() as u64;
        // Seema paar (aur pichhle snapshot se kam se kam dugna) to chhota karo.
        if self.limit == 0 || self.size <= self.limit.max(2 * self.snapshot_size) {
            return Ok(upgraded);
        }
        // Version kabhi neeche nahi jaata.
        let version = self.version.max(BASE_VERSION);
        Ok(self.rewrite(version)? || upgraded)
    }

    /// Abhi ki poori state (checkpoint ke liye).
    pub(crate) fn state(&self) -> &ManifestState {
        &self.state
    }

    /// Poori state ek jhatke mein `state` se badlo (checkpoint install). Commit point `CURRENT` ka rename hai.
    ///
    /// `Ok(false)` = commit se pehle hi fail: purana manifest waisa hi chalta rahega. `Err` = rename ke baad ki gadbad:
    /// disk par naya data ho sakta hai, isliye caller fail-stop kare.
    pub(crate) fn replace(&mut self, state: ManifestState) -> Result<bool> {
        self.check_usable()?;
        let old = std::mem::replace(&mut self.state, state);
        let version = self
            .version
            .max(self.snapshot_edit().needs_version())
            .max(BASE_VERSION);
        let done = self.rewrite(version);
        if !matches!(done, Ok(true)) {
            self.state = old;
        }
        done
    }

    fn check_usable(&self) -> Result<()> {
        if self.failed {
            return Err(
                io::Error::other("manifest commit fail hua tha; database dobara kholo").into(),
            );
        }
        Ok(())
    }

    // Abhi ki state ek edit ke roop mein.
    fn snapshot_edit(&self) -> VersionEdit {
        VersionEdit {
            add_tables: self.state.tables.iter().map(|(&i, &l)| (i, l)).collect(),
            remove_tables: Vec::new(),
            min_log: Some(self.state.min_log),
            next_file_id: Some(self.state.next_file_id),
            compact_pointers: self
                .state
                .compact_pointers
                .iter()
                .map(|(&level, key)| (level, key.clone()))
                .collect(),
            families: FamilyEdit {
                defs: self.state.families.values().cloned().collect(),
                tables: self
                    .state
                    .table_families
                    .iter()
                    .map(|(&id, &t)| (id, t))
                    .collect(),
                logs: self
                    .state
                    .family_logs
                    .iter()
                    .map(|(&f, &l)| (f, l))
                    .collect(),
                pointers: self
                    .state
                    .family_pointers
                    .iter()
                    .map(|(&(f, l), key)| (f, l, key.clone()))
                    .collect(),
            },
        }
    }

    // Naya `MANIFEST-N` + `CURRENT` atomically. `CURRENT` ke rename se pehle ki fail koi nuksaan nahi karti (purana
    // manifest chalta rehta hai, edit pehle se pakka hai), isliye `Ok(false)`.
    fn rewrite(&mut self, version: u32) -> Result<bool> {
        let generation = self.generation + 1;
        let path = self.dir.join(manifest_name(generation));
        let mut data = version_frame(version);
        data.extend_from_slice(&encode_frame(&self.snapshot_edit())?);
        let file = match self.prepare(&path, &data, generation) {
            Ok(file) => file,
            Err(e) => {
                // Test "crash" mein files waisi hi chhodni hain.
                #[cfg(test)]
                if self.crash_at.is_some() {
                    return Err(e.into());
                }
                tracing::warn!(error = %e, "manifest rewrite fail hua, purana hi chalega");
                let _ = fs::remove_file(&path);
                return Ok(false);
            }
        };
        // Commit ho chuka: aage ke edits naye manifest mein hi jaane chahiye.
        self.file = file;
        self.generation = generation;
        self.version = version;
        self.size = data.len() as u64;
        self.snapshot_size = self.size;
        // Rename disk par pakka (unix; Windows par no-op). Fail = pata nahi kaunsa CURRENT bachega: caller fail-stop kare.
        // Tab tak `failed` rehta hai: background compaction bhi naye manifest mein purani state se kuch na likhe.
        self.failed = true;
        sync_dir(&self.dir)?;
        #[cfg(test)]
        if self.crash_at == Some(CrashPoint::AfterCurrent) {
            return Err(io::Error::other("test crash: AfterCurrent").into());
        }
        self.failed = false;
        // Safai fail ho to agle open par dobara hogi.
        if let Err(e) = self.cleanup() {
            tracing::warn!(error = %e, "purane manifest ki safai fail hui");
        }
        tracing::info!(generation, bytes = self.size, "manifest naya likha gaya");
        Ok(true)
    }

    // Rewrite ka commit se pehle wala hissa: naya manifest likho, phir CURRENT badlo.
    fn prepare(&mut self, path: &Path, data: &[u8], generation: u64) -> io::Result<File> {
        let mut file = File::create(path)?;
        #[cfg(test)]
        if self.crash_at == Some(CrashPoint::HalfWritten) {
            file.write_all(&data[..data.len() / 2])?;
            return Err(io::Error::other("test crash: HalfWritten"));
        }
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        // Nayi file ki directory entry CURRENT se pehle pakki honi chahiye.
        sync_dir(&self.dir)?;
        #[cfg(test)]
        if self.crash_at == Some(CrashPoint::BeforeCurrent) {
            return Err(io::Error::other("test crash: BeforeCurrent"));
        }
        // Append handle rename se pehle khol lo, taaki commit ke baad koi fail hone wala kadam na bache.
        let file = OpenOptions::new().append(true).open(path)?;
        replace_file(
            &self.dir.join(CURRENT_FILE),
            format!("{}\n", manifest_name(generation)).as_bytes(),
        )?;
        Ok(file)
    }

    fn has_generations(dir: &Path) -> Result<bool> {
        for entry in fs::read_dir(dir)? {
            if parse_generation(&entry?.file_name().to_string_lossy()).is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Jo `MANIFEST-*` live nahi unhe hatao; v2 mein legacy `MANIFEST` ko stub banao.
    fn cleanup(&self) -> Result<()> {
        for entry in fs::read_dir(&self.dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if parse_generation(&name).is_some_and(|g| g != self.generation) {
                let _ = fs::remove_file(self.dir.join(name));
            }
        }
        if self.generation != 0 {
            let legacy = self.dir.join(LEGACY_FILE);
            let stub = version_frame(self.version);
            if fs::read(&legacy).ok().as_deref() != Some(&stub[..]) {
                replace_file(&legacy, &stub)?;
                sync_dir(&self.dir)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn edit(
        add: &[(u64, u32)],
        remove: &[u64],
        min_log: Option<u64>,
        next: Option<u64>,
    ) -> VersionEdit {
        VersionEdit {
            add_tables: add.to_vec(),
            remove_tables: remove.to_vec(),
            min_log,
            next_file_id: next,
            compact_pointers: Vec::new(),
            families: FamilyEdit::default(),
        }
    }

    // Har tarah ke edit ka encode -> decode.
    #[test]
    fn edit_roundtrip() {
        for e in [
            VersionEdit::default(),
            edit(&[(1, 0)], &[], None, None),
            edit(&[(5, 0), (6, 1)], &[1, 2, 3], Some(9), Some(10)),
            edit(&[], &[], Some(u64::MAX), None),
        ] {
            assert_eq!(VersionEdit::decode(&e.encode()).unwrap(), e);
        }
    }

    // Jhoote counts bade allocation ya panic na karein.
    #[test]
    fn decode_rejects_hostile_payloads() {
        // flags ke anjaan bits.
        assert!(VersionEdit::decode(&[0b100]).is_err());
        // add_count = u32::MAX par bytes nahi.
        let mut p = vec![0u8];
        p.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(VersionEdit::decode(&p).is_err());
        // Khaali payload aur faltu bytes.
        assert!(VersionEdit::decode(&[]).is_err());
        let mut ok = VersionEdit::default().encode();
        ok.push(0);
        assert!(VersionEdit::decode(&ok).is_err());
    }

    // Likho, band karo, dobara kholo: state wahi.
    #[test]
    fn state_survives_reopen() {
        let dir = tempdir().unwrap();
        {
            let (mut m, s) = Manifest::open(dir.path()).unwrap();
            assert_eq!(s, ManifestState::default());
            m.append(&edit(&[(1, 0), (2, 0)], &[], Some(3), Some(4)))
                .unwrap();
            m.append(&edit(&[(5, 0)], &[1], Some(2), Some(6))).unwrap();
            drop(m);
        }
        let (_, state) = Manifest::open(dir.path()).unwrap();
        assert_eq!(state.tables.keys().copied().collect::<Vec<_>>(), vec![2, 5]);
        // min_log aur next_file_id kabhi peeche nahi jaate (2 < 3).
        assert_eq!(state.min_log, 3);
        assert_eq!(state.next_file_id, 6);
    }

    // Aakhri record kahin se bhi kata ho: pehle wala bacha rahe aur file saaf ho jaaye.
    #[test]
    fn torn_tail_is_dropped_at_every_cut() {
        let first = encode_frame(&edit(&[(1, 0)], &[], Some(1), Some(2))).unwrap();
        let second = encode_frame(&edit(&[(2, 0)], &[], Some(2), Some(3))).unwrap();
        let mut full = first.clone();
        full.extend_from_slice(&second);
        let dir = tempdir().unwrap();
        let path = dir.path().join("MANIFEST");
        for cut in first.len()..full.len() {
            fs::write(&path, &full[..cut]).unwrap();
            let (mut m, state) = Manifest::open(dir.path()).unwrap();
            assert_eq!(
                state.tables.keys().copied().collect::<Vec<_>>(),
                vec![1],
                "cut {cut}"
            );
            // File ab pehle record par hi khatam honi chahiye, aur naya append sahi padha jaaye.
            assert_eq!(fs::metadata(&path).unwrap().len() as usize, first.len());
            m.append(&edit(&[(9, 0)], &[], None, None)).unwrap();
            drop(m);
            let (_, again) = Manifest::open(dir.path()).unwrap();
            assert_eq!(again.tables.keys().copied().collect::<Vec<_>>(), vec![1, 9]);
        }
    }

    // Beech ka record kharab: Corruption.
    #[test]
    fn mid_file_corruption_is_an_error() {
        let a = encode_frame(&edit(&[(1, 0)], &[], None, None)).unwrap();
        let b = encode_frame(&edit(&[(2, 0)], &[], None, None)).unwrap();
        let c = encode_frame(&edit(&[(3, 0)], &[], None, None)).unwrap();
        let mut data = [a.clone(), b, c].concat();
        data[a.len() + HEADER_LEN] ^= 0xFF;
        let dir = tempdir().unwrap();
        let path = dir.path().join("MANIFEST");
        fs::write(&path, data).unwrap();
        assert!(matches!(
            Manifest::open(dir.path()),
            Err(StorageError::Corruption(_))
        ));
    }

    // Purane (v1) format ke bytes haath se (naya encoder use kiye bina): aaj ka code unhe padhe, aur rewrite ke baad bhi
    // wahi state de.
    #[test]
    fn old_v1_manifest_is_read_and_upgraded_on_rewrite() {
        // flags=3 (min_log + next), min_log=3, next=7, 2 adds (1@L0, 2@L1), 0 removes.
        let mut payload = vec![3u8];
        payload.extend_from_slice(&3u64.to_le_bytes());
        payload.extend_from_slice(&7u64.to_le_bytes());
        payload.extend_from_slice(&2u32.to_le_bytes());
        for (id, level) in [(1u64, 0u32), (2, 1)] {
            payload.extend_from_slice(&id.to_le_bytes());
            payload.extend_from_slice(&level.to_le_bytes());
        }
        payload.extend_from_slice(&0u32.to_le_bytes());
        let mut body = (payload.len() as u32).to_le_bytes().to_vec();
        body.extend_from_slice(&payload);
        let mut old = crc32fast::hash(&body).to_le_bytes().to_vec();
        old.extend_from_slice(&body);

        let dir = tempdir().unwrap();
        fs::write(dir.path().join("MANIFEST"), &old).unwrap();
        let (mut m, state) = Manifest::open(dir.path()).unwrap();
        assert_eq!(
            state.tables.clone().into_iter().collect::<Vec<_>>(),
            vec![(1, 0), (2, 1)]
        );
        assert_eq!((state.min_log, state.next_file_id), (3, 7));
        // Sirf padhne se layout nahi badalta.
        assert!(!dir.path().join("CURRENT").exists());
        // Chhoti seema: agla edit rewrite karwaye.
        m.set_limit(1);
        assert!(m.append(&edit(&[(9, 0)], &[1], None, Some(10))).unwrap());
        drop(m);
        let (_, again) = Manifest::open(dir.path()).unwrap();
        assert_eq!(
            again.tables.into_iter().collect::<Vec<_>>(),
            vec![(2, 1), (9, 0)]
        );
        assert_eq!((again.min_log, again.next_file_id), (3, 10));
        // Legacy file ab stub hai: purana decoder ise khaali state nahi, error maanta hai.
        let stub = fs::read(dir.path().join("MANIFEST")).unwrap();
        // L0/L1 wala database v2 hi rehta hai (purane binary padh sakein).
        assert_eq!(stub, version_frame(BASE_VERSION), "MANIFEST stub nahi bana");
        assert!(VersionEdit::decode(&stub[HEADER_LEN..]).is_err());
    }

    // Har edit par seema paar: file chhoti rehti hai, ek hi MANIFEST-N bachta hai, state sahi.
    #[test]
    fn rewrite_keeps_the_manifest_small() {
        let dir = tempdir().unwrap();
        let (mut m, _) = Manifest::open(dir.path()).unwrap();
        m.set_limit(512);
        let mut rewrites = 0;
        for i in 1..=200u64 {
            // Har baar ek jodo, pichhla hatao: live state hamesha chhoti.
            let e = edit(&[(i, 0)], &[i.wrapping_sub(1)], Some(i), Some(i + 1));
            rewrites += u64::from(m.append(&e).unwrap());
        }
        assert!(rewrites > 3, "{rewrites}");
        assert!(m.size <= 1024, "size {}", m.size);
        let generations: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| parse_generation(n).is_some())
            .collect();
        assert_eq!(generations, vec![manifest_name(m.generation)]);
        drop(m);
        let (_, state) = Manifest::open(dir.path()).unwrap();
        assert_eq!(state.tables.keys().copied().collect::<Vec<_>>(), vec![200]);
        assert_eq!((state.min_log, state.next_file_id), (200, 201));
    }

    // Rewrite ke har kadam par crash: dobara kholne par wahi state, aur aage likhna bhi chale. Pehli baar
    // (legacy -> v2) aur agli baar (v2 -> v2) dono.
    #[test]
    fn crash_during_rewrite_leaves_a_readable_manifest() {
        for point in [
            CrashPoint::HalfWritten,
            CrashPoint::BeforeCurrent,
            CrashPoint::AfterCurrent,
        ] {
            for already_v2 in [false, true] {
                let dir = tempdir().unwrap();
                let (mut m, _) = Manifest::open(dir.path()).unwrap();
                if already_v2 {
                    m.set_limit(1);
                    assert!(m.append(&edit(&[(1, 0)], &[], None, Some(2))).unwrap());
                    // Snapshot-size wali hysteresis hata do, taaki agla edit phir rewrite kare.
                    m.snapshot_size = 0;
                } else {
                    m.append(&edit(&[(1, 0)], &[], None, Some(2))).unwrap();
                }
                m.set_limit(1);
                m.crash_next_rewrite(point);
                assert!(m.append(&edit(&[(2, 0)], &[], None, Some(3))).is_err());
                drop(m);
                let what = format!("{point:?} already_v2={already_v2}");
                let (mut m, state) = Manifest::open(dir.path()).expect(&what);
                assert_eq!(
                    state.tables.keys().copied().collect::<Vec<_>>(),
                    vec![1, 2],
                    "{what}"
                );
                m.append(&edit(&[(3, 0)], &[], None, None)).unwrap();
                drop(m);
                let (_, again) = Manifest::open(dir.path()).expect(&what);
                assert_eq!(again.tables.len(), 3, "{what}");
            }
        }
    }

    // Level 2+ / compact pointer wala pehla edit: manifest pehle v3 banta hai; move (remove + add same id) aur pointer
    // reopen aur agle rewrite ke baad bhi wahi. Purane v1 aur v2 dono se.
    #[test]
    fn first_leveled_edit_upgrades_to_v3() {
        for already_v2 in [false, true] {
            let dir = tempdir().unwrap();
            let (mut m, _) = Manifest::open(dir.path()).unwrap();
            if already_v2 {
                m.set_limit(1);
                assert!(m.append(&edit(&[(1, 1)], &[], None, Some(2))).unwrap());
                m.set_limit(0);
            } else {
                m.append(&edit(&[(1, 1)], &[], None, Some(2))).unwrap();
            }
            drop(m);
            // v1/v2 database aaj ke code se khulta hai.
            let (mut m, state) = Manifest::open(dir.path()).unwrap();
            assert!(m.version < LEVELED_VERSION && state.compact_pointers.is_empty());
            let mut moved = edit(&[(1, 2)], &[1], None, None);
            moved.compact_pointers = vec![(1, b"kuch".to_vec())];
            assert!(m.append(&moved).unwrap(), "upgrade rewrite nahi hua");
            drop(m);
            let stub = fs::read(dir.path().join("MANIFEST")).unwrap();
            assert_eq!(stub, version_frame(LEVELED_VERSION), "v2={already_v2}");
            let (mut m, state) = Manifest::open(dir.path()).unwrap();
            assert_eq!(m.version, LEVELED_VERSION);
            assert_eq!(
                state.tables.clone().into_iter().collect::<Vec<_>>(),
                [(1, 2)]
            );
            assert_eq!(state.compact_pointers[&1], b"kuch");
            // Size-limit wala rewrite snapshot mein pointer rakhe aur version na ghataye.
            m.set_limit(1);
            m.snapshot_size = 0;
            assert!(m.append(&edit(&[], &[], Some(1), None)).unwrap());
            drop(m);
            let (m, again) = Manifest::open(dir.path()).unwrap();
            assert_eq!(m.version, LEVELED_VERSION);
            assert_eq!(again.compact_pointers[&1], b"kuch");
            assert_eq!(again.tables, state.tables);
        }
    }

    // Upgrade ke beech crash: edit nahi likha gaya, purani state poori.
    #[test]
    fn crash_during_v3_upgrade_keeps_the_old_state() {
        for point in [
            CrashPoint::HalfWritten,
            CrashPoint::BeforeCurrent,
            CrashPoint::AfterCurrent,
        ] {
            let dir = tempdir().unwrap();
            let (mut m, _) = Manifest::open(dir.path()).unwrap();
            m.append(&edit(&[(1, 1)], &[], None, Some(2))).unwrap();
            m.crash_next_rewrite(point);
            assert!(m.append(&edit(&[(1, 2)], &[1], None, None)).is_err());
            drop(m);
            let (_, state) = Manifest::open(dir.path()).unwrap();
            assert_eq!(
                state.tables.into_iter().collect::<Vec<_>>(),
                [(1, 1)],
                "{point:?}"
            );
        }
    }

    // CURRENT gayab/kharab ya jis file ko wo dikhaye wo khaali: khaali state nahi, saaf Corruption.
    #[test]
    fn broken_current_is_an_error_not_an_empty_database() {
        let dir = tempdir().unwrap();
        let (mut m, _) = Manifest::open(dir.path()).unwrap();
        m.set_limit(1);
        m.append(&edit(&[(1, 0)], &[], None, Some(2))).unwrap();
        drop(m);
        let current = dir.path().join("CURRENT");
        let name = fs::read_to_string(&current).unwrap();
        let is_corrupt = || matches!(Manifest::open(dir.path()), Err(StorageError::Corruption(_)));
        fs::remove_file(&current).unwrap();
        assert!(is_corrupt(), "CURRENT gayab");
        fs::write(&current, "../MANIFEST").unwrap();
        assert!(is_corrupt(), "galat naam");
        fs::write(&current, &name).unwrap();
        fs::write(dir.path().join(name.trim_end()), b"").unwrap();
        assert!(is_corrupt(), "khaali manifest");
        fs::remove_file(dir.path().join(name.trim_end())).unwrap();
        assert!(is_corrupt(), "manifest gayab");
    }
}
