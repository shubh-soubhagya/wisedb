//! Db (LSM engine) ke tests. Sirf public API use karte hain, jaise asli user karega.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use proptest::prelude::*;
use tempfile::{tempdir, TempDir};

use crate::compaction::{CompactionJob, CompactionPicker, LeveledPicker, PickInput};
use crate::{
    CompactionFilter, CompactionSession, Db, DbOptions, Durability, Engine, Entry, SsTableOptions,
    StorageError, SyncMode, Wal, WalRecord, WriteBatch,
};

fn b(s: &str) -> Bytes {
    Bytes::copy_from_slice(s.as_bytes())
}

// Tests mein har write par fsync bahut dheema hota (kai hazaar baar), isliye OsDecides.
fn opts(memtable_size_limit: usize) -> DbOptions {
    DbOptions {
        memtable_size_limit,
        max_immutables: 2,
        sync_mode: SyncMode::OsDecides,
        sstable: SsTableOptions {
            block_size: 256,
            bloom_bits_per_key: 10,
        },
        block_cache_bytes: 1 << 20,
        l0_compaction_trigger: 4,
        // Chhoti files: compaction ka output kai tables mein tootna test ho.
        target_file_size: 2048,
        // Baaki (checkpoint, stall, manifest) default.
        ..DbOptions::default()
    }
}

// Bada limit: test ke dauran MemTable kabhi khud se flush nahi hota (sirf WAL ka rasta chalta hai).
fn no_flush() -> DbOptions {
    opts(usize::MAX)
}

fn open(dir: &TempDir, options: DbOptions) -> Db {
    Db::open_with_options(dir.path(), options).unwrap()
}

// Directory ki `.ext` files, naam ke order mein (id ke order mein, kyunki naam mein zero-padded id hai).
fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == ext))
        .collect();
    v.sort();
    v
}

// Sabse naya WAL (jisme abhi ke writes hain).
fn last_wal(dir: &TempDir) -> PathBuf {
    files(dir.path(), "wal").pop().expect("koi WAL nahi mila")
}

fn truncate(path: &Path, new_len: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_len(new_len).unwrap();
}

fn live_scan(db: &Db) -> Vec<(Vec<u8>, Vec<u8>)> {
    db.scan(&[], &[0xFF])
        .unwrap()
        .map(|item| {
            let (k, v) = item.unwrap();
            (k.to_vec(), v.to_vec())
        })
        .collect()
}

// Chhota deterministic random generator.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

// ---------- Day 3 ke behaviors (ab bhi sahi chalne chahiye) ----------

#[test]
fn db_works_as_dyn_engine() {
    let dir = tempdir().unwrap();
    let db = open(&dir, no_flush());
    let engine: &dyn Engine = &db;
    engine.put(b("k"), b("v")).unwrap();
    assert_eq!(engine.get(b"k").unwrap(), Some(b("v")));
}

#[test]
fn default_open_with_fsync_per_write_survives_reopen() {
    let dir = tempdir().unwrap();
    {
        let db = Db::open(dir.path()).unwrap();
        for i in 0..20 {
            db.put(b(&format!("k{i}")), b("v")).unwrap();
        }
    }
    let db = Db::open(dir.path()).unwrap();
    for i in 0..20 {
        assert_eq!(db.get(format!("k{i}").as_bytes()).unwrap(), Some(b("v")));
    }
}

#[test]
fn basic_operations() {
    let dir = tempdir().unwrap();
    let db = open(&dir, no_flush());
    db.put(b("a"), b("1")).unwrap();
    db.put(b("b"), b("2")).unwrap();
    db.put(b("c"), b("3")).unwrap();
    db.delete(b("b")).unwrap();
    assert_eq!(db.get(b"b").unwrap(), None);
    assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
    assert_eq!(db.get(b"zzz").unwrap(), None);
    let all: Vec<_> = db.scan(b"a", b"z").unwrap().map(|r| r.unwrap()).collect();
    assert_eq!(all, vec![(b("a"), b("1")), (b("c"), b("3"))]);
    let mut batch = WriteBatch::new();
    batch.put(b("d"), b("4"));
    batch.delete(b("a"));
    db.write_batch(batch).unwrap();
    assert_eq!(db.get(b"d").unwrap(), Some(b("4")));
    assert_eq!(db.get(b"a").unwrap(), None);
    db.write_batch(WriteBatch::new()).unwrap();
}

// 10,000 keys, delete, overwrite, bina cleanup drop, reopen: sab sahi.
#[test]
fn crash_recovery_restores_all_keys() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        for i in 0..10_000 {
            db.put(b(&format!("key{i:05}")), b(&format!("val{i}")))
                .unwrap();
        }
        for i in (0..10_000).step_by(7) {
            db.delete(b(&format!("key{i:05}"))).unwrap();
        }
        for i in (0..10_000).step_by(11) {
            db.put(b(&format!("key{i:05}")), b("naya")).unwrap();
        }
    }
    let db = open(&dir, no_flush());
    for i in 0..10_000 {
        let expected = if i % 11 == 0 {
            Some(b("naya"))
        } else if i % 7 == 0 {
            None
        } else {
            Some(b(&format!("val{i}")))
        };
        assert_eq!(
            db.get(format!("key{i:05}").as_bytes()).unwrap(),
            expected,
            "i = {i}"
        );
    }
}

// WAL ke aakhri 5 bytes kate: aakhri record chhootega, baaki milega, koi error nahi, aur aage bhi chale.
#[test]
fn torn_write_loses_only_the_last_record() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("a"), b("1")).unwrap();
        db.put(b("b"), b("2")).unwrap();
        db.put(b("c"), b("3")).unwrap();
    }
    let wal = last_wal(&dir);
    let len = fs::metadata(&wal).unwrap().len();
    truncate(&wal, len - 5);
    {
        let db = open(&dir, no_flush());
        assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
        assert_eq!(db.get(b"b").unwrap(), Some(b("2")));
        assert_eq!(db.get(b"c").unwrap(), None);
        db.put(b("d"), b("4")).unwrap();
    }
    let db = open(&dir, no_flush());
    assert_eq!(db.get(b"b").unwrap(), Some(b("2")));
    assert_eq!(db.get(b"d").unwrap(), Some(b("4")));
}

// Beech ke WAL record ka byte kharab: open Corruption de.
#[test]
fn open_fails_on_mid_file_corruption() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("a"), b("1")).unwrap();
        db.put(b("b"), b("2")).unwrap();
        db.put(b("c"), b("3")).unwrap();
    }
    let wal = last_wal(&dir);
    let mut data = fs::read(&wal).unwrap();
    // Pehla record 19 bytes ka; doosre record ka payload 19 + 9 = 28 se.
    data[28] ^= 0xFF;
    fs::write(&wal, &data).unwrap();
    let err = Db::open_with_options(dir.path(), no_flush()).unwrap_err();
    assert!(matches!(err, StorageError::Corruption(_)), "{err:?}");
}

// Aadha kata batch: uski koi key nahi milni chahiye.
#[test]
fn half_written_batch_is_dropped_entirely() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("before"), b("ok")).unwrap();
        let mut batch = WriteBatch::new();
        batch.put(b("b1"), b("1"));
        batch.put(b("b2"), b("2"));
        batch.put(b("b3"), b("3"));
        db.write_batch(batch).unwrap();
    }
    let wal = last_wal(&dir);
    let len = fs::metadata(&wal).unwrap().len();
    truncate(&wal, len - 10);
    let db = open(&dir, no_flush());
    assert_eq!(db.get(b"before").unwrap(), Some(b("ok")));
    for key in ["b1", "b2", "b3"] {
        assert_eq!(db.get(key.as_bytes()).unwrap(), None, "{key}");
    }
}

#[test]
fn complete_batch_survives_reopen() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("old"), b("x")).unwrap();
        let mut batch = WriteBatch::new();
        batch.put(b("b1"), b("1"));
        batch.delete(b("old"));
        batch.put(b("b2"), b("2"));
        db.write_batch(batch).unwrap();
    }
    let db = open(&dir, no_flush());
    assert_eq!(db.get(b"b1").unwrap(), Some(b("1")));
    assert_eq!(db.get(b"b2").unwrap(), Some(b("2")));
    assert_eq!(db.get(b"old").unwrap(), None);
}

// ---------- Day 6: flush, SSTable, manifest, recovery ----------

