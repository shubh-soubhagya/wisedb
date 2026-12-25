//! Day 47-48: leveled compaction (L0..L6) ke tests.

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use proptest::prelude::*;
use tempfile::{tempdir, TempDir};

use crate::compaction::{CompactionJob, CompactionPicker, LeveledPicker, PickInput};
use crate::manifest::{CrashPoint, Manifest, VersionEdit};
use crate::{
    CompactionFilter, CompactionSession, Db, DbOptions, Durability, Engine, Entry, MergeOperator,
    MvccDb, MvccEngine, SsTableOptions, StorageError, SyncMode, Ts, WriteBatch,
};

fn b(s: &str) -> Bytes {
    Bytes::copy_from_slice(s.as_bytes())
}

// Chhoti files aur chhote levels: kuch KB data hi 3-4 levels tak pahunch jaata hai.
fn options() -> DbOptions {
    DbOptions {
        memtable_size_limit: usize::MAX,
        sync_mode: SyncMode::OsDecides,
        sstable: SsTableOptions {
            block_size: 256,
            bloom_bits_per_key: 10,
        },
        target_file_size: 1024,
        max_wal_age_secs: 0,
        max_wal_bytes: 0,
        l0_compaction_trigger: 2,
        l0_slowdown_trigger: 1000,
        l0_stop_trigger: 1000,
        max_levels: 4,
        l1_bytes: 4096,
        level_multiplier: 2,
        ..DbOptions::default()
    }
}

fn open(dir: &TempDir, options: DbOptions) -> Db {
    Db::open_with_options(dir.path(), options).unwrap()
}

// Test picker: background kabhi kuch nahi karta; `push` ek chuni hui level ki compaction isi thread par karwata hai.
#[derive(Default)]
struct Manual(Mutex<Option<usize>>);

impl CompactionPicker for Manual {
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob> {
        // `force` sirf `Db::compact` / `compact_all` ka hota hai.
        if !input.force {
            return None;
        }
        let picker = LeveledPicker {
            l0_trigger: 1,
            l1_bytes: u64::MAX,
            multiplier: 2,
            max_levels: input.levels.len(),
        };
        if input.full {
            return picker.pick(input);
        }
        picker.job_for(input, self.0.lock().unwrap().take()?)
    }
}

fn manual(db: &Db) -> Arc<Manual> {
    let picker = Arc::new(Manual::default());
    db.set_picker(picker.clone());
    picker
}

// Level `from` -> `from + 1`.
fn push(db: &Db, picker: &Manual, from: usize) {
    *picker.0.lock().unwrap() = Some(from);
    db.compact().unwrap();
}

// Har level mein kitni files.
fn shape(db: &Db) -> Vec<usize> {
    db.stats().level_table_ids.iter().map(Vec::len).collect()
}

fn put_flush(db: &Db, keys: &[&str], value: &str) {
    for k in keys {
        db.put(b(k), b(value)).unwrap();
    }
    db.flush().unwrap();
}

fn scan_all(db: &Db) -> Vec<(Vec<u8>, Vec<u8>)> {
    db.scan(&[], &[0xFF])
        .unwrap()
        .map(|r| {
            let (k, v) = r.unwrap();
            (k.to_vec(), v.to_vec())
        })
        .collect()
}

// ---------- Tombstone kabhi purani value ko zinda na kare ----------

// Purani value L3 mein, tombstone upar se ek-ek level neeche. Har kadam (aur reopen) par key gayab hi rahe; aakhri
// level par tombstone aur value dono disk se hat jaayein.
#[test]
fn tombstone_survives_partial_compaction_above_an_old_value() {
    let dir = tempdir().unwrap();
    let db = open(&dir, options());
    let picker = manual(&db);
    put_flush(&db, &["a", "k", "z"], "purana");
    for from in 0..3 {
        push(&db, &picker, from);
    }
    assert_eq!(shape(&db), [0, 0, 0, 1]);
    for k in ["a", "k", "z"] {
        db.delete(b(k)).unwrap();
    }
    db.flush().unwrap();
    let gone = |db: &Db, step: &str| {
        for k in ["a", "k", "z"] {
            assert_eq!(db.get(k.as_bytes()).unwrap(), None, "{k} {step}");
        }
        assert!(scan_all(db).is_empty(), "{step}");
    };
    gone(&db, "L0");
    push(&db, &picker, 0);
    assert_eq!(shape(&db), [0, 1, 0, 1], "tombstone L1 mein rehna chahiye");
    gone(&db, "L1");
    drop(db);
    let db = open(&dir, options());
    let picker = manual(&db);
    gone(&db, "reopen");
    // L2 khaali aur neeche data hai: tombstone file bina dobara likhe khisakti hai.
    push(&db, &picker, 1);
    assert_eq!(shape(&db), [0, 0, 1, 1]);
    assert_eq!(db.metrics().trivial_moves, 1);
    gone(&db, "L2");
    push(&db, &picker, 2);
    assert_eq!(shape(&db), [0, 0, 0, 0], "bottom par sab hat jaana chahiye");
    gone(&db, "L3");
}

