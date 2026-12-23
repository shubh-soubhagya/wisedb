//! Day 40 (storage): `Durability::Async` fsync ka intezaar nahi karta; Strict fsync pichhle saare Async ko bhi pakka
//! karta hai; background syncer apni window mein fsync karta hai.

use std::time::{Duration, Instant};

use tempfile::TempDir;
use wisedb_storage::{Db, DbOptions, Durability, Engine, Key, Value, WriteBatch};

// Ek ghanta: test ke dauran background syncer kabhi nahi chalega, to nateeja deterministic.
const NEVER: u64 = 3_600_000;

fn open(dir: &TempDir, async_sync_ms: u64) -> Db {
    Db::open_with_options(
        dir.path(),
        DbOptions {
            async_sync_ms,
            ..DbOptions::default()
        },
    )
    .unwrap()
}

fn batch(key: &str, value: Vec<u8>) -> WriteBatch {
    let mut b = WriteBatch::new();
    b.put(Key::from(key.as_bytes().to_vec()), Value::from(value));
    b
}

fn has(db: &Db, key: &str) -> bool {
    db.get(key.as_bytes()).unwrap().is_some()
}

#[test]
fn async_write_returns_without_fsync_and_strict_covers_it() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir, NEVER);
    let ticket = db
        .write_batch_deferred_with(batch("a", b"1".to_vec()), Durability::Async)
        .unwrap();
    db.write_batch_with(batch("b", b"2".to_vec()), Durability::Async)
        .unwrap();
    let m = db.metrics();
    assert_eq!((m.group_syncs, m.async_writes, m.strict_writes), (0, 2, 0));
    assert!(db.durable_ticket() < ticket, "fsync ke bina durable nahi");
    // Likhi cheez turant padhi ja sakti hai.
    assert!(has(&db, "a"));
    // Ek Strict write: uska fsync pehle ke Async records ko bhi le jaata hai.
    db.write_batch_with(batch("c", b"3".to_vec()), Durability::Strict)
        .unwrap();
    let m = db.metrics();
    assert_eq!((m.group_syncs, m.strict_writes, m.async_lag_ms), (1, 1, 0));
    assert!(db.durable_ticket() > ticket);
}

#[test]
fn background_syncer_makes_async_writes_durable() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir, 5);
    // Do round: syncer ek baar ke baad so kar dobara bhi jaagta hai.
    for round in 0..2 {
        let ticket = db
            .write_batch_deferred_with(batch("a", vec![round]), Durability::Async)
            .unwrap();
        let started = Instant::now();
        while db.durable_ticket() < ticket {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "syncer ne fsync nahi kiya"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let m = db.metrics();
    assert_eq!(m.async_lag_ms, 0);
    assert!(m.group_syncs >= 2);
}

// Saaf band hone par bina-fsync Async writes nahi khote.
#[test]
fn clean_shutdown_drains_the_async_buffer() {
    let dir = TempDir::new().unwrap();
    let db = open(&dir, NEVER);
    db.write_batch_with(batch("a", b"1".to_vec()), Durability::Async)
        .unwrap();
    drop(db);
    assert!(has(&open(&dir, NEVER), "a"));
}

// Disk se tez Async writer RAM ko bina seema nahi bharta.
#[test]
fn a_full_async_buffer_forces_a_sync() {
    let dir = TempDir::new().unwrap();
    // MemTable rotation bhi sync karta hai: use door rakho, taaki fsync sirf buffer seema se aaye.
    let db = Db::open_with_options(
        dir.path(),
        DbOptions {
            async_sync_ms: NEVER,
            memtable_size_limit: 64 << 20,
            ..DbOptions::default()
        },
    )
    .unwrap();
    for i in 0..10 {
        db.write_batch_with(batch(&format!("k{i}"), vec![0; 1 << 20]), Durability::Async)
            .unwrap();
    }
    assert!(db.metrics().group_syncs >= 2);
}

#[test]
fn a_zero_window_is_rejected() {
    let options = DbOptions {
        async_sync_ms: 0,
        ..DbOptions::default()
    };
    assert!(options.validate().is_err());
}
