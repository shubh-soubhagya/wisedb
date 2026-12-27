//! Write-Ahead Log (WAL): pehle disk par log likho, phir MemTable mein daalo.
//!
//! KYON: MemTable RAM mein hai, crash par sab ud jaata hai. Agar har write pehle
//! disk ki ek append-only file (log) mein likh di jaaye, to crash ke baad us log ko
//! shuru se dobara chala kar (replay) MemTable wapas bana sakte hain.
//!
//! # Record format (saare numbers little-endian)
//!
//! ```text
//! | crc32 (4B) | len (4B) | type (1B) | payload (len bytes) |
//!
//! type 1 = Put:    key_len (4B) | key | val_len (4B) | val
//! type 2 = Delete: key_len (4B) | key
//! type 3 = Batch:  op_count (4B) | har op: type (1B: 1 ya 2) | us type ka payload
//! ```
//!
//! - `len` sirf payload ki length hai (header ke 9 bytes isme nahi aate).
//! - `crc32` `len`, `type` aur `payload` teeno par nikala jaata hai, crc ke apne 4 bytes par nahi.
//!
//! # Batch atomicity
//!
//! Poora batch **ek hi record** hai aur uska **ek hi crc** hai. Crash mein file kahin bhi
//! kat sakti hai; agar batch record adhoora kata, to uska crc/length poora nahi hoga aur
//! replay use pura chhod dega. Yaani ya to batch ke saare operations replay honge, ya ek bhi
//! nahi: beech ka haal (aadha batch) kabhi nahi dikhta.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use bytes::Bytes;

use crate::batch::{BatchOp, WriteBatch};
use crate::codec::{le_u32, Reader};
use crate::error::{Result, StorageError};

// Header ka size: crc (4) + len (4) + type (1) = 9 bytes.
const HEADER_LEN: usize = 9;
// Record type bytes. Disk format ka hissa hain, isliye inhe kabhi badalna mat.
const TYPE_PUT: u8 = 1;
const TYPE_DELETE: u8 = 2;
const TYPE_BATCH: u8 = 3;

/// WAL mein likha jaane wala ek record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalRecord {
    /// Ek key par value likhna.
    Put {
        /// Jis key par likha gaya.
        key: Bytes,
        /// Jo value likhi gayi.
        value: Bytes,
    },
    /// Ek key ka delete (tombstone).
    Delete {
        /// Jis key ko delete kiya gaya.
        key: Bytes,
    },
    /// Kai operations ek atomic record ke roop mein.
    Batch(WriteBatch),
}

/// Kitni baar disk par `sync_all` (fsync) karna hai.
///
/// Ye "throughput vs durability" ka knob hai. `sync_all` OS se kehta hai "data
/// sach mein disk par pahunchao", jo bahut dheema hai (milliseconds). Jitni
/// kam baar sync karoge, utna tez, par power cut par utne zyada akhri writes
/// kho sakte hain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SyncMode {
    /// Har append ke baad sync. Sabse surakshit, sabse dheema: ack hua matlab disk par hai.
    EveryWrite,
    /// Har `N` appends ke baad ek sync. Power cut par aakhri `N-1` tak writes ja sakte hain.
    ///
    /// Throughput ke liye in `N` appends ko BufWriter mein jama rakha jaata hai aur `N`-wen par ek hi write + sync
    /// hota hai (har append par OS ko dena bhi bachta hai). Isliye **process crash par bhi** aakhri (kam se kam `N-1`,
    /// aur buffer bharne par 8 KiB tak) acknowledged writes ja sakte hain. Isse zyada surakshit chahiye to `EveryWrite`
    /// ya `OsDecides` (har write seedha OS ko jaata hai).
    EveryN(u32),
    /// Khud kabhi sync nahi; OS jab chahe disk par likhe. Sabse tez, power cut par kuch bhi ja sakta hai.
    OsDecides,
}

