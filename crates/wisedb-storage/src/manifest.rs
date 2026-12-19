//! Manifest: "abhi kaun si SSTable files live hain aur kaun se WAL ab bekaar hain" ka append-only record.
//!
//! KYON: directory mein padi files dekhkar nahi bataya ja sakta ki kaun si SSTable asli hai (crash ke
//! baad adhoori ya bekaar files bhi ho sakti hain). Manifest ek chhota, crc-wala log hai jo har badlav
//! (flush, aage chalkar compaction) ko ek **atomic record** ki tarah likhta hai. Startup par isse replay
//! karke sahi state milti hai.
//!
//! # Record format (little-endian)
//! `crc32 (4B) | len (4B) | payload`. crc `len | payload` par.
//! Payload: `flags (1B) | [min_log (8B)] | [next_file_id (8B)] | add_count (4B) | (id 8B, level 4B)* |
//! remove_count (4B) | (id 8B)*`. `flags` bit0 = min_log hai, bit1 = next_file_id hai.
//!
//! # Replay ke niyam (WAL jaise)
//! Aakhri record adhoora ya bad-crc ho aur uske baad kuch na ho: crash, wahin ruko aur use kaat do.
//! Bad-crc ke baad bhi sahi record ho: beech ki kharabi, `Corruption`.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use crate::codec::{le_u32, Reader};
use crate::error::{Result, StorageError};

// Frame ka header: crc (4) + len (4).
const HEADER_LEN: usize = 8;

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
}

impl VersionEdit {
    // Edit ke payload bytes.
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let flags = u8::from(self.min_log.is_some()) | (u8::from(self.next_file_id.is_some()) << 1);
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
        out
    }

    // Payload bytes se edit. Crc sahi hone ke baad bhi format galat ho to Corruption.
    fn decode(payload: &[u8]) -> Result<Self> {
        let mut r = Reader::new(payload);
        let flags = r.u8()?;
        if flags & !0b11 != 0 {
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
        if !r.is_done() {
            return Err(StorageError::Corruption(
                "manifest record mein faltu bytes".into(),
            ));
        }
        Ok(Self {
            add_tables,
            remove_tables,
            min_log,
            next_file_id,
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
}

impl ManifestState {
    // Ek edit ko state par laagu karo.
    fn apply(&mut self, edit: &VersionEdit) {
        for (id, level) in &edit.add_tables {
            self.tables.insert(*id, *level);
        }
        for id in &edit.remove_tables {
            self.tables.remove(id);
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

/// Manifest file ka writer.
#[derive(Debug)]
pub(crate) struct Manifest {
    // Append mode mein khuli file.
    file: File,
}

impl Manifest {
    /// Manifest kholta hai (na ho to banata hai), replay karta hai, aur aakhir ka adhoora tukda kaat deta hai.
    pub(crate) fn open(path: &Path) -> Result<(Self, ManifestState)> {
        let data = match fs::read(path) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let mut state = ManifestState::default();
        let mut offset = 0usize;
        while offset < data.len() {
            match peek_frame(&data[offset..]) {
                // Bytes kam: aakhri record crash mein adhoora raha.
                None => break,
                Some((total, true)) => {
                    let edit = VersionEdit::decode(&data[offset + HEADER_LEN..offset + total])?;
                    state.apply(&edit);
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
        // Adhoora tukda kaat do, warna naye records uske baad likhe jaate aur wo "beech ki kharabi" ban jaata.
        if (offset as u64) < data.len() as u64 {
            let f = OpenOptions::new().write(true).open(path)?;
            f.set_len(offset as u64)?;
            f.sync_all()?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok((Self { file }, state))
    }

    /// Ek edit likhta hai aur `sync_all` se disk par pakka karta hai. Return hone ke baad edit crash-safe hai.
    pub(crate) fn append(&mut self, edit: &VersionEdit) -> Result<()> {
        self.file.write_all(&encode_frame(edit)?)?;
        // Manifest chhota aur kam badalne wala hai, isliye har edit par fsync sasta hai aur zaroori bhi.
        self.file.sync_all()?;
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
        let path = dir.path().join("MANIFEST");
        {
            let (mut m, s) = Manifest::open(&path).unwrap();
            assert_eq!(s, ManifestState::default());
            m.append(&edit(&[(1, 0), (2, 0)], &[], Some(3), Some(4)))
                .unwrap();
            m.append(&edit(&[(5, 0)], &[1], Some(2), Some(6))).unwrap();
            drop(m);
        }
        let (_, state) = Manifest::open(&path).unwrap();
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
            let (mut m, state) = Manifest::open(&path).unwrap();
            assert_eq!(
                state.tables.keys().copied().collect::<Vec<_>>(),
                vec![1],
                "cut {cut}"
            );
            // File ab pehle record par hi khatam honi chahiye, aur naya append sahi padha jaaye.
            assert_eq!(fs::metadata(&path).unwrap().len() as usize, first.len());
            m.append(&edit(&[(9, 0)], &[], None, None)).unwrap();
            drop(m);
            let (_, again) = Manifest::open(&path).unwrap();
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
            Manifest::open(&path),
            Err(StorageError::Corruption(_))
        ));
    }
}
