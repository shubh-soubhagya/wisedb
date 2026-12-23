//! Day 41: merge versions MVCC layer mein (row format se azaad, ek chhote "string jodo" operator ke saath).

use std::sync::Arc;

use bytes::Bytes;
use tempfile::TempDir;
use wisedb_storage::{
    encode_key, Db, DbOptions, Engine, MergeOperator, MvccDb, MvccEngine, SyncMode, Ts, WriteBatch,
    MAX_SUCCESSIVE_MERGES,
};

// Operand ko value ke aakhir mein jodta hai: fold ka order bhi dikhta hai.
struct Concat;

impl MergeOperator for Concat {
    fn apply(&self, base: &[u8], operand: &[u8]) -> wisedb_storage::Result<Vec<u8>> {
        Ok([base, operand].concat())
    }
}

fn open(dir: &TempDir) -> MvccDb {
    let options = DbOptions {
        sync_mode: SyncMode::OsDecides,
        ..DbOptions::default()
    };
    let db = MvccDb::new(Db::open_with_options(dir.path(), options).unwrap());
    db.set_merge_operator(Arc::new(Concat));
    db
}

fn b(s: &str) -> Bytes {
    Bytes::copy_from_slice(s.as_bytes())
}

fn put(db: &MvccDb, key: &str, value: &str, ts: u64) {
    let mut batch = WriteBatch::new();
    batch.put(b(key), b(value));
    db.write_batch_at(batch, Ts(ts)).unwrap();
}

fn merge(db: &MvccDb, key: &str, operand: &str, ts: u64) {
    db.write_merge_batch_deferred(
        WriteBatch::new(),
        &[(b(key), vec![b(operand)])],
        Ts(ts),
        wisedb_storage::Durability::Strict,
    )
    .unwrap();
}

fn get(db: &MvccDb, key: &str, ts: u64) -> Option<String> {
    db.get_at(key.as_bytes(), Ts(ts))
        .unwrap()
        .map(|v| String::from_utf8(v.to_vec()).unwrap())
}

fn scan(db: &MvccDb, ts: u64) -> Vec<(String, String)> {
    let text = |v: Bytes| String::from_utf8(v.to_vec()).unwrap();
    db.scan_at(b"a", b"z", Ts(ts))
        .unwrap()
        .map(|r| r.map(|(k, v)| (text(k), text(v))).unwrap())
        .collect()
}

// Kitne versions is key ke disk par hain.
fn versions(db: &MvccDb, key: &str) -> usize {
    let lo = encode_key(key.as_bytes(), Ts(u64::MAX));
    let mut hi = encode_key(key.as_bytes(), Ts(0));
    hi.push(0);
    db.inner().scan(&lo, &hi).unwrap().count()
}

// Base + operands purane se naye; har ts par sahi; bina base ya delete ke baad merge ka asar nahi; scan bhi wahi.
#[test]
fn reads_and_scans_fold_operands_in_commit_order() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    merge(&db, "none", "x", 1);
    put(&db, "k", "0", 2);
    merge(&db, "k", "1", 3);
    merge(&db, "k", "2", 4);
    put(&db, "m", "m", 5);
    let mut batch = WriteBatch::new();
    batch.delete(b("m"));
    db.write_batch_at(batch, Ts(6)).unwrap();
    merge(&db, "m", "x", 7);
    merge(&db, "n", "x", 8);
    put(&db, "p", "p", 9);
    assert_eq!(get(&db, "k", 2).as_deref(), Some("0"));
    assert_eq!(get(&db, "k", 3).as_deref(), Some("01"));
    assert_eq!(get(&db, "k", 99).as_deref(), Some("012"));
    assert_eq!(get(&db, "m", 99), None);
    assert_eq!(get(&db, "none", 99), None);
    assert_eq!(get(&db, "n", 99), None);
    let want = vec![("k".into(), "012".into()), ("p".into(), "p".into())];
    assert_eq!(scan(&db, 99), want);
    assert_eq!(scan(&db, 3), vec![("k".to_string(), "01".to_string())]);
}