// flush(): data MemTable se SSTable mein jaaye, aur reopen par bhi mile.
#[test]
fn flush_moves_data_to_an_sstable() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        for i in 0..100 {
            db.put(b(&format!("k{i:03}")), b(&format!("v{i}"))).unwrap();
        }
        // Khaali stats se shuru: abhi koi table nahi.
        assert!(db.stats().l0_table_ids.is_empty());
        db.flush().unwrap();
        let stats = db.stats();
        assert_eq!(stats.l0_table_ids.len(), 1);
        assert_eq!(stats.immutable_memtables, 0);
        assert_eq!(stats.memtable_bytes, 0);
        for i in 0..100 {
            assert_eq!(
                db.get(format!("k{i:03}").as_bytes()).unwrap(),
                Some(b(&format!("v{i}")))
            );
        }
        // Khaali MemTable par flush ek aur table nahi banata.
        db.flush().unwrap();
        assert_eq!(db.stats().l0_table_ids.len(), 1);
    }
    assert_eq!(files(dir.path(), "sst").len(), 1);
    // Purana WAL hat gaya: sirf naya (khaali) WAL bacha hai.
    let wals = files(dir.path(), "wal");
    assert_eq!(wals.len(), 1);
    assert_eq!(fs::metadata(&wals[0]).unwrap().len(), 0);
    let db = open(&dir, no_flush());
    for i in 0..100 {
        assert_eq!(
            db.get(format!("k{i:03}").as_bytes()).unwrap(),
            Some(b(&format!("v{i}")))
        );
    }
}

// Plan ka checkpoint (chhota roop): bahut flush hon, restart, sab gets sahi. Model se match.
#[test]
fn many_flushes_match_a_model_before_and_after_reopen() {
    let dir = tempdir().unwrap();
    let mut model: BTreeMap<Vec<u8>, Option<Vec<u8>>> = BTreeMap::new();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let check = |db: &Db, model: &BTreeMap<Vec<u8>, Option<Vec<u8>>>| {
        for (k, v) in model {
            assert_eq!(
                db.get(k).unwrap().map(|b| b.to_vec()),
                v.clone(),
                "key {}",
                String::from_utf8_lossy(k)
            );
        }
        let expected: Vec<(Vec<u8>, Vec<u8>)> = model
            .iter()
            .filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v)))
            .collect();
        assert_eq!(live_scan(db), expected);
    };
    {
        let db = open(&dir, opts(4096));
        for i in 0..10_000u64 {
            // 500 keys par bahut overwrite aur delete: purani layers ki values ko dabana zaroori hai.
            let key = format!("key{:04}", rng.next() % 500).into_bytes();
            if rng.next() % 10 < 3 {
                db.delete(Bytes::from(key.clone())).unwrap();
                model.insert(key, None);
            } else {
                let value = format!("v{i}").into_bytes();
                db.put(Bytes::from(key.clone()), Bytes::from(value.clone()))
                    .unwrap();
                model.insert(key, Some(value));
            }
        }
        // Background flush chal rahe hain; ab bhi sab sahi dikhna chahiye.
        check(&db, &model);
        db.flush().unwrap();
        // Compaction alag thread par hai: pakadne ka mauka do, phir L0 trigger tak aur data L1 mein.
        wait_until("compaction pakad le", || {
            let stats = db.stats();
            stats.l0_table_ids.len() <= 4 && !stats.l1_table_ids.is_empty()
        });
        check(&db, &model);
    }
    let db = open(&dir, opts(4096));
    check(&db, &model);
}

// Tombstone purani layers ki value ko dabaye, flush ke baad aur reopen ke baad bhi.
#[test]
fn tombstone_shadows_older_layers() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("a"), b("1")).unwrap();
        db.put(b("b"), b("2")).unwrap();
        db.flush().unwrap();
        db.delete(b("a")).unwrap();
        // Tombstone MemTable mein, value SSTable mein.
        assert_eq!(db.get(b"a").unwrap(), None);
        assert_eq!(live_scan(&db), vec![(b"b".to_vec(), b"2".to_vec())]);
        db.flush().unwrap();
        // Dono SSTable mein: nayi table (tombstone) purani (value) ko dabaye.
        assert_eq!(db.stats().l0_table_ids.len(), 2);
        assert_eq!(db.get(b"a").unwrap(), None);
        assert_eq!(live_scan(&db), vec![(b"b".to_vec(), b"2".to_vec())]);
    }
    {
        let db = open(&dir, no_flush());
        assert_eq!(db.get(b"a").unwrap(), None);
        // Delete ke baad wapas likhna chalna chahiye.
        db.put(b("a"), b("3")).unwrap();
        assert_eq!(db.get(b"a").unwrap(), Some(b("3")));
        db.flush().unwrap();
    }
    let db = open(&dir, no_flush());
    assert_eq!(db.get(b"a").unwrap(), Some(b("3")));
}

// Flush ke beech crash ka asar: manifest mein na hone wali SSTable aur .tmp file startup par hat jaati hain.
#[test]
fn orphan_sstable_and_tmp_files_are_cleaned_up() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("k"), b("v")).unwrap();
        db.flush().unwrap();
        db.put(b("k2"), b("v2")).unwrap();
    }
    fs::write(dir.path().join("000999.sst"), b"adhoori file").unwrap();
    fs::write(dir.path().join("000998.sst.tmp"), b"adhoori tmp").unwrap();
    let db = open(&dir, no_flush());
    assert!(!dir.path().join("000999.sst").exists());
    assert!(!dir.path().join("000998.sst.tmp").exists());
    assert_eq!(db.get(b"k").unwrap(), Some(b("v")));
    assert_eq!(db.get(b"k2").unwrap(), Some(b("v2")));
}

// Flush ke baad bacha purana WAL (min_log se chhota) replay nahi hona chahiye: wahi puraani values wapas aa jaati.
#[test]
fn stale_wal_below_min_log_is_ignored() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("k"), b("naya")).unwrap();
        db.flush().unwrap();
    }
    // Pehli baar ka WAL id 1 tha aur flush par hat gaya. Use "wapas" bana do, jaise delete na ho paaya ho.
    let stale = dir.path().join("000001.wal");
    assert!(
        !stale.exists(),
        "test ki shart: id 1 wala WAL hat chuka hona chahiye"
    );
    {
        let mut wal = Wal::open(&stale, SyncMode::OsDecides).unwrap();
        wal.append(&WalRecord::Put {
            key: b("k"),
            value: b("purana"),
        })
        .unwrap();
        wal.append(&WalRecord::Put {
            key: b("ghost"),
            value: b("x"),
        })
        .unwrap();
    }
    let db = open(&dir, no_flush());
    assert_eq!(db.get(b"k").unwrap(), Some(b("naya")));
    assert_eq!(db.get(b"ghost").unwrap(), None);
    assert!(!stale.exists(), "bekaar WAL hata dena chahiye");
}

// Manifest ki SSTable gayab ho to open fail (chupchaap data chhodna galat hota).
#[test]
fn missing_sstable_fails_open() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("k"), b("v")).unwrap();
        db.flush().unwrap();
    }
    fs::remove_file(files(dir.path(), "sst").pop().unwrap()).unwrap();
    let err = Db::open_with_options(dir.path(), no_flush()).unwrap_err();
    assert!(matches!(err, StorageError::Corruption(_)), "{err:?}");
}

// Kharab SSTable block: get Err de, `None` nahi (None se lagta ki key hai hi nahi).
#[test]
fn corrupt_sstable_surfaces_an_error_not_a_missing_key() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, no_flush());
        db.put(b("k"), b("v")).unwrap();
        db.flush().unwrap();
    }
    let sst = files(dir.path(), "sst").pop().unwrap();
    let mut data = fs::read(&sst).unwrap();
    data[3] ^= 0xFF;
    fs::write(&sst, data).unwrap();
    let db = open(&dir, no_flush());
    assert!(matches!(db.get(b"k"), Err(StorageError::Corruption(_))));
}

// Ek folder ek hi Db khol sakta hai.
#[test]
fn second_open_of_same_directory_is_rejected() {
    let dir = tempdir().unwrap();
    let db = open(&dir, no_flush());
    assert!(Db::open_with_options(dir.path(), no_flush()).is_err());
    drop(db);
    assert!(Db::open_with_options(dir.path(), no_flush()).is_ok());
}

// Baar-baar open/close: ids dobara use na hon, data jama hota rahe.
#[test]
fn repeated_reopens_accumulate_data() {
    let dir = tempdir().unwrap();
    for round in 0..15 {
        let db = open(&dir, opts(1024));
        db.put(b(&format!("round{round:02}")), b("v")).unwrap();
        for old in 0..=round {
            assert_eq!(
                db.get(format!("round{old:02}").as_bytes()).unwrap(),
                Some(b("v")),
                "round {round}, old {old}"
            );
        }
    }
}

