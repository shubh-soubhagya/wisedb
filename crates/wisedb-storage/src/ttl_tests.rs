//! Day 51: TTL (MVCC version + compaction) aur tombstone-heavy compaction ke tests. Waqt hamesha nakli ghadi se.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use tempfile::{tempdir, TempDir};

use crate::{
    CompactionStrategy, Db, DbOptions, Durability, Engine, MergeOperator, MvccDb, MvccEngine,
    Result, SyncMode, Ts, WriteBatch,
};

// Merge operator: operand ko value ke peeche jodo.
struct Append;

impl MergeOperator for Append {
    fn apply(&self, base: &[u8], operand: &[u8]) -> Result<Vec<u8>> {
        Ok([base, operand].concat())
    }
}

// Background compaction apne aap na chale (trigger bahut door), sab kuch test ke haath mein.
fn options() -> DbOptions {
    DbOptions {
        sync_mode: SyncMode::OsDecides,
        l0_compaction_trigger: 100,
        l0_slowdown_trigger: 200,
        l0_stop_trigger: 300,
        tombstone_min_age_secs: 10,
        ..DbOptions::default()
    }
}

// (db, nakli TTL ghadi). Ghadi 1000 se shuru.
fn open(dir: &TempDir) -> (MvccDb, Arc<AtomicU64>) {
    let db = MvccDb::new(Db::open_with_options(dir.path(), options()).unwrap());
    let clock = Arc::new(AtomicU64::new(1000));
    let shared = Arc::clone(&clock);
    db.set_clock(Arc::new(move || shared.load(Ordering::SeqCst)));
    db.set_merge_operator(Arc::new(Append));
    // Sstables ki umar ki ghadi bhi nakli.
    db.inner().set_clock(1000);
    (db, clock)
}

fn b(s: &str) -> Bytes {
    Bytes::copy_from_slice(s.as_bytes())
}

// `key = value`, `expire_at` (0 = kabhi nahi) ke saath, ts par.
fn put(db: &MvccDb, key: &str, value: &str, expire_at: u64, ts: u64) {
    let mut batch = WriteBatch::new();
    batch.put(b(key), b(value));
    let expiries = HashMap::from([(b(key), expire_at)]);
    db.write_commit_deferred(batch, &expiries, &[], Ts(ts), Durability::Strict)
        .unwrap();
}

fn delete(db: &MvccDb, key: &str, ts: u64) {
    let mut batch = WriteBatch::new();
    batch.delete(b(key));
    db.write_batch_at(batch, Ts(ts)).unwrap();
}

fn merge(db: &MvccDb, key: &str, operand: &str, ts: u64) {
    db.write_merge_batch_deferred(
        WriteBatch::new(),
        &[(b(key), vec![b(operand)])],
        Ts(ts),
        Durability::Strict,
    )
    .unwrap();
}

// `now` par dikhti value.
fn get(db: &MvccDb, key: &str, ts: u64, now: u64) -> Option<String> {
    db.get_at_time(key.as_bytes(), Ts(ts), now)
        .unwrap()
        .map(|(v, _)| String::from_utf8(v.to_vec()).unwrap())
}

fn keys(db: &MvccDb, now: u64) -> Vec<String> {
    db.scan_at_time(b"a", b"z", Ts(u64::MAX), now)
        .unwrap()
        .map(|item| String::from_utf8(item.unwrap().0.to_vec()).unwrap())
        .collect()
}

// Disk/memory mein padi saari internal entries (versions).
fn raw_count(db: &MvccDb) -> usize {
    db.inner().scan(&[], &[0xFF; 8]).unwrap().count()
}

// Read path: expiry ke waqt se hi gayab, purana version wapas nahi aata, merge bhi nahi jilata.
#[test]
fn expired_values_are_invisible_to_get_and_scan() {
    let dir = tempdir().unwrap();
    let (db, clock) = open(&dir);
    put(&db, "k", "old", 0, 1);
    put(&db, "k", "new", 1500, 2);
    put(&db, "keep", "v", 0, 3);
    assert_eq!(get(&db, "k", 10, 1499), Some("new".into()));
    assert_eq!(get(&db, "k", 10, 1500), None);
    assert_eq!(keys(&db, 1499), ["k", "keep"]);
    assert_eq!(keys(&db, 1500), ["keep"]);
    // Purane ts ka reader purana (bina TTL) version hi dekhta hai.
    assert_eq!(get(&db, "k", 1, 9999), Some("old".into()));
    // `get_at` ghadi se.
    clock.store(1500, Ordering::SeqCst);
    assert_eq!(db.get_at(b"k", Ts(10)).unwrap(), None);
    // Merge: zinda base par lagta hai, expired base par nahi.
    merge(&db, "k", "+x", 4);
    assert_eq!(get(&db, "k", 10, 1499), Some("new+x".into()));
    assert_eq!(get(&db, "k", 10, 1500), None);
    assert_eq!(keys(&db, 1500), ["keep"]);
}

