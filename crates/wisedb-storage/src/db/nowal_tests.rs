//! Day 69: WAL band Db mein flush ke beech crash (andar ka test hook chahiye).

use std::fs;
use std::sync::atomic::Ordering;

use bytes::Bytes;
use tempfile::tempdir;

use super::*;
use crate::{CompactionStrategy, WriteBatch};

// Cut ki ek family ki SSTable ban chuki, doosri aur manifest nahi: reopen par us cut ka **kuch bhi** nahi dikhta, pehle ka
// pakka data salamat, aur adhoori SSTable hat jaati hai.
#[test]
fn a_crash_between_the_tables_of_one_cut_loses_the_whole_cut() {
    let dir = tempdir().unwrap();
    let options = DbOptions {
        wal_disabled: true,
        max_wal_age_secs: 0,
        ..DbOptions::default()
    };
    let write = |db: &Db, n: u32| {
        let mut batch = WriteBatch::new();
        batch.put(Bytes::from(format!("big/{n}")), Bytes::from_static(b"v"));
        batch.put(Bytes::from(format!("m{n}")), Bytes::from_static(b"v"));
        db.write_batch(batch).unwrap();
    };
    let ssts = || {
        fs::read_dir(dir.path())
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".sst")
            })
            .count()
    };
    let flushed;
    {
        let db = Db::open_with_options(dir.path(), options).unwrap();
        db.declare_family(&[b"big/".to_vec()], CompactionStrategy::Leveled)
            .unwrap()
            .unwrap();
        write(&db, 1);
        db.sync().unwrap();
        flushed = ssts();
        assert_eq!(flushed, 2);
        db.inner.crash_flush.store(true, Ordering::SeqCst);
        write(&db, 2);
        assert!(db.sync().is_err(), "adhoora flush safal nahi ginte");
        assert_eq!(ssts(), flushed + 1);
    }
    let db = Db::open_with_options(dir.path(), options).unwrap();
    assert_eq!(ssts(), flushed);
    for key in ["big/1", "m1"] {
        assert!(db.get(key.as_bytes()).unwrap().is_some(), "{key}");
    }
    for key in ["big/2", "m2"] {
        assert!(db.get(key.as_bytes()).unwrap().is_none(), "{key}");
    }
}