// Backpressure: flush peeche ho to writers rukte hain (deadlock nahi), aur sab data pahunchta hai.
#[test]
fn concurrent_writers_with_tight_backpressure() {
    let dir = tempdir().unwrap();
    let mut options = opts(512);
    options.max_immutables = 1;
    {
        let db = Arc::new(open(&dir, options));
        std::thread::scope(|s| {
            for t in 0..4 {
                let db = Arc::clone(&db);
                s.spawn(move || {
                    for i in 0..1500 {
                        db.put(b(&format!("t{t}-k{i:04}")), b(&format!("v{i}")))
                            .unwrap();
                    }
                    db.put(b("shared"), b(&format!("from-{t}"))).unwrap();
                });
            }
        });
        let shared = db.get(b"shared").unwrap();
        db.flush().unwrap();
        // Flush ke baad bhi wahi value (WAL order = apply order).
        assert_eq!(db.get(b"shared").unwrap(), shared);
    }
    let db = open(&dir, options);
    for t in 0..4 {
        for i in 0..1500 {
            assert_eq!(
                db.get(format!("t{t}-k{i:04}").as_bytes()).unwrap(),
                Some(b(&format!("v{i}"))),
                "t{t} k{i}"
            );
        }
    }
}

// Flush ke dauran readers ko data kabhi gayab ya peeche (purana) nahi dikhna chahiye.
#[test]
fn readers_never_see_data_vanish_during_flushes() {
    let dir = tempdir().unwrap();
    let db = Arc::new(open(&dir, opts(2048)));
    const KEYS: usize = 300;
    for i in 0..KEYS {
        db.put(b(&format!("key{i:04}")), b("00000000")).unwrap();
    }
    let stop = Arc::new(AtomicBool::new(false));
    std::thread::scope(|s| {
        // Writer: har key ki value badhata rehta hai (8 digit counter).
        {
            let (db, stop) = (Arc::clone(&db), Arc::clone(&stop));
            s.spawn(move || {
                for round in 1..=40u32 {
                    for i in 0..KEYS {
                        db.put(b(&format!("key{i:04}")), b(&format!("{round:08}")))
                            .unwrap();
                    }
                }
                stop.store(true, Ordering::SeqCst);
            });
        }
        // Readers: har key hamesha Some ho, aur value peeche na jaaye.
        for _ in 0..3 {
            let (db, stop) = (Arc::clone(&db), Arc::clone(&stop));
            s.spawn(move || {
                let mut last = vec![0u32; KEYS];
                while !stop.load(Ordering::SeqCst) {
                    for (i, seen) in last.iter_mut().enumerate() {
                        let v = db
                            .get(format!("key{i:04}").as_bytes())
                            .unwrap()
                            .unwrap_or_else(|| panic!("key{i:04} gayab ho gayi"));
                        let n: u32 = std::str::from_utf8(&v).unwrap().parse().unwrap();
                        assert!(n >= *seen, "key{i:04}: {n} < pichhla dekha hua {seen}");
                        *seen = n;
                    }
                }
            });
        }
    });
    assert!(db.metrics().flushes > 0, "koi flush hua hi nahi");
}

// Random ops + flush + reopen, model se match.
#[derive(Clone, Debug)]
enum Op {
    Put(u8, Vec<u8>),
    Delete(u8),
    Batch(Vec<(u8, Option<Vec<u8>>)>),
    Flush,
    Reopen,
    Compact,
    Get(u8),
    Scan(u8, u8),
}

fn op_strategy() -> impl Strategy<Value = Op> {
    let value = proptest::collection::vec(any::<u8>(), 0..30);
    prop_oneof![
        8 => (0u8..24, value.clone()).prop_map(|(k, v)| Op::Put(k, v)),
        3 => (0u8..24).prop_map(Op::Delete),
        2 => proptest::collection::vec((0u8..24, proptest::option::of(value)), 1..4).prop_map(Op::Batch),
        1 => Just(Op::Flush),
        1 => Just(Op::Reopen),
        1 => Just(Op::Compact),
        3 => (0u8..26).prop_map(Op::Get),
        3 => (0u8..26, 0u8..26).prop_map(|(a, b)| Op::Scan(a, b)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn matches_model_across_flushes_and_reopens(ops in proptest::collection::vec(op_strategy(), 0..80)) {
        let dir = tempdir().unwrap();
        let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
        let mut db = Some(open(&dir, opts(200)));
        for op in ops {
            match op {
                Op::Put(k, v) => {
                    model.insert(vec![k], v.clone());
                    db.as_ref().unwrap().put(Bytes::from(vec![k]), Bytes::from(v)).unwrap();
                }
                Op::Delete(k) => {
                    model.remove(&vec![k]);
                    db.as_ref().unwrap().delete(Bytes::from(vec![k])).unwrap();
                }
                Op::Batch(items) => {
                    let mut batch = WriteBatch::new();
                    for (k, v) in items {
                        match v {
                            Some(v) => {
                                model.insert(vec![k], v.clone());
                                batch.put(Bytes::from(vec![k]), Bytes::from(v));
                            }
                            None => {
                                model.remove(&vec![k]);
                                batch.delete(Bytes::from(vec![k]));
                            }
                        }
                    }
                    db.as_ref().unwrap().write_batch(batch).unwrap();
                }
                Op::Flush => db.as_ref().unwrap().flush().unwrap(),
                Op::Compact => db.as_ref().unwrap().compact().unwrap(),
                Op::Get(k) => {
                    let got = db.as_ref().unwrap().get(&[k]).unwrap().map(|b| b.to_vec());
                    prop_assert_eq!(got, model.get(&vec![k]).cloned());
                }
                Op::Scan(lo, hi) => {
                    // Random bounds (lo > hi bhi): model ki range sirf lo < hi par hoti hai, warna khaali.
                    let got: Vec<(Vec<u8>, Vec<u8>)> = db
                        .as_ref()
                        .unwrap()
                        .scan(&[lo], &[hi])
                        .unwrap()
                        .map(|r| {
                            let (k, v) = r.unwrap();
                            (k.to_vec(), v.to_vec())
                        })
                        .collect();
                    let expected: Vec<(Vec<u8>, Vec<u8>)> = if lo < hi {
                        model
                            .range(vec![lo]..vec![hi])
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    prop_assert_eq!(got, expected);
                }
                Op::Reopen => {
                    // Pehle purana Db drop (file handles + lock), phir naya.
                    drop(db.take());
                    db = Some(open(&dir, opts(200)));
                }
            }
        }
        let db = db.unwrap();
        let expected: Vec<(Vec<u8>, Vec<u8>)> = model.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        prop_assert_eq!(live_scan(&db), expected);
        for k in 0u8..24 {
            prop_assert_eq!(db.get(&[k]).unwrap().map(|b| b.to_vec()), model.get(&vec![k]).cloned());
        }
    }
}

// Plan ka asli checkpoint: 1 million puts, chhota memtable (bahut flush), restart, sab gets sahi.
// Dheema hai, isliye `cargo test -- --ignored` se chalta hai.
#[test]
#[ignore = "dheema: 1 million puts"]
fn one_million_puts_survive_restart() {
    let dir = tempdir().unwrap();
    const N: usize = 1_000_000;
    {
        let db = open(&dir, opts(1024 * 1024));
        for i in 0..N {
            db.put(b(&format!("key{i:08}")), b(&format!("value-{i}")))
                .unwrap();
        }
        assert!(
            db.stats().l0_table_ids.len() > 3,
            "bahut flush hone chahiye the"
        );
    }
    let db = open(&dir, opts(1024 * 1024));
    // Saari 1 million keys ek-ek karke.
    for i in 0..N {
        assert_eq!(
            db.get(format!("key{i:08}").as_bytes()).unwrap(),
            Some(b(&format!("value-{i}"))),
            "i = {i}"
        );
    }
    // Jo key kabhi likhi nahi, wo nahi milni chahiye.
    assert_eq!(db.get(format!("key{N:08}").as_bytes()).unwrap(), None);
}

// ---- Day 8: compaction ----

fn small_compaction_opts() -> DbOptions {
    DbOptions {
        l0_compaction_trigger: 2,
        ..opts(512)
    }
}

// Manually compact: L0 khaali, data L1 mein, aur nayi value jeete.
#[test]
fn compact_moves_l0_into_sorted_l1() {
    let dir = tempdir().unwrap();
    let db = open(&dir, opts(usize::MAX));
    for round in 0..3 {
        for i in 0..200u32 {
            db.put(b(&format!("key{i:04}")), b(&format!("v{round}-{i}")))
                .unwrap();
        }
        db.flush().unwrap();
    }
    assert_eq!(db.stats().l0_table_ids.len(), 3);
    db.compact().unwrap();
    let stats = db.stats();
    assert!(stats.l0_table_ids.is_empty(), "{stats:?}");
    assert!(
        stats.l1_table_ids.len() > 1,
        "target size chhota hai, kai files chahiye: {stats:?}"
    );
    let all = live_scan(&db);
    assert_eq!(all.len(), 200);
    assert_eq!(all[7], (b"key0007".to_vec(), b"v2-7".to_vec()));
    assert_eq!(db.get(b"key0199").unwrap(), Some(b("v2-199")));
    // Compact dobara: kuch nahi karna.
    db.compact().unwrap();
    assert_eq!(db.stats().l1_table_ids, stats.l1_table_ids);
}

// Tombstone compaction ke baad disk se gayab, aur reopen par bhi delete hi dikhe.
#[test]
fn compaction_drops_tombstones_and_survives_reopen() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, opts(usize::MAX));
        for i in 0..100u32 {
            db.put(b(&format!("k{i:03}")), b("x")).unwrap();
        }
        db.flush().unwrap();
        db.compact().unwrap();
        // L1 mein 100 keys. Aadhi delete karo; tombstone L0 mein aayega aur compaction se L1 ke saath milega.
        for i in 0..50u32 {
            db.delete(b(&format!("k{i:03}"))).unwrap();
        }
        db.flush().unwrap();
        db.compact().unwrap();
        assert!(db.stats().l0_table_ids.is_empty());
        assert_eq!(db.get(b"k010").unwrap(), None);
        assert_eq!(db.get(b"k060").unwrap(), Some(b("x")));
        assert_eq!(live_scan(&db).len(), 50);
    }
    let db = open(&dir, opts(usize::MAX));
    assert_eq!(db.get(b"k010").unwrap(), None);
    assert_eq!(db.get(b"k099").unwrap(), Some(b("x")));
    assert_eq!(live_scan(&db).len(), 50);
    // Sab keys delete: L1 poori khaali ho jaaye.
    for i in 50..100u32 {
        db.delete(b(&format!("k{i:03}"))).unwrap();
    }
    db.flush().unwrap();
    db.compact().unwrap();
    assert!(db.stats().l1_table_ids.is_empty());
    assert!(live_scan(&db).is_empty());
}