// Lambi merge chain jo poori value likhti hai, aur compaction ka fold: dono expiry bachate hain.
#[test]
fn folding_merges_keeps_the_expiry() {
    let dir = tempdir().unwrap();
    let (db, _clock) = open(&dir);
    put(&db, "full", "v", 5000, 1);
    put(&db, "gc", "v", 5000, 2);
    for i in 0..crate::MAX_SUCCESSIVE_MERGES as u64 {
        merge(&db, "full", "m", 10 + i);
    }
    merge(&db, "gc", "m", 40);
    db.set_gc_watermark(Ts(100));
    db.inner().flush().unwrap();
    db.inner().compact_all().unwrap();
    for key in ["full", "gc"] {
        let (value, expire_at) = db
            .get_at_time(key.as_bytes(), Ts(100), 1000)
            .unwrap()
            .unwrap();
        assert_eq!(expire_at, 5000, "{key}");
        assert!(value.len() > 1, "{key}");
        assert_eq!(get(&db, key, 100, 5000), None, "{key}");
    }
    // Fold hua: har key ka ek hi version.
    assert_eq!(raw_count(&db), 2);
}

// Compaction expired data tabhi hataati hai jab koi pin (chalta transaction) ya ceiling use na roke.
#[test]
fn compaction_respects_pins_and_ceiling() {
    let dir = tempdir().unwrap();
    let (db, clock) = open(&dir);
    put(&db, "k", "v", 1500, 1);
    db.set_gc_watermark(Ts(100));
    db.inner().flush().unwrap();
    // Ek transaction jo expiry se pehle shuru hua.
    let pinned = db.pin_time(None);
    clock.store(2000, Ordering::SeqCst);
    db.inner().compact_all().unwrap();
    assert_eq!(get(&db, "k", 100, pinned), Some("v".into()));
    db.unpin_time(pinned);
    // Raft node: apply abhi 1400 tak hi pahuncha.
    db.set_expiry_ceiling(1400);
    db.inner().compact_all().unwrap();
    assert_eq!(raw_count(&db), 1);
    assert_eq!(db.inner().metrics().expired_dropped, 0);
    db.set_expiry_ceiling(u64::MAX);
    db.inner().compact_all().unwrap();
    assert_eq!(raw_count(&db), 0);
    assert_eq!(db.inner().metrics().expired_dropped, 1);
}

// Watermark ke upar ya neeche level wali soorat: expired value tombstone ban jaati hai, neeche ka purana version
// "zinda" nahi hota.
#[test]
fn expired_version_above_older_data_leaves_a_tombstone() {
    let dir = tempdir().unwrap();
    let (db, clock) = open(&dir);
    put(&db, "k", "old", 0, 1);
    db.inner().flush().unwrap();
    db.inner().compact_all().unwrap();
    put(&db, "k", "new", 1500, 2);
    db.inner().flush().unwrap();
    clock.store(2000, Ordering::SeqCst);
    // Watermark 0: purane readers baaki, par expiry ka faisla watermark par nahi tika.
    db.inner().compact().unwrap();
    assert_eq!(get(&db, "k", 10, 2000), None);
    assert_eq!(get(&db, "k", 1, 2000), Some("old".into()));
    db.set_gc_watermark(Ts(100));
    db.inner().compact_all().unwrap();
    assert_eq!(raw_count(&db), 0);
}

// TTL format: hand-written bytes (version 1) padhe jaate hain, purane `[1]value` waise hi, anjaana version error.
#[test]
fn ttl_value_format_is_versioned() {
    let dir = tempdir().unwrap();
    let (db, _clock) = open(&dir);
    let raw = |key: &str, value: Vec<u8>| {
        let internal = crate::encode_key(key.as_bytes(), Ts(1));
        db.inner()
            .put(Bytes::from(internal), Bytes::from(value))
            .unwrap();
    };
    raw("old", b"\x01plain".to_vec());
    let mut ttl = vec![3, 1];
    ttl.extend_from_slice(&1234u64.to_le_bytes());
    ttl.extend_from_slice(b"timed");
    raw("new", ttl);
    let mut future = vec![3, 2];
    future.extend_from_slice(&[0; 8]);
    raw("odd", future);
    assert_eq!(
        db.get_at_time(b"old", Ts(5), u64::MAX).unwrap(),
        Some((b("plain"), 0))
    );
    assert_eq!(
        db.get_at_time(b"new", Ts(5), 1000).unwrap(),
        Some((b("timed"), 1234))
    );
    assert!(db.get_at_time(b"odd", Ts(5), 0).is_err());
}

