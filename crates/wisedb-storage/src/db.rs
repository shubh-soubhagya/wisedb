//! Db: WAL + MemTable ko jodkar ek chhota, crash-safe engine (SSTable abhi nahi, wo Day 4).
//!
//! Write ka rasta: **pehle WAL (disk), phir MemTable (RAM)**. Read sirf MemTable se hota hai.
//! Open par WAL replay hota hai, jisse crash ke pehle ka MemTable wapas ban jaata hai.

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Mutex;

use bytes::Bytes;

use crate::batch::{BatchOp, WriteBatch};
use crate::engine::{Engine, Key, Value};
use crate::error::{Result, StorageError};
use crate::memtable::{Entry, MemTable};
use crate::wal::{replay_prefix, SyncMode, Wal, WalRecord};

/// Data directory ke andar WAL file ka naam.
pub const WAL_FILE_NAME: &str = "wal.log";

/// WAL se jura crash-safe key-value engine.
///
/// `Mutex<Wal>` isliye: file mein ek waqt par ek hi writer likh sakta hai, aur WAL ka order aur
/// MemTable mein apply hone ka order ek hi hona chahiye. `MemTable` apne aap lock-free hai,
/// isliye reads (`get`, `scan`) is Mutex ko chhoote hi nahi.
#[derive(Debug)]
pub struct Db {
    // WAL writer, Mutex ke andar taaki `&self` se hi likha ja sake (interior mutability).
    wal: Mutex<Wal>,
    // Live data (RAM mein sorted).
    memtable: MemTable,
}

// Ek WAL record ko MemTable par laagu karta hai. Live write aur replay dono yahi function
// use karte hain, isliye "jo likha wahi replay hua" ki guarantee code mein hi bani rehti hai.
fn apply_record(memtable: &MemTable, record: &WalRecord) {
    match record {
        WalRecord::Put { key, value } => memtable.put(key.clone(), value.clone()),
        WalRecord::Delete { key } => memtable.delete(key.clone()),
        WalRecord::Batch(batch) => {
            // Batch ke operations usi order mein, taaki aakhri op jeete.
            for op in batch.iter() {
                match op {
                    BatchOp::Put { key, value } => memtable.put(key.clone(), value.clone()),
                    BatchOp::Delete { key } => memtable.delete(key.clone()),
                }
            }
        }
    }
}

impl Db {
    /// `dir` mein database kholta hai, har write par fsync ke saath (sabse surakshit mode).
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(dir, SyncMode::EveryWrite)
    }

    /// `dir` mein database kholta hai, `sync_mode` ke saath.
    ///
    /// Steps: directory banao, `wal.log` replay karo, adhoora aakhri tukda kaat do, MemTable bharo,
    /// phir WAL ko append ke liye kholo.
    pub fn open_with(dir: impl AsRef<Path>, sync_mode: SyncMode) -> Result<Self> {
        let dir = dir.as_ref();
        // Directory na ho to bana do (aur ho to koi error nahi).
        fs::create_dir_all(dir)?;
        let wal_path = dir.join(WAL_FILE_NAME);

        // Purana log padho. Beech ki corruption ho to yahin Err milega aur open fail hoga.
        let outcome = replay_prefix(&wal_path)?;

        // Agar file mein adhoora aakhri record pada hai to use kaat do. Warna naye records uske baad
        // likhe jaate aur agle replay mein wo adhoora tukda "beech ki corruption" ban jaata.
        if let Ok(meta) = fs::metadata(&wal_path) {
            if meta.len() > outcome.valid_len {
                // Handle ka scope chhota rakho: Windows mein khuli file rename/delete nahi hoti.
                let file = OpenOptions::new().write(true).open(&wal_path)?;
                file.set_len(outcome.valid_len)?;
                file.sync_all()?;
            }
        }

        // MemTable ko replay se bharo, usi order mein jisme records likhe gaye the.
        let memtable = MemTable::new();
        for record in &outcome.records {
            apply_record(&memtable, record);
        }

        // Ab WAL ko append ke liye kholo.
        let wal = Wal::open(&wal_path, sync_mode)?;
        Ok(Self {
            wal: Mutex::new(wal),
            memtable,
        })
    }

    /// WAL ko abhi disk par pakka karta hai (`SyncMode::OsDecides` / `EveryN` mein haath se durability ke liye).
    pub fn sync(&self) -> Result<()> {
        self.lock_wal()?.sync()
    }

    // WAL ka lock lo. Agar koi thread lock pakde hue panic hui thi to WAL ki haalat pata nahi, isliye error do.
    fn lock_wal(&self) -> Result<std::sync::MutexGuard<'_, Wal>> {
        self.wal.lock().map_err(|_| {
            StorageError::Corruption("WAL lock poisoned (kisi thread ne panic kiya)".into())
        })
    }

    // Ek record: WAL mein likho, phir MemTable mein. Lock dono kaam ke beech pakda rehta hai,
    // taaki do threads ke WAL order aur MemTable order alag na ho jaayein.
    fn write(&self, record: &WalRecord) -> Result<()> {
        let mut wal = self.lock_wal()?;
        // WAL fail hua to `?` yahin lauta dega aur MemTable chhua bhi nahi jaayega.
        wal.append(record)?;
        apply_record(&self.memtable, record);
        Ok(())
    }
}