// Compaction purani file delete kar de, tab bhi pehle se khula scan chalta rahe.
#[test]
fn open_scan_survives_compaction() {
    let dir = tempdir().unwrap();
    let db = open(&dir, opts(usize::MAX));
    for i in 0..300u32 {
        db.put(b(&format!("key{i:04}")), b("old")).unwrap();
    }
    db.flush().unwrap();
    let mut scan = db.scan(&[], &[0xFF]).unwrap();
    for i in 0..10u32 {
        assert_eq!(scan.next().unwrap().unwrap().0, b(&format!("key{i:04}")));
    }
    db.compact().unwrap();
    let mut rest = 0;
    for item in scan {
        item.unwrap();
        rest += 1;
    }
    assert_eq!(rest, 290);
}

// Kai flush + automatic compaction ke saath bhi sab sahi, aur file ginti bounded.
#[test]
fn background_compaction_keeps_tables_bounded() {
    let dir = tempdir().unwrap();
    let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let db = open(&dir, small_compaction_opts());
    for i in 0..5_000u32 {
        let k = format!("key{:03}", (i * 7) % 300).into_bytes();
        let v = format!("value-{i}").into_bytes();
        db.put(Bytes::from(k.clone()), Bytes::from(v.clone()))
            .unwrap();
        model.insert(k, v);
    }
    db.flush().unwrap();
    db.compact().unwrap();
    let expected: Vec<_> = model.into_iter().collect();
    assert_eq!(live_scan(&db), expected);
    // 5,000 overwrite ke baad bhi file ginti chhoti: sirf 300 live keys.
    let stats = db.stats();
    assert!(stats.l0_table_ids.is_empty());
    assert!(stats.l1_table_ids.len() < 40, "{stats:?}");
}

// Manifest mein na hone wali file (compaction beech mein crash) startup par hat jaaye, data wahi rahe.
#[test]
fn orphan_compaction_output_is_cleaned() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, opts(usize::MAX));
        db.put(b("a"), b("1")).unwrap();
        db.flush().unwrap();
        db.compact().unwrap();
    }
    fs::write(dir.path().join("999999.sst"), b"adhoora").unwrap();
    fs::write(dir.path().join("888888.sst.tmp"), b"adhoora").unwrap();
    let db = open(&dir, opts(usize::MAX));
    assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
    assert!(!dir.path().join("999999.sst").exists());
    assert!(!dir.path().join("888888.sst.tmp").exists());
}

// Plan ka checkpoint: 5 million random overwrite ke baad disk usage bounded.
// Dheema hai: `cargo test --release -p wisedb-storage five_million -- --ignored`
#[test]
#[ignore = "dheema: 5 million overwrites"]
fn five_million_overwrites_keep_disk_bounded() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        memtable_size_limit: 1024 * 1024,
        sstable: SsTableOptions::default(),
        target_file_size: 2 * 1024 * 1024,
        ..opts(0)
    };
    let db = open(&dir, options);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    const KEYS: u64 = 100_000;
    const N: u64 = 5_000_000;
    let mut peak: u64 = 0;
    for i in 0..N {
        let key = format!("key{:08}", rng.next() % KEYS);
        db.put(b(&key), b(&format!("value-{i:010}-padding-padding")))
            .unwrap();
        if i % 250_000 == 0 {
            peak = peak.max(dir_size(dir.path()));
        }
    }
    db.flush().unwrap();
    db.compact().unwrap();
    let final_size = dir_size(dir.path());
    peak = peak.max(final_size);
    // Live data ~ 100k keys * ~60 bytes ~ 6 MB. Bina compaction ke 5M writes ~ 350 MB hote.
    assert!(final_size < 20 * 1024 * 1024, "final {final_size}");
    assert!(peak < 80 * 1024 * 1024, "peak {peak}");
    let live = live_scan(&db).len() as u64;
    assert!(live > KEYS * 99 / 100 && live <= KEYS, "live {live}");
}

// Directory ki saari files ka total size.
fn dir_size(dir: &std::path::Path) -> u64 {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

// Lagataar writes ke dauran L0 bounded rahe: compaction alag thread par hai, to seema ab stop trigger hai (aur jo
// MemTables pehle se frozen the wo uske upar flush ho sakte hain).
#[test]
fn l0_stays_bounded_under_continuous_writes() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        l0_slowdown_trigger: 6,
        l0_stop_trigger: 8,
        l0_slowdown_micros: 100,
        ..opts(1024)
    };
    let limit = options.l0_stop_trigger + options.max_immutables;
    let db = open(&dir, options);
    let mut worst = 0;
    for i in 0..20_000u32 {
        db.put(
            b(&format!("key{:04}", i % 700)),
            b(&format!("value-{i:08}")),
        )
        .unwrap();
        // Har kuch writes par L0 ginti dekho.
        if i % 50 == 0 {
            worst = worst.max(db.stats().l0_table_ids.len());
        }
    }
    assert!(worst <= limit, "L0 {worst} tak badha, limit {limit}");
    db.flush().unwrap();
    wait_until("compaction hui", || !db.stats().l1_table_ids.is_empty());
}

// ---- Day 46: checkpoint, compaction thread, stall, rate limit, manifest ----

// Sleep-based assert nahi: shart poll karo, lambi timeout ke saath.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "intezaar khatam: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// Test picker: `paused` ho to background compaction "ruki" rehti hai, warna asli niyam.
struct PausablePicker {
    paused: AtomicBool,
    inner: LeveledPicker,
}

impl CompactionPicker for PausablePicker {
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob> {
        if self.paused.load(Ordering::SeqCst) {
            return None;
        }
        self.inner.pick(input)
    }
}

fn pause_compaction(db: &Db, trigger: usize) -> Arc<PausablePicker> {
    let picker = Arc::new(PausablePicker {
        paused: AtomicBool::new(true),
        inner: LeveledPicker {
            l0_trigger: trigger,
            l1_bytes: u64::MAX,
            multiplier: 10,
            max_levels: 7,
        },
    });
    db.set_picker(picker.clone());
    picker
}

// `n` alag L0 tables banao.
fn make_l0_tables(db: &Db, n: usize) {
    for t in 0..n {
        db.put(b(&format!("table{t:02}")), b("v")).unwrap();
        db.flush().unwrap();
    }
}

#[test]
fn idle_db_flushes_after_max_wal_age() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        max_wal_age_secs: 1,
        ..no_flush()
    };
    let db = open(&dir, options);
    let written = Instant::now();
    db.put(b("akela"), b("write")).unwrap();
    // Koi aur write nahi, memtable bharne se bahut door: flush sirf umar ki wajah se ho sakta hai.
    wait_until("time-based flush", || db.metrics().flushes == 1);
    assert!(
        written.elapsed() >= Duration::from_millis(900),
        "umar se pehle hi flush ho gaya"
    );
    assert_eq!(db.stats().memtable_bytes, 0);
    assert_eq!(db.metrics().checkpoint_rotations, 1);
    // Purana WAL hat chuka, naya khaali.
    wait_until("purana WAL hate", || {
        let wals = files(dir.path(), "wal");
        wals.len() == 1 && fs::metadata(&wals[0]).is_ok_and(|m| m.len() == 0)
    });
    assert_eq!(db.get(b"akela").unwrap(), Some(b("write")));
}