// Filter jo "drop" value wali entries hataata hai.
struct DropFilter;
struct DropSession;

impl CompactionFilter for DropFilter {
    fn expand_range(&self, lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>) {
        (lo.to_vec(), hi.to_vec())
    }
    fn begin(&self) -> Box<dyn CompactionSession> {
        Box::new(DropSession)
    }
}

impl CompactionSession for DropSession {
    fn keep(&mut self, _key: &[u8], entry: &Entry) -> crate::Result<bool> {
        Ok(!matches!(entry, Entry::Put(v) if v.as_ref() == b"drop"))
    }
}

// Filter ne upar ki entry hataayi: neeche ki purani value wapas nahi aani chahiye.
#[test]
fn filtered_entry_does_not_resurrect_a_deeper_value() {
    let dir = tempdir().unwrap();
    let db = open(&dir, options());
    let picker = manual(&db);
    put_flush(&db, &["k"], "purana");
    push(&db, &picker, 0);
    push(&db, &picker, 1);
    db.set_compaction_filter(Arc::new(DropFilter));
    put_flush(&db, &["k"], "drop");
    push(&db, &picker, 0);
    assert_eq!(db.get(b"k").unwrap(), None);
    push(&db, &picker, 1);
    assert_eq!(db.get(b"k").unwrap(), None);
    assert_eq!(shape(&db), [0, 0, 0, 0]);
}

// ---------- Merge operands aur MVCC GC, levels ke paar ----------

// Operand ke bytes base ke aakhir mein jodo.
struct Append;
impl MergeOperator for Append {
    fn apply(&self, base: &[u8], operand: &[u8]) -> crate::Result<Vec<u8>> {
        Ok([base, operand].concat())
    }
}

fn mvcc(dir: &TempDir) -> (MvccDb, Arc<Manual>) {
    let db = MvccDb::new(open(dir, options()));
    db.set_merge_operator(Arc::new(Append));
    let picker = manual(db.inner());
    (db, picker)
}

// `row` par ts wala put (ya delete), apni L0 file mein.
fn write(db: &MvccDb, ts: u64, value: Option<&str>) {
    let mut batch = WriteBatch::new();
    match value {
        Some(v) => batch.put(b("row"), b(v)),
        None => batch.delete(b("row")),
    }
    db.write_batch_at(batch, Ts(ts)).unwrap();
    db.inner().flush().unwrap();
}

// `row` par ts wala merge operand, apni L0 file mein.
fn merge(db: &MvccDb, ts: u64, operand: &str) {
    let ticket = db
        .write_merge_batch_deferred(
            WriteBatch::new(),
            &[(b("row"), vec![b(operand)])],
            Ts(ts),
            Durability::Strict,
        )
        .unwrap();
    db.inner().wait_durable(ticket).unwrap();
    db.inner().flush().unwrap();
}

fn read(db: &MvccDb, ts: u64) -> Option<String> {
    db.get_at(b"row", Ts(ts))
        .unwrap()
        .map(|v| String::from_utf8(v.to_vec()).unwrap())
}

// Disk par `row` ke kitne versions bache.
fn versions(db: &MvccDb) -> usize {
    scan_all(db.inner()).len()
}

// Base L3 mein, operands upar. Watermark ke neeche hone par bhi base milne tak koi operand nahi girta; base ke
// saath milte hi fold hota hai.
#[test]
fn merge_operand_above_its_base_is_never_dropped() {
    let dir = tempdir().unwrap();
    let (db, picker) = mvcc(&dir);
    write(&db, 1, Some("base"));
    for from in 0..3 {
        push(db.inner(), &picker, from);
    }
    merge(&db, 2, "+a");
    merge(&db, 3, "+b");
    db.set_gc_watermark(Ts(100));
    for (from, what) in [(0, "L0->L1"), (1, "L1->L2")] {
        push(db.inner(), &picker, from);
        assert_eq!(read(&db, 100).as_deref(), Some("base+a+b"), "{what}");
        assert_eq!(versions(&db), 3, "{what}: base aur dono operand");
    }
    push(db.inner(), &picker, 2);
    assert_eq!(read(&db, 100).as_deref(), Some("base+a+b"));
    assert_eq!(versions(&db), 1, "bottom par fold ho jaana chahiye");
}