impl Engine for Db {
    fn put(&self, key: Key, value: Value) -> Result<()> {
        self.write(&WalRecord::Put { key, value })
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>> {
        // Tombstone (Delete) aur "pata nahi" (None) dono ka matlab abhi "nahi mila", kyunki SSTable nahi hai.
        Ok(match self.memtable.get(key) {
            Some(Entry::Put(value)) => Some(value),
            Some(Entry::Delete) | None => None,
        })
    }

    fn delete(&self, key: Key) -> Result<()> {
        self.write(&WalRecord::Delete { key })
    }

    fn scan(
        &self,
        start: &[u8],
        end: &[u8],
    ) -> Result<Box<dyn Iterator<Item = (Key, Value)> + '_>> {
        // Tombstones chhod do (sirf live keys), aur abhi ke liye saara nateeja Vec mein le lo.
        // Isse iterator `start`/`end` ko borrow nahi karta (sirf `self` ko), jaisa trait maangta hai.
        let live: Vec<(Bytes, Bytes)> = self
            .memtable
            .range(start, end)
            .filter_map(|(key, entry)| match entry {
                Entry::Put(value) => Some((key, value)),
                Entry::Delete => None,
            })
            .collect();
        Ok(Box::new(live.into_iter()))
    }

    fn write_batch(&self, batch: WriteBatch) -> Result<()> {
        // Khaali batch par WAL mein record likhna bekaar hai.
        if batch.is_empty() {
            return Ok(());
        }
        self.write(&WalRecord::Batch(batch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tempfile::{tempdir, TempDir};

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    // Tests mein fsync har write par karna bahut dheema hota (10,000 baar), isliye OsDecides.
    fn open(dir: &TempDir) -> Db {
        Db::open_with(dir.path(), SyncMode::OsDecides).unwrap()
    }

    fn wal_path(dir: &TempDir) -> std::path::PathBuf {
        dir.path().join(WAL_FILE_NAME)
    }

    // File ko `new_len` bytes par kaat do (crash mein adhoora likha gaya jaisa).
    fn truncate(path: &Path, new_len: u64) {
        let file = OpenOptions::new().write(true).open(path).unwrap();
        file.set_len(new_len).unwrap();
    }

    // Db ko Engine trait object ki tarah use kar sakte hain.
    #[test]
    fn db_works_as_dyn_engine() {
        let dir = tempdir().unwrap();
        let db = open(&dir);
        let engine: &dyn Engine = &db;
        engine.put(b("k"), b("v")).unwrap();
        assert_eq!(engine.get(b"k").unwrap(), Some(b("v")));
    }

    // Default `Db::open` (EveryWrite, har write par fsync) bhi sahi chalna chahiye aur reopen par data dena chahiye.
    #[test]
    fn default_open_with_fsync_per_write_survives_reopen() {
        let dir = tempdir().unwrap();
        {
            let db = Db::open(dir.path()).unwrap();
            for i in 0..20 {
                db.put(b(&format!("k{i}")), b("v")).unwrap();
            }
            drop(db);
        }
        let db = Db::open(dir.path()).unwrap();
        for i in 0..20 {
            assert_eq!(db.get(format!("k{i}").as_bytes()).unwrap(), Some(b("v")));
        }
    }

    // Normal put/get/delete/scan/batch.
    #[test]
    fn basic_operations() {
        let dir = tempdir().unwrap();
        let db = open(&dir);
        db.put(b("a"), b("1")).unwrap();
        db.put(b("b"), b("2")).unwrap();
        db.put(b("c"), b("3")).unwrap();
        db.delete(b("b")).unwrap();
        // Delete ke baad get ko None milna chahiye (tombstone dikhna nahi chahiye).
        assert_eq!(db.get(b"b").unwrap(), None);
        assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
        assert_eq!(db.get(b"zzz").unwrap(), None);
        // scan tombstone skip kare: "b" nahi aana chahiye.
        let all: Vec<_> = db.scan(b"a", b"z").unwrap().collect();
        assert_eq!(all, vec![(b("a"), b("1")), (b("c"), b("3"))]);
        // Batch: ek put aur ek delete ek saath.
        let mut batch = WriteBatch::new();
        batch.put(b("d"), b("4"));
        batch.delete(b("a"));
        db.write_batch(batch).unwrap();
        assert_eq!(db.get(b"d").unwrap(), Some(b("4")));
        assert_eq!(db.get(b"a").unwrap(), None);
        // Khaali batch koi error nahi.
        db.write_batch(WriteBatch::new()).unwrap();
    }

    // Test 2: 10,000 keys likho, kuch delete karo, bina cleanup ke drop karo, reopen: sab sahi.
    #[test]
    fn crash_recovery_restores_all_keys() {
        let dir = tempdir().unwrap();
        {
            let db = open(&dir);
            for i in 0..10_000 {
                db.put(b(&format!("key{i:05}")), b(&format!("val{i}")))
                    .unwrap();
            }
            // Har 7vi key delete karo.
            for i in (0..10_000).step_by(7) {
                db.delete(b(&format!("key{i:05}"))).unwrap();
            }
            // Kuch keys overwrite karo, aakhri value jeetni chahiye.
            for i in (0..10_000).step_by(11) {
                db.put(b(&format!("key{i:05}")), b("naya")).unwrap();
            }
            // Koi sync/close nahi: seedha drop, jaise process achanak mar gaya ho.
            drop(db);
        }
        let db = open(&dir);
        for i in 0..10_000 {
            let key = format!("key{i:05}");
            // Model: aakhri operation jeeta: pehle put, phir delete (7), phir overwrite (11).
            let expected = if i % 11 == 0 {
                Some(b("naya"))
            } else if i % 7 == 0 {
                None
            } else {
                Some(b(&format!("val{i}")))
            };
            assert_eq!(db.get(key.as_bytes()).unwrap(), expected, "key = {key}");
        }
    }

    // Test 3: WAL ke aakhri 5 bytes kaat do: aakhri record chhootega, baaki sab milega, koi error nahi.
    #[test]
    fn torn_write_loses_only_the_last_record() {
        let dir = tempdir().unwrap();
        {
            let db = open(&dir);
            db.put(b("a"), b("1")).unwrap();
            db.put(b("b"), b("2")).unwrap();
            db.put(b("c"), b("3")).unwrap();
            drop(db);
        }
        let path = wal_path(&dir);
        let len = fs::metadata(&path).unwrap().len();
        truncate(&path, len - 5);

        // Reopen mein koi error nahi aana chahiye.
        let db = open(&dir);
        assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
        assert_eq!(db.get(b"b").unwrap(), Some(b("2")));
        // Aakhri record (c) adhoora tha, isliye nahi milega.
        assert_eq!(db.get(b"c").unwrap(), None);

        // Torn tukda hat gaya hai: naya write karke dobara reopen karne par bhi koi error na aaye.
        db.put(b("d"), b("4")).unwrap();
        drop(db);
        let db = open(&dir);
        assert_eq!(db.get(b"b").unwrap(), Some(b("2")));
        assert_eq!(db.get(b"d").unwrap(), Some(b("4")));
    }

    // Test 4 (Db level): beech ke record ka byte badlo to open Corruption de.
    #[test]
    fn open_fails_on_mid_file_corruption() {
        let dir = tempdir().unwrap();
        {
            let db = open(&dir);
            db.put(b("a"), b("1")).unwrap();
            db.put(b("b"), b("2")).unwrap();
            db.put(b("c"), b("3")).unwrap();
            drop(db);
        }
        let path = wal_path(&dir);
        let mut data = fs::read(&path).unwrap();
        // Pehla record = 9 (header) + 4+1 (key) + 4+1 (value) = 19 bytes. Doosra record 19 se shuru,
        // uska payload 19 + 9 = 28 se. Payload ka byte badlo (header ka nahi, warna len badal jaati).
        data[28] ^= 0xFF;
        fs::write(&path, &data).unwrap();
        let err = Db::open_with(dir.path(), SyncMode::OsDecides).unwrap_err();
        assert!(matches!(err, StorageError::Corruption(_)), "{err:?}");
    }

    // Test 5: batch record aadha kaato, to batch ki koi bhi key nahi milni chahiye.
    #[test]
    fn half_written_batch_is_dropped_entirely() {
        let dir = tempdir().unwrap();
        {
            let db = open(&dir);
            db.put(b("before"), b("ok")).unwrap();
            let mut batch = WriteBatch::new();
            batch.put(b("b1"), b("1"));
            batch.put(b("b2"), b("2"));
            batch.put(b("b3"), b("3"));
            db.write_batch(batch).unwrap();
            drop(db);
        }
        let path = wal_path(&dir);
        let len = fs::metadata(&path).unwrap().len();
        // Batch record ke andar (aakhir se 10 bytes pehle) kaat do.
        truncate(&path, len - 10);

        let db = open(&dir);
        assert_eq!(db.get(b"before").unwrap(), Some(b("ok")));
        // Batch ki ek bhi key nahi: ya poora batch ya kuch nahi.
        for key in ["b1", "b2", "b3"] {
            assert_eq!(db.get(key.as_bytes()).unwrap(), None, "{key}");
        }
    }

    // Poora likha hua batch reopen ke baad poora milna chahiye.
    #[test]
    fn complete_batch_survives_reopen() {
        let dir = tempdir().unwrap();
        {
            let db = open(&dir);
            db.put(b("old"), b("x")).unwrap();
            let mut batch = WriteBatch::new();
            batch.put(b("b1"), b("1"));
            batch.delete(b("old"));
            batch.put(b("b2"), b("2"));
            db.write_batch(batch).unwrap();
            drop(db);
        }
        let db = open(&dir);
        assert_eq!(db.get(b"b1").unwrap(), Some(b("1")));
        assert_eq!(db.get(b"b2").unwrap(), Some(b("2")));
        assert_eq!(db.get(b"old").unwrap(), None);
    }

    // Kai threads ek saath likhein, reopen ke baad sab mile (WAL order aur apply order theek hai).
    #[test]
    fn concurrent_writes_survive_reopen() {
        let dir = tempdir().unwrap();
        {
            let db = Arc::new(open(&dir));
            std::thread::scope(|s| {
                for t in 0..4 {
                    let db = Arc::clone(&db);
                    s.spawn(move || {
                        for i in 0..250 {
                            db.put(b(&format!("t{t}-k{i}")), b("v")).unwrap();
                        }
                        // Sab threads ek hi key bhi likhte hain; kisi ek ki value jeetegi.
                        db.put(b("shared"), b(&format!("from-{t}"))).unwrap();
                    });
                }
            });
            // Reopen se pehle yaad rakho `shared` ki live value kya thi.
            let live_shared = db.get(b"shared").unwrap();
            let db = Arc::try_unwrap(db).expect("koi aur Arc nahi bachna chahiye");
            drop(db);
            let reopened = open(&dir);
            // WAL order aur MemTable order same tha, isliye reopen ke baad bhi wahi value.
            assert_eq!(reopened.get(b"shared").unwrap(), live_shared);
            for t in 0..4 {
                for i in 0..250 {
                    assert!(reopened
                        .get(format!("t{t}-k{i}").as_bytes())
                        .unwrap()
                        .is_some());
                }
            }
        }
    }

    // Test 7 (bonus): random put/delete/batch ke baad reopen kiya hua Db BTreeMap model se match kare.
    #[derive(Clone, Debug)]
    enum Op {
        Put(Vec<u8>, Vec<u8>),
        Delete(Vec<u8>),
        Batch(Vec<(Vec<u8>, Option<Vec<u8>>)>),
    }

    fn key_strategy() -> impl Strategy<Value = Vec<u8>> {
        // Chhota key space, taaki keys bar-bar takrayein.
        proptest::collection::vec(0u8..6, 1..3)
    }

    fn op_strategy() -> impl Strategy<Value = Op> {
        let value = proptest::collection::vec(any::<u8>(), 0..6);
        // Batch ka har op: Some(value) = put, None = delete.
        let batch_op = (key_strategy(), proptest::option::of(value.clone()));
        prop_oneof![
            (key_strategy(), value).prop_map(|(k, v)| Op::Put(k, v)),
            key_strategy().prop_map(Op::Delete),
            proptest::collection::vec(batch_op, 1..4).prop_map(Op::Batch),
        ]
    }

    proptest! {
        // Har case mein asli files banti hain, isliye cases kam rakhe hain.
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn reopened_db_matches_model(ops in proptest::collection::vec(op_strategy(), 0..40)) {
            let dir = tempdir().unwrap();
            // Model: sirf live keys. Delete par key hata do.
            let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
            {
                let db = open(&dir);
                for op in ops {
                    match op {
                        Op::Put(k, v) => {
                            model.insert(k.clone(), v.clone());
                            db.put(Bytes::from(k), Bytes::from(v)).unwrap();
                        }
                        Op::Delete(k) => {
                            model.remove(&k);
                            db.delete(Bytes::from(k)).unwrap();
                        }
                        Op::Batch(items) => {
                            let mut batch = WriteBatch::new();
                            for (k, v) in items {
                                match v {
                                    Some(v) => {
                                        model.insert(k.clone(), v.clone());
                                        batch.put(Bytes::from(k), Bytes::from(v));
                                    }
                                    None => {
                                        model.remove(&k);
                                        batch.delete(Bytes::from(k));
                                    }
                                }
                            }
                            db.write_batch(batch).unwrap();
                        }
                    }
                }
                drop(db);
            }
            // Reopen: sirf WAL replay se state wapas aani chahiye.
            let db = open(&dir);
            let actual: Vec<(Vec<u8>, Vec<u8>)> = db
                .scan(&[], &[0xFF])
                .unwrap()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect();
            let expected: Vec<(Vec<u8>, Vec<u8>)> =
                model.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            prop_assert_eq!(actual, expected);
            // Point lookups bhi: model mein jo keys hain wo milein.
            for (k, v) in &model {
                prop_assert_eq!(db.get(k).unwrap(), Some(Bytes::from(v.clone())));
            }
        }
    }
}