#[test]
fn wal_size_limit_forces_a_flush_in_both_sync_paths() {
    // OsDecides = `Wal` ka apna counter; EveryWrite = group commit ka counter.
    for sync_mode in [SyncMode::OsDecides, SyncMode::EveryWrite] {
        let dir = tempdir().unwrap();
        let options = DbOptions {
            max_wal_bytes: 2000,
            sync_mode,
            ..no_flush()
        };
        let db = open(&dir, options);
        for i in 0..100u32 {
            db.put(b("wahi-key"), b(&format!("value-{i:040}"))).unwrap();
        }
        db.flush().unwrap();
        let m = db.metrics();
        // ~70 bytes per record * 100 = ~7000 bytes -> 3 baar seema paar.
        assert!(m.checkpoint_rotations >= 3, "{sync_mode:?}: {m}");
        for wal in files(dir.path(), "wal") {
            // `flush` purani WAL mitne se pehle lautta hai: list ke baad file gayab ho sakti hai.
            assert!(fs::metadata(wal).map_or(true, |m| m.len() < 2100));
        }
        assert_eq!(
            db.get(b"wahi-key").unwrap(),
            Some(b(&format!("value-{:040}", 99)))
        );
    }
}

// Compaction filter jo gate khulne tak compaction ko beech mein rok kar rakhta hai.
#[derive(Default)]
struct Blocker {
    open: Mutex<bool>,
    cv: Condvar,
    // Jis thread par compaction chali.
    thread: Mutex<Option<String>>,
}

struct BlockingFilter(Arc<Blocker>);
struct BlockingSession(Arc<Blocker>);

impl CompactionFilter for BlockingFilter {
    fn expand_range(&self, lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>) {
        (lo.to_vec(), hi.to_vec())
    }
    fn begin(&self) -> Box<dyn CompactionSession> {
        Box::new(BlockingSession(self.0.clone()))
    }
}

impl CompactionSession for BlockingSession {
    fn keep(&mut self, _key: &[u8], _entry: &Entry) -> crate::Result<bool> {
        *self.0.thread.lock().unwrap() = std::thread::current().name().map(String::from);
        let guard = self.0.open.lock().unwrap();
        // Safety timeout: test fail ho to bhi hamesha ke liye na atke.
        let _ = self
            .0
            .cv
            .wait_timeout_while(guard, Duration::from_secs(120), |open| !*open)
            .unwrap();
        Ok(true)
    }
}

#[test]
fn flush_is_not_blocked_by_a_running_compaction() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        l0_compaction_trigger: 1,
        compaction_threads: 2,
        ..no_flush()
    };
    let db = Arc::new(open(&dir, options));
    let blocker = Arc::new(Blocker::default());
    db.set_compaction_filter(Arc::new(BlockingFilter(blocker.clone())));
    make_l0_tables(&db, 2);
    wait_until("compaction shuru", || {
        blocker.thread.lock().unwrap().is_some()
    });
    let name = blocker.thread.lock().unwrap().clone().unwrap();
    assert!(
        name.starts_with("wisedb-compact-"),
        "compaction {name} par chali"
    );
    // Compaction abhi ruki hui hai. Flush phir bhi poore hone chahiye.
    let (tx, rx) = std::sync::mpsc::channel();
    let writer = {
        let db = db.clone();
        std::thread::spawn(move || {
            for t in 0..5 {
                db.put(b(&format!("baad{t}")), b("v")).unwrap();
                db.flush().unwrap();
            }
            tx.send(()).unwrap();
        })
    };
    let finished = rx.recv_timeout(Duration::from_secs(30)).is_ok();
    let l0 = db.stats().l0_table_ids.len();
    *blocker.open.lock().unwrap() = true;
    blocker.cv.notify_all();
    writer.join().unwrap();
    assert!(finished, "compaction ne flush ko rok diya");
    assert!(l0 >= 7, "L0 = {l0}");
    // Ruki compaction ke dauran aaye tables baad mein compact hote hain, data poora rehta hai.
    wait_until("L0 khaali ho", || db.stats().l0_table_ids.len() <= 1);
    assert_eq!(live_scan(&db).len(), 7);
}

#[test]
fn slowdown_trigger_delays_each_write() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        l0_compaction_trigger: 1,
        l0_slowdown_trigger: 3,
        l0_stop_trigger: 100,
        l0_slowdown_micros: 2000,
        ..no_flush()
    };
    let db = open(&dir, options);
    let _picker = pause_compaction(&db, 1);
    make_l0_tables(&db, 2);
    db.put(b("tez"), b("v")).unwrap();
    assert_eq!(db.metrics().write_slowdowns, 0, "trigger se neeche delay");
    make_l0_tables(&db, 1);
    let before = db.metrics();
    for i in 0..10 {
        db.put(b(&format!("dheema{i}")), b("v")).unwrap();
    }
    let after = db.metrics();
    assert_eq!(after.write_slowdowns - before.write_slowdowns, 10);
    assert!(
        after.stall_micros - before.stall_micros >= 20_000,
        "{after}"
    );
    assert_eq!(after.write_stops, 0);
}

#[test]
fn stop_trigger_blocks_writes_until_compaction_catches_up() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        l0_compaction_trigger: 1,
        l0_slowdown_trigger: 3,
        l0_stop_trigger: 4,
        l0_slowdown_micros: 10,
        ..opts(256)
    };
    let db = Arc::new(open(&dir, options));
    let picker = pause_compaction(&db, 1);
    const N: u32 = 500;
    let writer = {
        let db = db.clone();
        std::thread::spawn(move || {
            for i in 0..N {
                db.put(b(&format!("key{i:05}")), b("0123456789012345"))
                    .unwrap();
            }
        })
    };
    wait_until("writer ruke (ya khatam ho)", || {
        db.metrics().write_stops >= 1 || writer.is_finished()
    });
    // Frozen MemTables flush ho jaayein, phir haalat jam jaati hai.
    wait_until("flush khatam", || db.stats().immutable_memtables == 0);
    assert!(!writer.is_finished(), "stop trigger par writes ruke nahi");
    let l0 = db.stats().l0_table_ids.len();
    assert!((4..=6).contains(&l0), "L0 = {l0}");
    assert!(db.metrics().puts < u64::from(N));
    // Compaction chalu: writer aage badhe aur sab likha mile.
    picker.paused.store(false, Ordering::SeqCst);
    wait_until("writer poora ho", || writer.is_finished());
    writer.join().unwrap();
    assert_eq!(live_scan(&db).len(), N as usize);
    let m = db.metrics();
    assert!(m.stall_micros > 0 && m.write_stops >= 1, "{m}");
}

// Ulti-seedhi settings (stop <= compaction trigger) se writes hamesha ke liye nahi atakne chahiye.
#[test]
fn stop_trigger_below_compaction_trigger_does_not_deadlock() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        l0_compaction_trigger: 4,
        l0_slowdown_trigger: 1,
        l0_stop_trigger: 1,
        l0_slowdown_micros: 1,
        ..opts(256)
    };
    let db = Arc::new(open(&dir, options));
    let writer = {
        let db = db.clone();
        std::thread::spawn(move || {
            for i in 0..500u32 {
                db.put(b(&format!("key{i:05}")), b("0123456789012345"))
                    .unwrap();
            }
        })
    };
    wait_until("writer atka nahi", || writer.is_finished());
    writer.join().unwrap();
}

// ~100 KB ke do L0 tables.
fn load_two_tables(db: &Db) {
    for t in 0..2 {
        for i in 0..500u32 {
            db.put(b(&format!("key{i:05}-{t}")), Bytes::from(vec![b'x'; 90]))
                .unwrap();
        }
        db.flush().unwrap();
    }
}

#[test]
fn compaction_respects_the_rate_limit() {
    let dir = tempdir().unwrap();
    const RATE: u64 = 200_000;
    let options = DbOptions {
        compaction_rate_bytes: RATE,
        ..no_flush()
    };
    let db = open(&dir, options);
    load_two_tables(&db);
    let started = Instant::now();
    db.compact().unwrap();
    let took = started.elapsed().as_secs_f64();
    let m = db.metrics();
    // 1000 entries * 100 bytes, padhna + likhna.
    assert_eq!(m.compaction_bytes, 200_000);
    // Burst (100 ms) ke alawa har byte rate par: ~0.9 s. Upar ki seema dheeli (loaded machine).
    let floor = (m.compaction_bytes - RATE / 10) as f64 / RATE as f64;
    assert!(took >= floor * 0.95, "{took} s, kam se kam {floor} s");
    assert!(took < 60.0, "{took} s");
    assert!(m.compaction_throttle_micros > 0, "{m}");
    assert_eq!(live_scan(&db).len(), 1000);
}