// Time-window: poori expired file bina compaction ke delete; jis file ke neeche purana data ho wo nahi.
#[test]
fn fully_expired_files_are_deleted_without_rewrite() {
    for strategy in [
        CompactionStrategy::Leveled,
        CompactionStrategy::SizeTiered,
        CompactionStrategy::TimeWindow { window_secs: 100 },
    ] {
        let dir = tempdir().unwrap();
        let (db, clock) = open(&dir);
        db.declare_family(&[b"t".to_vec()], strategy)
            .unwrap()
            .unwrap();
        // Sabse purani file: "ta" ka bina-TTL version.
        put(&db, "ta", "forever", 0, 1);
        db.inner().flush().unwrap();
        // Ye "ta" ko dhakti hai (hat nahi sakti), agli "tb" akeli hai (hat sakti hai).
        put(&db, "ta", "short", 1500, 2);
        db.inner().flush().unwrap();
        put(&db, "tb", "short", 1500, 3);
        db.inner().flush().unwrap();
        clock.store(1499, Ordering::SeqCst);
        while db.inner().compact_step().unwrap() {}
        assert_eq!(
            db.inner().metrics().expired_files_dropped,
            0,
            "{strategy:?}"
        );
        clock.store(1500, Ordering::SeqCst);
        while db.inner().compact_step().unwrap() {}
        let metrics = db.inner().metrics();
        assert_eq!(metrics.expired_files_dropped, 1, "{strategy:?}");
        assert_eq!(metrics.compactions, 0, "{strategy:?}");
        assert_eq!(metrics.compaction_bytes_written, 0, "{strategy:?}");
        assert_eq!(raw_count(&db), 2, "{strategy:?}");
        // Purana "ta" wapas zinda nahi hua.
        assert_eq!(keys(&db, 1500), Vec::<String>::new(), "{strategy:?}");
        // Restart ke baad bhi file gayab.
        drop(db);
        let (db, _) = open(&dir);
        assert_eq!(raw_count(&db), 2, "{strategy:?}");
    }
}

// Delete-heavy range: score ka intezaar kiye bina tombstone wali compaction chalti hai, aur scan ko kuch laanghna
// nahi padta.
#[test]
fn tombstone_heavy_files_are_compacted_and_scans_stop_skipping() {
    for strategy in [
        CompactionStrategy::Leveled,
        CompactionStrategy::SizeTiered,
        CompactionStrategy::TimeWindow { window_secs: 100 },
    ] {
        let dir = tempdir().unwrap();
        let (db, _clock) = open(&dir);
        db.declare_family(&[b"t".to_vec()], strategy)
            .unwrap()
            .unwrap();
        for i in 0..200 {
            put(&db, &format!("t{i:03}"), "v", 0, i + 1);
        }
        db.inner().flush().unwrap();
        for i in 0..150 {
            delete(&db, &format!("t{i:03}"), 300 + i);
        }
        db.inner().flush().unwrap();
        db.set_gc_watermark(Ts(10_000));
        let skipped = || {
            let before = db.inner().metrics().tombstones_skipped;
            assert_eq!(keys(&db, 1000).len(), 50);
            db.inner().metrics().tombstones_skipped - before
        };
        assert_eq!(skipped(), 150, "{strategy:?}");
        // Abhi file nayi hai: kuch nahi.
        assert!(!db.inner().compact_step().unwrap(), "{strategy:?}");
        db.inner().set_clock(1011);
        while db.inner().compact_step().unwrap() {}
        assert!(db.inner().metrics().tombstone_compactions >= 1);
        assert_eq!(skipped(), 0, "{strategy:?}");
        assert_eq!(raw_count(&db), 50, "{strategy:?}");
        // Histogram: pehla scan `<=1000` mein, aakhri `0` mein.
        let histogram = db.inner().metrics().tombstones_skipped_per_scan;
        assert!(histogram[0] >= 1 && histogram[3] >= 1, "{histogram:?}");
    }
}

// Ratio se neeche, ya ratio 0: tombstone trigger nahi.
#[test]
fn tombstone_trigger_needs_the_ratio() {
    for (ratio, deletes) in [(20, 10), (0, 100)] {
        let dir = tempdir().unwrap();
        let db = Db::open_with_options(
            dir.path(),
            DbOptions {
                tombstone_ratio_percent: ratio,
                tombstone_min_age_secs: 0,
                ..options()
            },
        )
        .unwrap();
        db.set_clock(1000);
        for i in 0..100 {
            db.put(b(&format!("k{i:03}")), b("v")).unwrap();
        }
        db.flush().unwrap();
        for i in 0..deletes {
            db.delete(b(&format!("k{i:03}"))).unwrap();
        }
        // Delete aur 90 put ek hi file mein: 10/100 ratio se neeche.
        for i in 100..(200 - deletes) {
            db.put(b(&format!("k{i:03}")), b("v")).unwrap();
        }
        db.flush().unwrap();
        db.set_clock(2000);
        assert!(!db.compact_step().unwrap(), "ratio {ratio}");
    }
}