// Base upar wali compaction mein hi mil jaaye (L1 mein base, neeche kuch purana): wahin fold.
#[test]
fn merge_folds_in_an_upper_level_when_the_base_is_there() {
    let dir = tempdir().unwrap();
    let (db, picker) = mvcc(&dir);
    write(&db, 1, Some("sabse-purana"));
    for from in 0..3 {
        push(db.inner(), &picker, from);
    }
    write(&db, 2, Some("base"));
    push(db.inner(), &picker, 0);
    merge(&db, 3, "+a");
    db.set_gc_watermark(Ts(100));
    push(db.inner(), &picker, 0);
    assert_eq!(read(&db, 100).as_deref(), Some("base+a"));
    // L1 mein ek folded value, L3 mein purani.
    assert_eq!(versions(&db), 2);
    push(db.inner(), &picker, 1);
    push(db.inner(), &picker, 2);
    assert_eq!(read(&db, 100).as_deref(), Some("base+a"));
    assert_eq!(versions(&db), 1);
}

// MVCC delete (tombstone version) upar, purani value neeche: watermark ke neeche hone par bhi tombstone bottom se
// pehle nahi hatta. Delete ke neeche merge version ho tab bhi.
#[test]
fn mvcc_delete_never_resurrects_a_deeper_version() {
    for with_merge in [false, true] {
        let dir = tempdir().unwrap();
        let (db, picker) = mvcc(&dir);
        write(&db, 1, Some("purana"));
        for from in 0..3 {
            push(db.inner(), &picker, from);
        }
        if with_merge {
            write(&db, 4, Some("x"));
            merge(&db, 5, "+a");
        }
        write(&db, 6, None);
        db.set_gc_watermark(Ts(100));
        for from in 0..2 {
            push(db.inner(), &picker, from);
            assert_eq!(read(&db, 100), None, "from L{from} merge={with_merge}");
            assert_eq!(versions(&db), 2, "tombstone aur purani value dono");
        }
        push(db.inner(), &picker, 2);
        assert_eq!(read(&db, 100), None, "L3 merge={with_merge}");
        assert_eq!(versions(&db), 0, "bottom par sab saaf");
    }
}

// Merge ka base tombstone (same compaction mein) aur uske neeche purani value: operand gire to theek, tombstone nahi.
#[test]
fn tombstone_base_of_a_merge_is_kept_above_older_data() {
    let dir = tempdir().unwrap();
    let (db, picker) = mvcc(&dir);
    write(&db, 1, Some("purana"));
    for from in 0..3 {
        push(db.inner(), &picker, from);
    }
    write(&db, 2, Some("x"));
    merge(&db, 4, "+a");
    // Merge ke neeche ka tombstone: ts 3 (test seedha likhta hai).
    write(&db, 3, None);
    db.set_gc_watermark(Ts(100));
    push(db.inner(), &picker, 0);
    assert_eq!(read(&db, 100), None);
    assert_eq!(versions(&db), 2, "tombstone (ts 3) aur L3 ki purani value");
}

// Ek hi user key ke bahut versions (watermark 0): output file target size se badi ho jaaye, par key kabhi do files
// mein na bante.
#[test]
fn versions_of_one_key_stay_in_one_file() {
    let dir = tempdir().unwrap();
    let (db, picker) = mvcc(&dir);
    for ts in 1..=40 {
        let mut batch = WriteBatch::new();
        batch.put(b("row"), Bytes::from(vec![b'v'; 100]));
        db.write_batch_at(batch, Ts(ts)).unwrap();
    }
    db.inner().flush().unwrap();
    push(db.inner(), &picker, 0);
    assert_eq!(
        shape(db.inner())[1],
        1,
        "~4 KB, target 1 KB, phir bhi ek file"
    );
}

// ---------- Splitting, moves, recovery ----------