// Bahut dheemi compaction ke beech drop: turant band ho, aadhi output na bache, data poora rahe.
#[test]
fn drop_abandons_a_throttled_compaction() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        compaction_rate_bytes: 1000,
        l0_compaction_trigger: 1,
        ..no_flush()
    };
    {
        let db = open(&dir, options);
        // Har value 100 KB: limiter ka ek hi intezaar ~100 s ka, merge loop ka apna shutdown check wahan nahi pahunchta.
        for t in 0..2 {
            db.put(b(&format!("bada{t}")), Bytes::from(vec![b'x'; 100_000]))
                .unwrap();
            db.flush().unwrap();
        }
        wait_until("compaction shuru", || db.metrics().compaction_bytes > 0);
        let started = Instant::now();
        drop(db);
        assert!(started.elapsed() < Duration::from_secs(60));
    }
    assert_eq!(files(dir.path(), "sst").len(), 2);
    let db = open(&dir, no_flush());
    assert_eq!(live_scan(&db).len(), 2);
}

#[test]
fn manifest_is_rewritten_through_the_engine() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        max_manifest_bytes: 200,
        ..no_flush()
    };
    {
        let db = open(&dir, options);
        for round in 0..10 {
            db.put(b(&format!("round{round}")), b("v")).unwrap();
            db.flush().unwrap();
            db.compact().unwrap();
        }
        assert!(db.metrics().manifest_rewrites > 0, "{}", db.metrics());
    }
    assert!(dir.path().join("CURRENT").exists());
    let db = open(&dir, options);
    assert_eq!(live_scan(&db).len(), 10);
}