/// Ek write batch ka durability level (Day 40): ack se pehle kitna pakka hona chahiye.
///
/// Order jaan-boojh kar `Async < Strict` hai: kai levels mein se "sabse strict" = `max`.
/// Sirf `SyncMode::EveryWrite` (group commit) mein farq padta hai; baaki modes mein ack waise bhi fsync par nahi tika.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Durability {
    /// Ack WAL buffer mein pahunchte hi; background thread `async_sync_ms` ke andar fsync karta hai. Crash mein aakhri
    /// window ke writes ja sakte hain.
    Async,
    /// Ack fsync ke baad (default). Ack hua to disk par hai.
    #[default]
    Strict,
}

/// `encode_record`/`decode_record` ke beech ka naap: `usize` length ko `u32` mein badalna.
fn len_u32(n: usize) -> Result<u32> {
    // 4 GiB se bada key/value format mein samaa hi nahi sakta, isliye saaf error do.
    u32::try_from(n).map_err(|_| {
        StorageError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "key/value 4 GiB se bada hai",
        ))
    })
}

// Ek Put ka payload (type byte ke bina) `out` mein joda jaata hai.
fn write_put(out: &mut Vec<u8>, key: &[u8], value: &[u8]) -> Result<()> {
    // key_len | key | val_len | val, sab little-endian.
    out.extend_from_slice(&len_u32(key.len())?.to_le_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(&len_u32(value.len())?.to_le_bytes());
    out.extend_from_slice(value);
    Ok(())
}

// Ek Delete ka payload (type byte ke bina) `out` mein joda jaata hai.
fn write_delete(out: &mut Vec<u8>, key: &[u8]) -> Result<()> {
    // key_len | key.
    out.extend_from_slice(&len_u32(key.len())?.to_le_bytes());
    out.extend_from_slice(key);
    Ok(())
}

// Payload ke bytes (type byte aur header ke bina): `encode_record` isse ek hi baar mein poori jagah leta hai.
fn payload_size(record: &WalRecord) -> usize {
    // Har length field 4 bytes.
    let put = |key: &Bytes, value: &Bytes| 8 + key.len() + value.len();
    match record {
        WalRecord::Put { key, value } => put(key, value),
        WalRecord::Delete { key } => 4 + key.len(),
        WalRecord::Batch(batch) => {
            let ops = batch.iter().map(|op| match op {
                BatchOp::Put { key, value } => 1 + put(key, value),
                BatchOp::Delete { key } => 5 + key.len(),
            });
            4 + ops.sum::<usize>()
        }
    }
}

/// Ek record ko poore frame (`crc | len | type | payload`) ke bytes mein badalta hai.
///
/// Ye file se alag, sirf bytes banata hai, isliye isse bina disk ke test kiya ja sakta hai.
pub fn encode_record(record: &WalRecord) -> Result<Vec<u8>> {
    // Poora size pehle se pata hai: ek hi allocation. Header ki jagah abhi zero bytes (neeche bharenge).
    let mut frame = Vec::with_capacity(HEADER_LEN + payload_size(record));
    frame.extend_from_slice(&[0u8; HEADER_LEN]);
    let record_type = match record {
        WalRecord::Put { key, value } => {
            write_put(&mut frame, key, value)?;
            TYPE_PUT
        }
        WalRecord::Delete { key } => {
            write_delete(&mut frame, key)?;
            TYPE_DELETE
        }
        WalRecord::Batch(batch) => {
            // Pehle operations ki ginti, taaki decode karne wala jaan sake kitne padhne hain.
            frame.extend_from_slice(&len_u32(batch.len())?.to_le_bytes());
            for op in batch.iter() {
                // Har op apne type byte ke saath likha jaata hai.
                match op {
                    BatchOp::Put { key, value } => {
                        frame.push(TYPE_PUT);
                        write_put(&mut frame, key, value)?;
                    }
                    BatchOp::Delete { key } => {
                        frame.push(TYPE_DELETE);
                        write_delete(&mut frame, key)?;
                    }
                }
            }
            TYPE_BATCH
        }
    };

    // Ab header: payload ki length aur type.
    let payload_len = len_u32(frame.len() - HEADER_LEN)?;
    frame[4..8].copy_from_slice(&payload_len.to_le_bytes());
    frame[8] = record_type;
    // crc `len | type | payload` par (frame[4..]), yaani crc ke apne 4 bytes ko chhodkar.
    let crc = crc32fast::hash(&frame[4..]);
    frame[0..4].copy_from_slice(&crc.to_le_bytes());
    Ok(frame)
}

// Type byte aur payload se `WalRecord` banata hai. Ye tabhi bulaya jaata hai jab crc sahi nikla,
// isliye yahan koi bhi gadbad "asli corruption" hai, crash ka adhoora record nahi.
fn decode_payload(record_type: u8, payload: &[u8]) -> Result<WalRecord> {
    let mut r = Reader::new(payload);
    let record = match record_type {
        TYPE_PUT => {
            let key = r.bytes()?;
            let value = r.bytes()?;
            WalRecord::Put { key, value }
        }
        TYPE_DELETE => WalRecord::Delete { key: r.bytes()? },
        TYPE_BATCH => {
            let count = r.u32()?;
            let mut batch = WriteBatch::new();
            for _ in 0..count {
                // Har op ka apna type byte hota hai.
                match r.u8()? {
                    TYPE_PUT => {
                        let key = r.bytes()?;
                        let value = r.bytes()?;
                        batch.put(key, value);
                    }
                    TYPE_DELETE => batch.delete(r.bytes()?),
                    other => {
                        return Err(StorageError::Corruption(format!(
                            "batch ke andar anjaan op type {other}"
                        )))
                    }
                }
            }
            WalRecord::Batch(batch)
        }
        other => {
            return Err(StorageError::Corruption(format!(
                "anjaan WAL record type {other}"
            )))
        }
    };
    // Payload ke aakhir mein faltu bytes bache hon to bhi format galat hai.
    if !r.is_done() {
        return Err(StorageError::Corruption(
            "WAL record payload mein faltu bytes".into(),
        ));
    }
    Ok(record)
}

/// `decode_record` ka nateeja.
#[derive(Debug, PartialEq, Eq)]
pub enum Decoded {
    /// Ek poora, sahi record mila; saath mein buffer ke kitne bytes kharch hue.
    Record(WalRecord, usize),
    /// Buffer mein record poora hone jitne bytes hain hi nahi (adhoora / torn write).
    Incomplete,
    /// Bytes poore the par crc match nahi hua.
    BadChecksum,
}

/// Buffer ki shuruaat se ek record decode karne ki koshish karta hai.
///
/// - Bytes kam hon to `Ok(Decoded::Incomplete)`.
/// - crc galat ho to `Ok(Decoded::BadChecksum)`.
/// - crc sahi ho par andar ka format galat ho to `Err(Corruption)`.
pub fn decode_record(buf: &[u8]) -> Result<Decoded> {
    // Header (9 bytes) bhi poora na ho to aage kuch padh hi nahi sakte.
    if buf.len() < HEADER_LEN {
        return Ok(Decoded::Incomplete);
    }
    let stored_crc = le_u32(&buf[0..4]);
    let payload_len = le_u32(&buf[4..8]) as usize;
    // Poore record ki length; overflow par (corrupt len) ise adhoora hi maano.
    let Some(total) = HEADER_LEN.checked_add(payload_len) else {
        return Ok(Decoded::Incomplete);
    };
    if buf.len() < total {
        return Ok(Decoded::Incomplete);
    }
    // crc `len | type | payload` par check hota hai, yaani buf[4..total].
    if crc32fast::hash(&buf[4..total]) != stored_crc {
        return Ok(Decoded::BadChecksum);
    }
    let record = decode_payload(buf[8], &buf[HEADER_LEN..total])?;
    Ok(Decoded::Record(record, total))
}

// Kya `offset` par bad-crc record ke baad koi aur record maujood hai? (Mukhy sawal: ye crash ka
// adhoora aakhri record hai, ya beech ki corruption?)
fn valid_data_follows(data: &[u8], offset: usize) -> bool {
    // BadChecksum tabhi aata hai jab poora record buffer mein tha, isliye ye index safe hain.
    let payload_len = le_u32(&data[offset + 4..offset + 8]) as usize;
    let next = offset + HEADER_LEN + payload_len;
    // Bad record file ka aakhir tha: aage kuch nahi, to ye torn write ho sakta hai.
    if next >= data.len() {
        return false;
    }
    // Agle bytes ek sahi record (ya crc-sahi-par-format-galat record) hon to bad record beech mein tha.
    matches!(
        decode_record(&data[next..]),
        Ok(Decoded::Record(..)) | Err(_)
    )
}

/// `replay_prefix` ka nateeja.
#[derive(Debug)]
pub struct ReplayOutcome {
    /// Shuru se jitne sahi records mile, usi order mein.
    pub records: Vec<WalRecord>,
    /// Sahi records ki kul byte-length. Iske baad ke bytes adhoora/kharab aakhri record hain.
    pub valid_len: u64,
}

/// WAL file ko shuru se padhta hai aur sahi records ka prefix lautata hai.
///
/// Rules:
/// - File na ho to khaali nateeja (naya database).
/// - Aakhri record adhoora ho (bytes kam) ya uska crc galat ho, aur uske baad kuch na ho:
///   ye normal crash hai. Wahin ruk jao, error nahi.
/// - Galat crc ke BAAD bhi sahi data ho: beech ki corruption hai, `Err(Corruption)`.
///
/// `valid_len` isliye lautaya jaata hai ki `Db::open` adhoora tukda kaat sake; warna naye
/// records uske baad append hote aur agle replay mein wo "beech ki corruption" ban jaata.
pub fn replay_prefix(path: &Path) -> Result<ReplayOutcome> {
    // File ka poora data ek baar mein padh lo (WAL chhota rakha jaata hai, flush ke baad naya banta hai).
    let data = match fs::read(path) {
        Ok(data) => data,
        // File hai hi nahi: pehli baar chala rahe hain, khaali WAL.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    let mut records = Vec::new();
    let mut offset = 0usize;
    while offset < data.len() {
        match decode_record(&data[offset..])? {
            Decoded::Record(record, used) => {
                records.push(record);
                offset += used;
            }
            // Bytes kam: aakhri record crash mein adhoora raha. Ruk jao.
            Decoded::Incomplete => break,
            Decoded::BadChecksum => {
                // Agar iske baad bhi sahi data hai to ye aakhri record nahi, beech ki kharabi hai.
                if valid_data_follows(&data, offset) {
                    return Err(StorageError::Corruption(format!(
                        "offset {offset} par crc galat hai, par uske baad sahi records maujood hain"
                    )));
                }
                // Warna aakhri record ka torn write: ruk jao.
                break;
            }
        }
    }
    Ok(ReplayOutcome {
        records,
        valid_len: offset as u64,
    })
}

/// WAL file ke saare sahi records padhta hai (`replay_prefix` ka chhota roop).
pub fn replay(path: &Path) -> Result<Vec<WalRecord>> {
    Ok(replay_prefix(path)?.records)
}

/// Append-only WAL file ka writer.
#[derive(Debug)]
pub struct Wal {
    // BufWriter: chhote writes ko jodkar ek baar mein file ko deta hai.
    file: BufWriter<File>,
    // Kab sync_all karna hai.
    sync_mode: SyncMode,
    // Pichhle sync ke baad kitne appends hue (EveryN ke liye).
    unsynced: u32,
    // Ab tak kitni baar sync_all chala (tests aur monitoring ke liye).
    sync_calls: u64,
    // Is handle se ab tak kitne bytes append hue (size checkpoint ke liye).
    appended: u64,
}

impl Wal {
    /// `path` par WAL kholta hai: file na ho to banata hai, ho to aakhir se aage append karta hai.
    pub fn open(path: &Path, sync_mode: SyncMode) -> Result<Self> {
        // append(true): har write file ke aakhir par jaata hai, purana data kabhi nahi mitta.
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self {
            file: BufWriter::new(file),
            sync_mode,
            unsynced: 0,
            sync_calls: 0,
            appended: 0,
        })
    }

    /// Ek record log mein likhta hai, aur `sync_mode` ke hisaab se sync karta hai.
    ///
    /// `EveryWrite`/`OsDecides` mein har append ke baad `flush` hota hai: data BufWriter se nikal kar OS ke paas
    /// pahunch jaata hai, to process crash par bhi nahi khota. `EveryN` mein flush sync ke saath (dekho `SyncMode::EveryN`). Power cut se bachne ke liye `sync_all` chahiye, jo
    /// `sync_mode` tay karta hai.
    pub fn append(&mut self, record: &WalRecord) -> Result<()> {
        // Poora frame pehle memory mein banao, phir ek hi write_all mein likho.
        let bytes = encode_record(record)?;
        self.file.write_all(&bytes)?;
        self.appended += bytes.len() as u64;
        // flush: BufWriter ke andar atka data OS ko do (abhi disk par pakka nahi). `EveryN` mein har append par
        // nahi (syscall bachane ke liye): N-wen append par sync ke saath.
        if !matches!(self.sync_mode, SyncMode::EveryN(_)) {
            self.file.flush()?;
        }
        // saturating_add: OsDecides mein ye kabhi reset nahi hota, overflow par panic nahi hona chahiye.
        self.unsynced = self.unsynced.saturating_add(1);
        match self.sync_mode {
            SyncMode::EveryWrite => self.sync()?,
            // max(1): EveryN(0) ka matlab "har write" maan lo, zero se divide jaisi gadbad nahi.
            SyncMode::EveryN(n) if self.unsynced >= n.max(1) => self.sync()?,
            SyncMode::EveryN(_) | SyncMode::OsDecides => {}
        }
        Ok(())
    }

    /// File ka ek aur handle (same file, append mode): group commit ka leader isse seedha likhta aur `sync_all` karta hai.
    pub fn clone_file(&self) -> Result<File> {
        Ok(self.file.get_ref().try_clone()?)
    }

    /// Buffer flush karta hai aur `sync_all` se data ko disk par pakka karta hai.
    pub fn sync(&mut self) -> Result<()> {
        // Pehle BufWriter ka bacha data OS ko do, phir OS se kaho disk par likho.
        self.file.flush()?;
        self.file.get_ref().sync_all()?;
        self.unsynced = 0;
        self.sync_calls += 1;
        Ok(())
    }

    // Is handle se append hue bytes.
    pub(crate) fn appended_bytes(&self) -> u64 {
        self.appended
    }

    /// Ab tak `sync_all` kitni baar chala.
    pub fn sync_count(&self) -> u64 {
        self.sync_calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    fn put(k: &str, v: &str) -> WalRecord {
        WalRecord::Put {
            key: b(k),
            value: b(v),
        }
    }

    fn del(k: &str) -> WalRecord {
        WalRecord::Delete { key: b(k) }
    }

    fn batch_record() -> WalRecord {
        let mut batch = WriteBatch::new();
        batch.put(b("x"), b("1"));
        batch.delete(b("y"));
        batch.put(b("z"), b("3"));
        WalRecord::Batch(batch)
    }

    // Test 1: har record type ke liye encode -> decode se wahi record wapas aaye.
    #[test]
    fn encode_decode_roundtrip_for_every_type() {
        let records = [
            put("key", "value"),
            // Khaali key aur khaali value bhi valid hain.
            put("", ""),
            del("gone"),
            batch_record(),
            // Khaali batch bhi encode/decode hona chahiye.
            WalRecord::Batch(WriteBatch::new()),
        ];
        for record in records {
            let bytes = encode_record(&record).unwrap();
            // Size ka andaaza bilkul sahi: na dobara allocation, na faltu jagah.
            assert_eq!(bytes.len(), HEADER_LEN + payload_size(&record));
            // Poora frame hi kharch hona chahiye, ek byte bhi na bache na kam pade.
            assert_eq!(
                decode_record(&bytes).unwrap(),
                Decoded::Record(record, bytes.len())
            );
        }
    }

    // Format pakka rakhne ke liye ek record ke bytes haath se check karo (little-endian).
    #[test]
    fn put_record_has_the_documented_layout() {
        let bytes = encode_record(&put("ab", "c")).unwrap();
        // payload = key_len(4) + "ab"(2) + val_len(4) + "c"(1) = 11 bytes.
        assert_eq!(bytes.len(), HEADER_LEN + 11);
        // len field little-endian 11.
        assert_eq!(&bytes[4..8], &[11, 0, 0, 0]);
        // type byte Put = 1.
        assert_eq!(bytes[8], TYPE_PUT);
        // payload: key_len=2, "ab", val_len=1, "c".
        assert_eq!(&bytes[9..], &[2, 0, 0, 0, b'a', b'b', 1, 0, 0, 0, b'c']);
        // stored crc, `len|type|payload` ka crc32 ho.
        assert_eq!(le_u32(&bytes[0..4]), crc32fast::hash(&bytes[4..]));
    }

    // Kam bytes mile to Incomplete, galat byte ho to BadChecksum.
    #[test]
    fn decode_reports_incomplete_and_bad_checksum() {
        let bytes = encode_record(&put("key", "value")).unwrap();
        // Har chhote prefix (0 se len-1 bytes) Incomplete hona chahiye.
        for cut in 0..bytes.len() {
            assert_eq!(decode_record(&bytes[..cut]).unwrap(), Decoded::Incomplete);
        }
        // Payload ka ek byte badlo: crc match nahi karega.
        let mut bad = bytes.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF;
        assert_eq!(decode_record(&bad).unwrap(), Decoded::BadChecksum);
    }

    // crc sahi ho par type anjaan ho, to Corruption (jaise koi aur version ka format).
    #[test]
    fn unknown_type_with_valid_crc_is_corruption() {
        let mut frame = vec![0u8; 4];
        frame.extend_from_slice(&0u32.to_le_bytes());
        frame.push(99);
        let crc = crc32fast::hash(&frame[4..]);
        frame[0..4].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            decode_record(&frame),
            Err(StorageError::Corruption(_))
        ));
    }

    // Wal se likho, replay se wapas padho: order aur content wahi.
    #[test]
    fn append_then_replay_returns_records_in_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("wal.log");
        let records = vec![put("a", "1"), del("a"), batch_record(), put("b", "2")];
        {
            let mut wal = Wal::open(&path, SyncMode::OsDecides).unwrap();
            for r in &records {
                wal.append(r).unwrap();
            }
            // Windows: file band karo (drop) taaki aage koi use khol/badal sake.
            drop(wal);
        }
        assert_eq!(replay(&path).unwrap(), records);
    }

    // Wal dobara kholne par purane records ke baad append hona chahiye (overwrite nahi).
    #[test]
    fn reopen_appends_after_existing_records() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("wal.log");
        for r in [put("a", "1"), put("b", "2")] {
            let mut wal = Wal::open(&path, SyncMode::OsDecides).unwrap();
            wal.append(&r).unwrap();
            drop(wal);
        }
        assert_eq!(replay(&path).unwrap(), vec![put("a", "1"), put("b", "2")]);
    }

    // File hi na ho to khaali replay, error nahi.
    #[test]
    fn replay_of_missing_file_is_empty() {
        let dir = tempdir().unwrap();
        let outcome = replay_prefix(&dir.path().join("nahi-hai.log")).unwrap();
        assert!(outcome.records.is_empty());
        assert_eq!(outcome.valid_len, 0);
    }

    // Torn write: aakhri record ko har jagah se kaato, hamesha pehla record bachna chahiye, error nahi.
    #[test]
    fn torn_tail_at_every_cut_point_keeps_earlier_records() {
        let first = encode_record(&put("first", "1")).unwrap();
        let second = encode_record(&put("second", "2")).unwrap();
        let mut full = first.clone();
        full.extend_from_slice(&second);

        let dir = tempdir().unwrap();
        let path = dir.path().join("wal.log");
        // first ke ek byte baad se le kar second ke poora hone se ek byte pehle tak har cut.
        for cut in first.len()..full.len() {
            fs::write(&path, &full[..cut]).unwrap();
            let outcome = replay_prefix(&path).unwrap();
            assert_eq!(outcome.records, vec![put("first", "1")], "cut = {cut}");
            // valid_len pehle record par hi rukna chahiye.
            assert_eq!(outcome.valid_len, first.len() as u64, "cut = {cut}");
        }
    }

    // Test 4: beech ke record ka ek byte badlo, to Corruption (asli kharabi).
    #[test]
    fn mid_file_corruption_is_an_error() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("wal.log");
        let first_len = encode_record(&put("a", "1")).unwrap().len();
        {
            let mut wal = Wal::open(&path, SyncMode::OsDecides).unwrap();
            wal.append(&put("a", "1")).unwrap();
            wal.append(&put("b", "2")).unwrap();
            wal.append(&put("c", "3")).unwrap();
            drop(wal);
        }
        // Doosre record ka pehla payload byte badlo.
        let mut data = fs::read(&path).unwrap();
        data[first_len + HEADER_LEN] ^= 0xFF;
        fs::write(&path, &data).unwrap();
        assert!(matches!(replay(&path), Err(StorageError::Corruption(_))));
    }

    // Aakhri record ka byte kharab ho to ye torn write jaisa hai: error nahi, bas wo record chhoot jaata hai.
    #[test]
    fn corrupt_last_record_is_treated_as_torn_tail() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("wal.log");
        {
            let mut wal = Wal::open(&path, SyncMode::OsDecides).unwrap();
            wal.append(&put("a", "1")).unwrap();
            wal.append(&put("b", "2")).unwrap();
            drop(wal);
        }
        let mut data = fs::read(&path).unwrap();
        let last = data.len() - 1;
        data[last] ^= 0xFF;
        fs::write(&path, &data).unwrap();
        assert_eq!(replay(&path).unwrap(), vec![put("a", "1")]);
    }

    // Test 6: EveryN(3) mein sync har 3 appends par chale.
    #[test]
    fn every_n_syncs_every_n_appends() {
        let dir = tempdir().unwrap();
        let mut wal = Wal::open(&dir.path().join("wal.log"), SyncMode::EveryN(3)).unwrap();
        // Pehle 2 appends par sync nahi.
        wal.append(&put("a", "1")).unwrap();
        wal.append(&put("b", "2")).unwrap();
        assert_eq!(wal.sync_count(), 0);
        // Teesre par pehla sync.
        wal.append(&put("c", "3")).unwrap();
        assert_eq!(wal.sync_count(), 1);
        // Agle 3 (4, 5, 6) mein doosra sync aakhri par.
        wal.append(&put("d", "4")).unwrap();
        wal.append(&put("e", "5")).unwrap();
        assert_eq!(wal.sync_count(), 1);
        wal.append(&put("f", "6")).unwrap();
        assert_eq!(wal.sync_count(), 2);
        // Haath se sync karo to counter badhe aur unsynced zero ho.
        wal.append(&put("g", "7")).unwrap();
        wal.sync().unwrap();
        assert_eq!(wal.sync_count(), 3);
    }

    // EveryWrite: har append par ek sync. OsDecides: kabhi nahi.
    #[test]
    fn every_write_and_os_decides_sync_counts() {
        let dir = tempdir().unwrap();
        let mut every = Wal::open(&dir.path().join("a.log"), SyncMode::EveryWrite).unwrap();
        let mut os = Wal::open(&dir.path().join("b.log"), SyncMode::OsDecides).unwrap();
        for i in 0..5 {
            every.append(&put("k", &i.to_string())).unwrap();
            os.append(&put("k", &i.to_string())).unwrap();
        }
        assert_eq!(every.sync_count(), 5);
        assert_eq!(os.sync_count(), 0);
    }

    // EveryN mein records buffer mein rehte hain aur N-wen append par ek saath file mein jaate hain.
    #[test]
    fn every_n_batches_file_writes_until_the_nth_append() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("wal.log");
        let mut wal = Wal::open(&path, SyncMode::EveryN(3)).unwrap();
        let record = WalRecord::Put {
            key: Bytes::from_static(b"k"),
            value: Bytes::from_static(b"v"),
        };
        wal.append(&record).unwrap();
        wal.append(&record).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            0,
            "N se pehle file mein kuch nahi"
        );
        wal.append(&record).unwrap();
        assert_eq!(wal.sync_count(), 1);
        assert_eq!(replay(&path).unwrap().len(), 3);
        // Drop par bacha hua buffer file mein jaata hai.
        wal.append(&record).unwrap();
        drop(wal);
        assert_eq!(replay(&path).unwrap().len(), 4);
    }
}