// Purana format (sirf tag 0/1 wale versions, Day 40 tak ka data) naya code waise hi padhta hai aur us par merge lagta.
#[test]
fn old_format_data_reads_unchanged_and_accepts_merges() {
    let dir = TempDir::new().unwrap();
    {
        let raw = Db::open(dir.path()).unwrap();
        let old = |k: &str, ts, v: &'static [u8]| {
            raw.put(
                Bytes::from(encode_key(k.as_bytes(), Ts(ts))),
                Bytes::from_static(v),
            )
            .unwrap();
        };
        old("k", 1, b"\x01hello");
        old("d", 1, b"\x01x");
        old("d", 2, b"\x00");
    }
    let db = open(&dir);
    assert_eq!(get(&db, "k", 9).as_deref(), Some("hello"));
    assert_eq!(get(&db, "d", 9), None);
    merge(&db, "k", "!", 3);
    assert_eq!(get(&db, "k", 9).as_deref(), Some("hello!"));
}

// Anjaana merge format version / kharab count: error, panic nahi.
#[test]
fn unknown_merge_format_is_an_error() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    put(&db, "k", "0", 1);
    for bad in [&b"\x02\x09\0\0\0\0"[..], b"\x02\x01\x05\0\0\0", b"\x02"] {
        db.inner()
            .put(
                Bytes::from(encode_key(b"k", Ts(2))),
                Bytes::copy_from_slice(bad),
            )
            .unwrap();
        assert!(db.get_at(b"k", Ts(9)).is_err(), "{bad:?}");
    }
}

// Compaction watermark tak fold karti hai, upar ke versions alag rehte hain, aur har ts par jawab wahi.
#[test]
fn compaction_folds_below_the_watermark_only() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    put(&db, "k", "0", 1);
    for (ts, op) in [(2, "a"), (3, "b"), (4, "c"), (5, "d")] {
        merge(&db, "k", op, ts);
    }
    merge(&db, "gone", "x", 2);
    put(&db, "z", "z", 2);
    db.set_gc_watermark(Ts(3));
    db.inner().flush().unwrap();
    db.inner().compact_all().unwrap();
    // ts 3 (folded) + ts 4 + ts 5.
    assert_eq!(versions(&db, "k"), 3);
    assert_eq!(
        versions(&db, "gone"),
        0,
        "base hi nahi: merge gir jaana chahiye"
    );
    for (ts, want) in [(3, "0ab"), (4, "0abc"), (9, "0abcd")] {
        assert_eq!(get(&db, "k", ts).as_deref(), Some(want));
    }
    db.set_gc_watermark(Ts(9));
    db.inner().flush().unwrap();
    db.inner().compact_all().unwrap();
    assert_eq!(versions(&db, "k"), 1);
    assert_eq!(get(&db, "k", 9).as_deref(), Some("0abcd"));
    assert_eq!(get(&db, "z", 9).as_deref(), Some("z"));
}

// Lambi chain nahi banti: har MAX_SUCCESSIVE_MERGES par poori value likhi jaati hai.
#[test]
fn long_chains_are_materialized_at_write_time() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir);
    put(&db, "k", "", 1);
    let n = MAX_SUCCESSIVE_MERGES * 3;
    for i in 0..n {
        merge(&db, "k", "+", i as u64 + 2);
        // Sabse naye version se pehle Put tak ke merge versions.
        let lo = encode_key(b"k", Ts(u64::MAX));
        let mut hi = encode_key(b"k", Ts(0));
        hi.push(0);
        let chain = db
            .inner()
            .scan(&lo, &hi)
            .unwrap()
            .take_while(|r| r.as_ref().unwrap().1[0] == 2)
            .count();
        assert!(chain < MAX_SUCCESSIVE_MERGES, "chain {chain}");
    }
    assert_eq!(get(&db, "k", u64::MAX), Some("+".repeat(n)));
}

// Operator register na ho: merge padhna error, aur compaction kuch nahi hataati.
#[test]
fn without_an_operator_merges_are_kept_and_reads_fail() {
    let dir = TempDir::new().unwrap();
    {
        let db = open(&dir);
        put(&db, "k", "0", 1);
        merge(&db, "k", "a", 2);
    }
    let db = MvccDb::open(dir.path()).unwrap();
    assert!(db.get_at(b"k", Ts(9)).is_err());
    db.set_gc_watermark(Ts(9));
    db.inner().flush().unwrap();
    db.inner().compact_all().unwrap();
    assert_eq!(versions(&db, "k"), 2);
    db.set_merge_operator(Arc::new(Concat));
    assert_eq!(get(&db, "k", 9).as_deref(), Some("0a"));
}