// Level+2 ka bahut data dhakne wali output file target se chhoti hone par bhi kaati jaaye (grandparent limit).
#[test]
fn outputs_split_on_grandparent_overlap() {
    let dir = tempdir().unwrap();
    let db = open(&dir, options());
    let picker = manual(&db);
    for i in 0..400 {
        db.put(b(&format!("key{i:04}")), Bytes::from(vec![b'v'; 100]))
            .unwrap();
    }
    db.flush().unwrap();
    // L1+ se ek push ek hi file le jaata hai: har level poori khaali karo.
    for from in 0..3 {
        while shape(&db)[from] > 0 {
            push(&db, &picker, from);
        }
    }
    assert!(shape(&db)[3] > 20, "{:?}", shape(&db));
    // Poori range par bikhri 10 chhoti keys: total target se bahut kam.
    for i in (0..400).step_by(40) {
        db.put(b(&format!("key{i:04}")), b("n")).unwrap();
    }
    db.flush().unwrap();
    push(&db, &picker, 0);
    assert_eq!(shape(&db)[1], 1);
    push(&db, &picker, 1);
    assert!(shape(&db)[2] > 1, "{:?}", shape(&db));
    assert_eq!(db.metrics().trivial_moves, 0);
    assert_eq!(db.get(b"key0040").unwrap(), Some(b("n")));
}

// Level 2+ ka pehla manifest edit likhte waqt crash: inputs waise hi, adhoore outputs orphan ban kar hatte hain.
#[test]
fn crash_before_the_manifest_commit_keeps_the_old_levels() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, options());
        let picker = manual(&db);
        put_flush(&db, &["a", "m"], "1");
        push(&db, &picker, 0);
        put_flush(&db, &["a"], "2");
        push(&db, &picker, 0);
        db.crash_next_manifest_rewrite(CrashPoint::BeforeCurrent);
        *picker.0.lock().unwrap() = Some(1);
        assert!(db.compact().is_err());
    }
    let db = open(&dir, options());
    assert_eq!(shape(&db), [0, 1, 0, 0]);
    assert_eq!(db.get(b"a").unwrap(), Some(b("2")));
    assert_eq!(db.get(b"m").unwrap(), Some(b("1")));
    let ssts = fs::read_dir(dir.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .is_ok_and(|e| e.path().extension().is_some_and(|x| x == "sst"))
        })
        .count();
    assert_eq!(ssts, 1, "orphan output nahi hata");
}

// Sirf L0/L1 wala database manifest ko nahi badalta; gehra hone par v3, aur kam `max_levels` par bhi khulta hai.
// Round-robin pointer reopen ke baad bhi yaad.
#[test]
fn old_layout_until_data_goes_deeper_and_fewer_max_levels_still_opens() {
    let dir = tempdir().unwrap();
    {
        let db = open(&dir, options());
        let picker = manual(&db);
        put_flush(&db, &["a", "m"], "1");
        push(&db, &picker, 0);
    }
    assert!(!dir.path().join("CURRENT").exists());
    {
        let db = open(&dir, options());
        let picker = manual(&db);
        push(&db, &picker, 1);
        push(&db, &picker, 2);
        assert_eq!(shape(&db), [0, 0, 0, 1]);
    }
    assert!(dir.path().join("CURRENT").exists());
    let (manifest, state) = Manifest::open(dir.path()).unwrap();
    assert_eq!(state.compact_pointers[&1], b"m");
    drop(manifest);
    let db = open(
        &dir,
        DbOptions {
            max_levels: 2,
            ..options()
        },
    );
    assert_eq!(shape(&db), [0, 0, 0, 1]);
    assert_eq!(db.get(b"m").unwrap(), Some(b("1")));
    // Gehre data ke upar naya L0 -> L1: tombstone neeche ki value ko dabaye rakhe.
    db.delete(b("m")).unwrap();
    db.flush().unwrap();
    db.compact().unwrap();
    assert_eq!(db.get(b"m").unwrap(), None);
    db.compact_all().unwrap();
    assert_eq!(db.get(b"m").unwrap(), None);
    assert_eq!(scan_all(&db), [(b"a".to_vec(), b"1".to_vec())]);
}

// Gehri level (L3) mein bhi overlap ho to open fail.
#[test]
fn overlapping_tables_in_a_deep_level_fail_open() {
    let dir = tempdir().unwrap();
    let ids = {
        let db = open(&dir, options());
        let _picker = manual(&db);
        put_flush(&db, &["a", "m"], "1");
        put_flush(&db, &["c", "z"], "2");
        db.stats().l0_table_ids
    };
    let (mut manifest, _) = Manifest::open(dir.path()).unwrap();
    manifest
        .append(&VersionEdit {
            add_tables: ids.iter().map(|&id| (id, 3)).collect(),
            remove_tables: ids,
            ..VersionEdit::default()
        })
        .unwrap();
    drop(manifest);
    match Db::open_with_options(dir.path(), options()) {
        Err(StorageError::Corruption(why)) => assert!(why.contains("L3"), "{why}"),
        other => panic!("{other:?}"),
    }
}