// Picker hook: galat job (naya L0 akela, ya overlap wali L1 chhodna) Err de aur data waisa hi rahe.
#[test]
fn unsafe_compaction_jobs_are_refused() {
    // `force` par hi job do, taaki background thread na chhede.
    struct Bad(fn(&PickInput<'_>) -> Vec<u64>);
    impl CompactionPicker for Bad {
        fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob> {
            input.force.then(|| CompactionJob {
                kind: crate::compaction::JobKind::Merge,
                inputs: (self.0)(input),
                output_level: 1,
                score: 1.0,
            })
        }
    }
    // Naya L0 + saari L1: L1 wali shart poori hai, sirf L0 ka kram galat hai.
    let newest_l0_only: fn(&PickInput<'_>) -> Vec<u64> = |i| {
        let l1 = i.levels[1].iter().map(|t| t.id);
        std::iter::once(i.levels[0][0].id).chain(l1).collect()
    };
    let l0_without_l1: fn(&PickInput<'_>) -> Vec<u64> =
        |i| i.levels[0].iter().map(|t| t.id).collect();
    for bad in [newest_l0_only, l0_without_l1] {
        let dir = tempdir().unwrap();
        let db = open(&dir, no_flush());
        db.put(b("k"), b("l1")).unwrap();
        db.flush().unwrap();
        db.compact().unwrap();
        for v in ["purana", "naya"] {
            db.put(b("k"), b(v)).unwrap();
            db.flush().unwrap();
        }
        let before = db.stats();
        db.set_picker(Arc::new(Bad(bad)));
        let err = db.compact().unwrap_err();
        assert!(matches!(err, StorageError::Corruption(_)), "{err:?}");
        assert_eq!(db.stats().l0_table_ids, before.l0_table_ids);
        assert_eq!(db.stats().l1_table_ids, before.l1_table_ids);
        assert_eq!(db.get(b"k").unwrap(), Some(b("naya")));
    }
}

// ---- Day 12: group commit, block cache ----

// EveryWrite mein kai threads: sab writes durable (reopen par sab maujood), aur sync_all writes se kam.
#[test]
fn group_commit_shares_fsyncs_between_concurrent_writers() {
    let dir = tempdir().unwrap();
    const THREADS: usize = 8;
    const PER_THREAD: usize = 60;
    let syncs = {
        let options = DbOptions {
            sync_mode: SyncMode::EveryWrite,
            ..opts(usize::MAX)
        };
        let db = Arc::new(open(&dir, options));
        let handles: Vec<_> = (0..THREADS)
            .map(|t| {
                let db = Arc::clone(&db);
                std::thread::spawn(move || {
                    for i in 0..PER_THREAD {
                        db.put(b(&format!("t{t}-{i:04}")), b("v")).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        db.stats().group_syncs
    };
    eprintln!(
        "group commit: {syncs} syncs, {} writes",
        THREADS * PER_THREAD
    );
    assert!(syncs >= 1);
    assert!(
        syncs < (THREADS * PER_THREAD / 2) as u64,
        "{syncs} syncs {} writes ke liye: group commit ne kuch baanta hi nahi",
        THREADS * PER_THREAD
    );
    let db = open(&dir, opts(usize::MAX));
    for t in 0..THREADS {
        for i in 0..PER_THREAD {
            assert_eq!(
                db.get(format!("t{t}-{i:04}").as_bytes()).unwrap(),
                Some(b("v"))
            );
        }
    }
}

// Group commit ke saath rotation/flush (chhota memtable) bhi sahi: kuch gum nahi, restart ke baad bhi.
#[test]
fn group_commit_survives_rotation_and_reopen() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        sync_mode: SyncMode::EveryWrite,
        ..opts(2048)
    };
    {
        let db = Arc::new(open(&dir, options));
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let db = Arc::clone(&db);
                std::thread::spawn(move || {
                    for i in 0..150 {
                        db.put(b(&format!("t{t}-{i:04}")), b(&format!("value-{i}")))
                            .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    }
    let db = open(&dir, options);
    for t in 0..4 {
        for i in 0..150 {
            assert_eq!(
                db.get(format!("t{t}-{i:04}").as_bytes()).unwrap(),
                Some(b(&format!("value-{i}")))
            );
        }
    }
}

// Cache band (0 bytes) ho tab bhi sab sahi.
#[test]
fn db_works_with_block_cache_disabled() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        block_cache_bytes: 0,
        ..opts(1024)
    };
    let db = open(&dir, options);
    for i in 0..500u32 {
        db.put(b(&format!("k{i:04}")), b("v")).unwrap();
    }
    db.flush().unwrap();
    db.compact().unwrap();
    assert_eq!(db.get(b"k0250").unwrap(), Some(b("v")));
    assert_eq!(live_scan(&db).len(), 500);
}

// ---- Day 13: config, metrics ----

// Race jo CI (ubuntu) par metrics_count_operations ko kabhi-kabhi tod deta tha: flush() jaise hi immutable hat jaye lautta hai,
// par counter pehle swap ke BAAD badhta tha. Yahan flusher ko swap ke turant baad ek channel par rok dete hain (koi sleep
// nahi): flush() tab bhi lautna chahiye aur counter 1 dikhna chahiye, kyunki counter swap se pehle badhta hai.
#[test]
fn flush_counter_is_visible_as_soon_as_flush_returns() {
    let dir = tempdir().unwrap();
    let db = open(&dir, opts(usize::MAX));
    db.put(b("k"), b("v")).unwrap();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    // Hook: swap ho gaya, flusher yahin ruka rahe jab tak test release na kare (10 s ka safety timeout).
    db.set_after_swap_hook(Arc::new(move || {
        let _ = release_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recv_timeout(std::time::Duration::from_secs(10));
    }));
    db.flush().unwrap();
    // Flusher abhi hook mein ruka hai; counter pehle se badha hona chahiye.
    assert_eq!(db.metrics().flushes, 1);
    let _ = release_tx.send(());
}

// Counters har kaam par badhte hain aur snapshot mein dikhte hain.
#[test]
fn metrics_count_operations() {
    let dir = tempdir().unwrap();
    let db = open(&dir, opts(usize::MAX));
    assert_eq!(db.metrics(), crate::MetricsSnapshot::default());
    for i in 0..100u32 {
        db.put(b(&format!("k{i:03}")), b("v")).unwrap();
    }
    db.delete(b("k000")).unwrap();
    let mut batch = WriteBatch::new();
    batch.put(b("x"), b("1"));
    batch.put(b("y"), b("2"));
    db.write_batch(batch).unwrap();
    db.write_batch(WriteBatch::new()).unwrap();
    assert_eq!(db.get(b"k001").unwrap(), Some(b("v")));
    assert_eq!(db.get(b"k000").unwrap(), None);
    assert_eq!(db.get(b"missing").unwrap(), None);
    let _ = db.scan(b"a", b"z").unwrap().count();
    let m = db.metrics();
    assert_eq!((m.puts, m.deletes, m.batches, m.batch_ops), (100, 1, 1, 2));
    assert_eq!((m.gets, m.get_hits, m.scans), (3, 1, 1));
    assert_eq!((m.flushes, m.compactions), (0, 0));
    // Flush aur compaction ginte hain.
    db.flush().unwrap();
    assert_eq!(db.metrics().flushes, 1);
    db.compact().unwrap();
    assert_eq!(db.metrics().compactions, 1);
    // Ab data SSTable mein: Bloom aur cache ginte hain. Maujood keys ke baad na-maujood keys par filter bachaye.
    let before = db.metrics();
    for i in 0..200u32 {
        let _ = db.get(format!("absent{i:03}").as_bytes()).unwrap();
    }
    let after = db.metrics();
    assert!(after.bloom_skips >= before.bloom_skips);
    assert!(after.gets - before.gets == 200);
    // Filter ka kaam: range ke andar ki na-maujood keys mein se zyadatar skip.
    let mut skipped = 0;
    for i in 0..200u32 {
        let before = db.metrics().bloom_skips;
        let _ = db.get(format!("k{i:03}x").as_bytes()).unwrap();
        skipped += db.metrics().bloom_skips - before;
    }
    assert!(skipped > 150, "bloom ne sirf {skipped}/200 skip kiye");
    assert!(db.metrics().to_string().contains("puts=100"));
}

// Block cache ke hits/misses metrics mein.
#[test]
fn metrics_include_block_cache() {
    let dir = tempdir().unwrap();
    let db = open(&dir, opts(usize::MAX));
    for i in 0..300u32 {
        db.put(b(&format!("k{i:04}")), b("value")).unwrap();
    }
    db.flush().unwrap();
    for _ in 0..3 {
        assert_eq!(db.get(b"k0100").unwrap(), Some(b("value")));
    }
    let m = db.metrics();
    assert_eq!(m.block_cache_misses, 1);
    assert_eq!(m.block_cache_hits, 2);
    // Day 45: capacity 0 karne par bhari hui block nikalti hai aur eviction metrics mein dikhti hai.
    assert_eq!(m.block_cache_evictions, 0);
    db.set_block_cache_capacity(0);
    assert_eq!(db.metrics().block_cache_evictions, 1);
}

// Galat options par open Err (config se bachi huyi galti bhi).
#[test]
fn open_rejects_invalid_options() {
    let dir = tempdir().unwrap();
    let result = Db::open_with_options(
        dir.path(),
        DbOptions {
            max_immutables: 0,
            ..opts(1024)
        },
    );
    assert!(matches!(result, Err(crate::StorageError::InvalidConfig(_))));
}

// TOML se aayi options se Db khule aur chale.
#[test]
fn db_opens_from_toml_options() {
    let dir = tempdir().unwrap();
    let options = DbOptions::from_toml_str(
        "memtable_size_limit = 2048\nsync_mode = \"os_decides\"\nl0_compaction_trigger = 2\n[sstable]\nblock_size = 256",
    )
    .unwrap();
    let db = open(&dir, options);
    for i in 0..400u32 {
        db.put(b(&format!("k{i:04}")), b("v")).unwrap();
    }
    db.flush().unwrap();
    assert_eq!(live_scan(&db).len(), 400);
    assert!(db.metrics().flushes >= 1);
}

// ---- Async fsync late (decision 0056): atki disk par loss window seemit ----

// Pehla fsync `release` tak atka hua db. Lautata hai: db, "fsync shuru hua" ka signal, aur chhodne wala sender.
fn db_with_stuck_fsync(
    dir: &tempfile::TempDir,
    max_late_ms: u64,
) -> (
    Arc<Db>,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let options = DbOptions {
        sync_mode: SyncMode::EveryWrite,
        async_sync_ms: 1,
        async_max_late_ms: max_late_ms,
        ..opts(usize::MAX)
    };
    let db = Arc::new(open(dir, options));
    let (started_tx, started) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(Some(release_rx));
    db.set_before_sync_hook(Arc::new(move || {
        // Sirf pehla fsync atke: `take` ke baad wale seedhe nikal jaate hain.
        let first = gate.lock().unwrap().take();
        if let Some(rx) = first {
            let _ = started_tx.send(());
            let _ = rx.recv();
        }
    }));
    (db, started, release)
}

// Ek Async write alag thread par; `Receiver` mein tab aata hai jab write lautti hai.
fn async_put_in_thread(db: &Arc<Db>, key: &str) -> std::sync::mpsc::Receiver<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let db = Arc::clone(db);
    let mut batch = WriteBatch::new();
    batch.put(b(key), b("v"));
    std::thread::spawn(move || {
        db.write_batch_with(batch, Durability::Async).unwrap();
        let _ = tx.send(());
    });
    rx
}

#[test]
fn async_writers_wait_once_the_fsync_is_too_late() {
    let dir = tempdir().unwrap();
    let (db, started, release) = db_with_stuck_fsync(&dir, 20);
    let patience = std::time::Duration::from_secs(10);
    // Pehli write turant ack hoti hai; syncer uska fsync shuru karke atak jaata hai.
    async_put_in_thread(&db, "a")
        .recv_timeout(patience)
        .unwrap();
    started.recv_timeout(patience).unwrap();
    // Seema (1 + 20 ms) paar hone tak metric dekhte raho: chal rahe fsync wali write bhi ginti mein honi chahiye.
    let deadline = std::time::Instant::now() + patience;
    while db.metrics().async_lag_ms < 21 {
        assert!(
            std::time::Instant::now() < deadline,
            "lag metric badhi hi nahi"
        );
        std::thread::yield_now();
    }
    let second = async_put_in_thread(&db, "b");
    // Loaded machine par thread der se chalta hai: tay waqt nahi, counter ka intezaar.
    let deadline = std::time::Instant::now() + patience;
    while db.metrics().async_backpressure == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "backpressure laga hi nahi"
        );
        std::thread::yield_now();
    }
    assert!(
        second
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "fsync atka hai aur late: naya Async ack nahi hona chahiye"
    );
    release.send(()).unwrap();
    second.recv_timeout(patience).unwrap();
    assert_eq!(db.metrics().async_backpressure, 1);
}

#[test]
fn async_writers_never_wait_when_the_late_limit_is_off() {
    let dir = tempdir().unwrap();
    let (db, started, release) = db_with_stuck_fsync(&dir, 0);
    let patience = std::time::Duration::from_secs(10);
    async_put_in_thread(&db, "a")
        .recv_timeout(patience)
        .unwrap();
    started.recv_timeout(patience).unwrap();
    let deadline = std::time::Instant::now() + patience;
    while db.metrics().async_lag_ms < 21 {
        assert!(
            std::time::Instant::now() < deadline,
            "lag metric badhi hi nahi"
        );
        std::thread::yield_now();
    }
    async_put_in_thread(&db, "b")
        .recv_timeout(patience)
        .unwrap();
    assert_eq!(db.metrics().async_backpressure, 0);
    release.send(()).unwrap();
}

// ---- Group commit delay (decision 0062) ----

fn delayed_db(dir: &tempfile::TempDir, delay_us: u64, siblings: u64) -> Arc<Db> {
    let options = DbOptions {
        sync_mode: SyncMode::EveryWrite,
        commit_delay_us: delay_us,
        commit_siblings: siblings,
        ..opts(usize::MAX)
    };
    Arc::new(open(dir, options))
}

fn deferred_put(db: &Db, key: &str) -> u64 {
    let mut batch = WriteBatch::new();
    batch.put(b(key), b("v"));
    db.write_batch_deferred(batch).unwrap()
}

#[test]
fn commit_delay_lets_a_later_write_join_the_same_fsync() {
    let dir = tempdir().unwrap();
    let db = delayed_db(&dir, 1_000_000, 2);
    deferred_put(&db, "a");
    let second = deferred_put(&db, "b");
    let leader = std::thread::spawn({
        let db = Arc::clone(&db);
        move || db.wait_durable(second).unwrap()
    });
    // Leader delay mein pahunch jaaye (`syncing`), tabhi teesri write: bina delay ke wo is fsync mein nahi aa sakti.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !db.has_sync_leader() {
        assert!(Instant::now() < deadline, "koi leader bana hi nahi");
        std::thread::yield_now();
    }
    let third = deferred_put(&db, "c");
    leader.join().unwrap();
    assert!(db.durable_ticket() >= third);
    assert_eq!(db.stats().group_syncs, 1);
}

#[test]
fn commit_delay_skips_a_writer_without_enough_siblings() {
    let dir = tempdir().unwrap();
    let db = delayed_db(&dir, 1_000_000, 3);
    deferred_put(&db, "a");
    let second = deferred_put(&db, "b");
    let started = Instant::now();
    db.wait_durable(second).unwrap();
    // 2 < 3 siblings: 1 second ka delay nahi lagna chahiye.
    assert!(started.elapsed() < Duration::from_millis(900));
}

// ---- MemTable insert `write` lock ke bahar (decision 0061) ----

// Ek MVCC-jaisi write jo WAL mein pahunch kar MemTable insert se pehle atki hai. Lautata hai: chhodne wala sender, aur
// write ka thread.
fn write_stuck_before_insert(
    db: &Arc<Db>,
    key: &str,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let (reached_tx, reached) = std::sync::mpsc::channel();
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(Some(gate));
    db.set_before_insert_hook(Arc::new(move || {
        // Sirf pehli write atke.
        let first = gate.lock().unwrap().take();
        if let Some(rx) = first {
            let _ = reached_tx.send(());
            let _ = rx.recv();
        }
    }));
    let mut batch = WriteBatch::new();
    batch.put(b(key), b("v"));
    let writer = {
        let db = Arc::clone(db);
        std::thread::spawn(move || {
            db.write_versions_deferred(batch, Durability::Async)
                .unwrap();
        })
    };
    reached
        .recv_timeout(std::time::Duration::from_secs(30))
        .unwrap();
    (release, writer)
}

// Flush beech mein aaye to adhoore insert ka intezaar kare: warna record us MemTable mein girta jo flush ho kar ja chuka,
// uska WAL mit jaata, aur ack hui write hamesha ke liye gum.
#[test]
fn flush_waits_for_an_insert_that_is_still_on_its_way() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        sync_mode: SyncMode::EveryWrite,
        ..opts(usize::MAX)
    };
    {
        let db = Arc::new(open(&dir, options));
        db.put(b("a"), b("v")).unwrap();
        let (release, writer) = write_stuck_before_insert(&db, "k");
        let (tx, flushed) = std::sync::mpsc::channel();
        let flusher = {
            let db = Arc::clone(&db);
            std::thread::spawn(move || {
                db.flush().unwrap();
                let _ = tx.send(());
            })
        };
        // Galat code ko flush poora karne ka mauka do; sahi code yahan ruka rahega (is waqt par koi assert nahi).
        let early = flushed.recv_timeout(std::time::Duration::from_millis(300));
        release.send(()).unwrap();
        writer.join().unwrap();
        flusher.join().unwrap();
        assert!(early.is_err(), "flush adhoore insert se aage nikal gaya");
        assert_eq!(db.get(b"k").unwrap(), Some(b("v")));
    }
    let db = open(&dir, options);
    assert_eq!(db.get(b"k").unwrap(), Some(b("v")));
    assert_eq!(db.get(b"a").unwrap(), Some(b("v")));
}

// `declare_family` ki "prefix khaali hai?" jaanch adhoore insert ko bhi gine: warna key default family mein padi rehti aur
// uski padhai nayi family mein jaati.
#[test]
fn a_family_is_refused_while_its_first_key_is_still_on_its_way() {
    let dir = tempdir().unwrap();
    let db = Arc::new(open(&dir, opts(usize::MAX)));
    let (release, writer) = write_stuck_before_insert(&db, "fam/1");
    let (tx, declared) = std::sync::mpsc::channel();
    let ddl = {
        let db = Arc::clone(&db);
        std::thread::spawn(move || {
            let id = db
                .declare_family(&[b"fam/".to_vec()], crate::CompactionStrategy::Leveled)
                .unwrap();
            let _ = tx.send(id);
        })
    };
    let early = declared.recv_timeout(std::time::Duration::from_millis(300));
    release.send(()).unwrap();
    writer.join().unwrap();
    ddl.join().unwrap();
    assert!(
        early.is_err(),
        "family adhoore insert ko dekhe bina ban gayi"
    );
    assert_eq!(declared.recv().unwrap(), None);
    assert_eq!(db.get(b"fam/1").unwrap(), Some(b("v")));
}

// Aam keys par insert lock ke andar hi: ek hi key par kai writers hon to jo value ab dikhti hai wahi restart (WAL replay) ke
// baad bhi dikhe.
#[test]
fn plain_writes_to_one_key_keep_wal_order() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        sync_mode: SyncMode::EveryWrite,
        ..opts(usize::MAX)
    };
    let last = {
        let db = Arc::new(open(&dir, options));
        let outside = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let seen = Arc::clone(&outside);
        db.set_before_insert_hook(Arc::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        let writers: Vec<_> = (0..8)
            .map(|t| {
                let db = Arc::clone(&db);
                std::thread::spawn(move || {
                    for i in 0..200 {
                        let mut batch = WriteBatch::new();
                        batch.put(b("k"), b(&format!("{t}-{i}")));
                        db.write_batch_with(batch, Durability::Async).unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        assert_eq!(outside.load(std::sync::atomic::Ordering::SeqCst), 0);
        db.get(b"k").unwrap()
    };
    assert!(last.is_some());
    assert_eq!(open(&dir, options).get(b"k").unwrap(), last);
}

// ---- Day 69: WAL band (`wal_disabled`) ----

fn no_wal(memtable_size_limit: usize) -> DbOptions {
    DbOptions {
        wal_disabled: true,
        // Waqt / size wale checkpoint test ke beech mein na aayein.
        max_wal_age_secs: 0,
        ..opts(memtable_size_limit)
    }
}

fn wal_file_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "wal"))
        .map(|p| fs::metadata(p).unwrap().len())
        .sum()
}

// Contract: WAL mein kuch nahi jaata; `sync` tak ka data bachta hai, uske baad ka (bina flush band / crash) nahi.
#[test]
fn without_a_wal_only_synced_writes_survive_a_reopen() {
    for sync_mode in [SyncMode::OsDecides, SyncMode::EveryWrite] {
        let dir = tempdir().unwrap();
        let options = DbOptions {
            sync_mode,
            ..no_wal(1 << 20)
        };
        assert!(!Db::needs_external_log(dir.path()));
        {
            let db = Db::open_with_options(dir.path(), options).unwrap();
            db.put(b("a"), b("1")).unwrap();
            db.sync().unwrap();
            db.put(b("b"), b("2")).unwrap();
            // Ticket turant durable maana jaata hai: intezaar karne ko kuch nahi.
            let mut batch = WriteBatch::new();
            batch.put(b("c"), b("3"));
            let ticket = db.write_batch_deferred(batch).unwrap();
            db.wait_durable(ticket).unwrap();
            assert_eq!(db.durable_ticket(), u64::MAX);
            assert_eq!(db.get(b"c").unwrap(), Some(b("3")));
            assert_eq!(wal_file_bytes(dir.path()), 0);
        }
        assert!(Db::needs_external_log(dir.path()));
        let db = Db::open_with_options(dir.path(), options).unwrap();
        assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
        assert_eq!(db.get(b"b").unwrap(), None);
        assert_eq!(db.get(b"c").unwrap(), None);
    }
}

// Do families: ek bhar jaaye to dono saath flush hoti hain, aur reopen par bacha data writes ka poora prefix hota hai:
// kisi batch ka aadha hissa (ek family) akela nahi.
#[test]
fn without_a_wal_all_families_are_cut_together() {
    let dir = tempdir().unwrap();
    let options = no_wal(2048);
    let pair = |i: u32| {
        let mut batch = WriteBatch::new();
        // "big/" wali family jaldi bharti hai, default wali kabhi akele nahi bharti.
        batch.put(b(&format!("big/{i:04}")), Bytes::from(vec![7u8; 100]));
        batch.put(b(&format!("m{i:04}")), b("x"));
        batch
    };
    {
        let db = Db::open_with_options(dir.path(), options).unwrap();
        db.declare_family(&[b"big/".to_vec()], crate::CompactionStrategy::Leveled)
            .unwrap()
            .unwrap();
        for i in 0..200 {
            db.write_batch(pair(i)).unwrap();
        }
    }
    let db = Db::open_with_options(dir.path(), options).unwrap();
    let mut kept = 0;
    for i in 0..200 {
        let big = db.get(format!("big/{i:04}").as_bytes()).unwrap().is_some();
        let small = db.get(format!("m{i:04}").as_bytes()).unwrap().is_some();
        assert_eq!(big, small, "batch {i} aadha bacha");
        if big {
            assert_eq!(kept, i, "beech mein ched");
            kept += 1;
        }
    }
    assert!(kept > 0, "koi flush hua hi nahi: test ne kuch nahi jaancha");
}

// WAL wale Db mein adhoore aakhri record ke saath crash, phir WAL band karke kholo: poore records flush ho kar bachte
// hain, adhoora nahi; aur wapas WAL chalu karne par bhi wahi.
#[test]
fn switching_the_wal_off_and_on_keeps_recovered_data_and_drops_the_torn_tail() {
    let dir = tempdir().unwrap();
    {
        let db = Db::open_with_options(dir.path(), opts(1 << 20)).unwrap();
        db.put(b("a"), b("1")).unwrap();
        db.put(b("b"), b("2")).unwrap();
    }
    let wal = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "wal") && fs::metadata(p).unwrap().len() > 0)
        .unwrap();
    let len = fs::metadata(&wal).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(&wal)
        .unwrap()
        .set_len(len - 1)
        .unwrap();
    {
        let db = Db::open_with_options(dir.path(), no_wal(1 << 20)).unwrap();
        assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
        assert_eq!(db.get(b"b").unwrap(), None);
    }
    let db = Db::open_with_options(dir.path(), opts(1 << 20)).unwrap();
    assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
    db.put(b("c"), b("3")).unwrap();
    drop(db);
    let db = Db::open_with_options(dir.path(), opts(1 << 20)).unwrap();
    assert_eq!(db.get(b"c").unwrap(), Some(b("3")));
}

#[test]
fn the_wal_cannot_be_disabled_from_a_config_file() {
    assert!(!DbOptions::default().wal_disabled);
    assert!(DbOptions::from_toml_str("wal_disabled = true").is_err());
}