// Scores se levels bharti hain: settle hone par koi level (aakhri ko chhod) lakshya se upar na reh jaaye.
#[test]
fn score_driven_compaction_settles_every_level_under_its_target() {
    let dir = tempdir().unwrap();
    let opts = DbOptions {
        memtable_size_limit: 1024,
        ..options()
    };
    let db = open(&dir, opts);
    let mut model = BTreeMap::new();
    for i in 0..3000u32 {
        let (k, v) = (format!("key{:04}", (i * 7919) % 900), format!("v{i:040}"));
        db.put(b(&k), b(&v)).unwrap();
        model.insert(k.into_bytes(), v.into_bytes());
    }
    db.flush().unwrap();
    // Bacha hua kaam isi thread par (background ke saath ek hi lock), jab tak koi level bhari hai.
    while db.compact_step().unwrap() {}
    let stats = db.stats();
    assert!(stats.l0_table_ids.len() <= 2, "{stats:?}");
    assert!(stats.level_bytes[1] <= 4096, "{stats:?}");
    assert!(stats.level_bytes[2] <= 8192, "{stats:?}");
    assert!(stats.level_bytes[3] > 0, "{stats:?}");
    assert_eq!(scan_all(&db), model.into_iter().collect::<Vec<_>>());
}

// ---------- Model test ----------

#[derive(Debug, Clone)]
enum Op {
    Put(u8, u8),
    Delete(u8),
    Flush,
    Compact,
    CompactAll,
    Settle,
    Reopen,
    Get(u8),
    Scan(u8, u8),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        12 => (0u8..48, any::<u8>()).prop_map(|(k, v)| Op::Put(k, v)),
        6 => (0u8..48).prop_map(Op::Delete),
        5 => Just(Op::Flush),
        3 => Just(Op::Compact),
        1 => Just(Op::CompactAll),
        3 => Just(Op::Settle),
        1 => Just(Op::Reopen),
        4 => (0u8..50).prop_map(Op::Get),
        3 => (0u8..50, 0u8..50).prop_map(|(a, b)| Op::Scan(a, b)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn matches_model_with_all_levels(ops in proptest::collection::vec(op(), 0..160)) {
        // Bade values aur chhoti levels: thode hi ops mein data L3 tak.
        let opts = DbOptions { l1_bytes: 1024, target_file_size: 512, ..options() };
        let dir = tempdir().unwrap();
        let mut db = open(&dir, opts);
        let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
        for op in ops {
            match op {
                Op::Put(k, v) => {
                    let value = vec![v; 60];
                    db.put(Bytes::from(vec![k]), Bytes::from(value.clone())).unwrap();
                    model.insert(vec![k], value);
                }
                Op::Delete(k) => {
                    db.delete(Bytes::from(vec![k])).unwrap();
                    model.remove(&vec![k]);
                }
                Op::Flush => db.flush().unwrap(),
                Op::Compact => db.compact().unwrap(),
                Op::CompactAll => db.compact_all().unwrap(),
                Op::Settle => while db.compact_step().unwrap() {},
                Op::Reopen => {
                    drop(db);
                    db = open(&dir, opts);
                }
                Op::Get(k) => {
                    let got = db.get(&[k]).unwrap().map(|v| v.to_vec());
                    prop_assert_eq!(got, model.get(&vec![k]).cloned());
                }
                Op::Scan(lo, hi) => {
                    let got: Vec<_> = db
                        .scan(&[lo], &[hi])
                        .unwrap()
                        .map(|r| r.map(|(k, v)| (k.to_vec(), v.to_vec())).unwrap())
                        .collect();
                    let want: Vec<_> = model
                        .iter()
                        .filter(|(k, _)| k[0] >= lo && k[0] < hi)
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    prop_assert_eq!(got, want);
                }
            }
        }
        for k in 0u8..48 {
            prop_assert_eq!(db.get(&[k]).unwrap().map(|v| v.to_vec()), model.get(&vec![k]).cloned());
        }
        prop_assert_eq!(scan_all(&db), model.into_iter().collect::<Vec<_>>());
    }
}
