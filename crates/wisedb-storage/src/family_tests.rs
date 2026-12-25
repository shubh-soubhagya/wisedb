//! Column families aur per-family compaction (Day 49-50) ke tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use proptest::prelude::*;
use tempfile::tempdir;

use crate::{
    CompactionStrategy, Db, DbOptions, Engine, MergeOperator, MvccDb, MvccEngine, Result, Ts,
    WriteBatch,
};

const SIZE_TIERED: CompactionStrategy = CompactionStrategy::SizeTiered;
const WINDOWS: CompactionStrategy = CompactionStrategy::TimeWindow { window_secs: 100 };

fn b(s: &str) -> Bytes {
    Bytes::copy_from_slice(s.as_bytes())
}

// Chhoti levels, koi checkpoint / brake nahi: sirf test ke flush hi tables banate hain.
fn options() -> DbOptions {
    DbOptions {
        max_wal_age_secs: 0,
        max_wal_bytes: 0,
        l0_compaction_trigger: 2,
        l1_bytes: 4096,
        level_multiplier: 2,
        target_file_size: 1024,
        max_levels: 4,
        ..DbOptions::default()
    }
}

fn open(dir: &Path, options: DbOptions) -> Db {
    Db::open_with_options(dir, options).unwrap()
}

fn declare(db: &Db, prefix: &str, strategy: CompactionStrategy) -> u32 {
    db.declare_family(&[prefix.as_bytes().to_vec()], strategy)
        .unwrap()
        .expect("family banni chahiye")
}

fn put_flush(db: &Db, keys: &[&str], value: &str) {
    for k in keys {
        db.put(b(k), b(value)).unwrap();
    }
    db.flush().unwrap();
}

fn scan_all(db: &Db) -> Vec<(Vec<u8>, Vec<u8>)> {
    db.scan(&[], &[0xFF; 4])
        .unwrap()
        .map(|r| r.map(|(k, v)| (k.to_vec(), v.to_vec())).unwrap())
        .collect()
}

// Family `id` ki saari tables (saare levels).
fn tables(db: &Db, id: u32) -> Vec<u64> {
    let stats = db.family_stats();
    let family = stats.iter().find(|f| f.id == id).unwrap();
    family.level_table_ids.concat()
}

fn files(dir: &Path, ext: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(ext))
        .collect();
    names.sort();
    names
}

// Condition poll (timeout ke saath), sleep par tika assert nahi.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn settle(db: &Db) {
    while db.compact_step().unwrap() {}
}

// Do families wala ek batch: crash (WAL replay) ke baad dono, ya (adhoora record) koi nahi.
#[test]
fn a_batch_across_families_is_all_or_nothing() {
    let dir = tempdir().unwrap();
    let id = {
        let db = open(dir.path(), options());
        let id = declare(&db, "t/", SIZE_TIERED);
        let mut batch = WriteBatch::new();
        batch.put(b("a"), b("1"));
        batch.put(b("t/x"), b("2"));
        db.write_batch(batch).unwrap();
        id
    };
    {
        let db = open(dir.path(), options());
        assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
        assert_eq!(db.get(b"t/x").unwrap(), Some(b("2")));
        // Har family ne apni recovery table banayi.
        assert_eq!(tables(&db, 0).len(), 1);
        assert_eq!(tables(&db, id).len(), 1);
        let mut batch = WriteBatch::new();
        batch.put(b("b"), b("3"));
        batch.put(b("t/y"), b("4"));
        db.write_batch(batch).unwrap();
    }
    // Crash beech record mein: aakhri WAL ke aakhri bytes kaat do.
    let wal = files(dir.path(), ".wal").pop().unwrap();
    let path = dir.path().join(wal);
    let len = fs::metadata(&path).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(len - 1)
        .unwrap();
    let db = open(dir.path(), options());
    assert_eq!(db.get(b"b").unwrap(), None);
    assert_eq!(db.get(b"t/y").unwrap(), None);
    assert_eq!(db.get(b"t/x").unwrap(), Some(b("2")));
}

// Ek family flush ho aur doosri nahi: WAL tab tak rehta hai; replay flush ho chuka data dobara nahi daalta.
#[test]
fn the_wal_stays_until_every_family_has_flushed() {
    let dir = tempdir().unwrap();
    let opts = DbOptions {
        memtable_size_limit: 1000,
        ..options()
    };
    let big = "v".repeat(1200);
    let (id, family_tables, first_wal) = {
        let db = open(dir.path(), opts);
        let id = declare(&db, "t/", SIZE_TIERED);
        let first_wal = files(dir.path(), ".wal");
        db.put(b("a"), b("sirf-wal-mein")).unwrap();
        // Sirf `t/` family bhar kar freeze hoti hai.
        db.put(b("t/big"), b(&big)).unwrap();
        wait_until("family flush", || {
            tables(&db, id).len() == 1 && db.stats().immutable_memtables == 0
        });
        assert!(tables(&db, 0).is_empty());
        assert!(
            files(dir.path(), ".wal").contains(&first_wal[0]),
            "default ka data isi WAL mein hai"
        );
        (id, tables(&db, id), first_wal)
    };
    let db = open(dir.path(), opts);
    assert_eq!(db.get(b"a").unwrap(), Some(b("sirf-wal-mein")));
    assert_eq!(db.get(b"t/big").unwrap(), Some(b(&big)));
    assert_eq!(
        tables(&db, id),
        family_tables,
        "flush ho chuka data replay nahi hona chahiye"
    );
    assert!(!files(dir.path(), ".wal").contains(&first_wal[0]));
    // Sab flush ho jaaye to sirf abhi ka WAL bachta hai.
    db.put(b("c"), b("1")).unwrap();
    db.put(b("t/c"), b("1")).unwrap();
    db.flush().unwrap();
    wait_until("purane WAL hatein", || files(dir.path(), ".wal").len() == 1);
}

// Kam likhne wali family purane WAL ko hamesha ke liye nahi pakde rehti: WAL seema par wo bhi flush hoti hai.
#[test]
fn an_idle_family_does_not_pin_the_wal_forever() {
    let dir = tempdir().unwrap();
    let db = open(
        dir.path(),
        DbOptions {
            memtable_size_limit: 1000,
            max_wal_bytes: 8000,
            ..options()
        },
    );
    declare(&db, "t/", SIZE_TIERED);
    db.put(b("a"), b("idle")).unwrap();
    for i in 0..60 {
        db.put(b(&format!("t/{i}")), b(&"v".repeat(1200))).unwrap();
    }
    wait_until("default family flush", || !tables(&db, 0).is_empty());
    assert_eq!(db.get(b"a").unwrap(), Some(b("idle")));
}

// Purana database (bina family) usi manifest layout mein rehta hai; family banate hi v4, aur data dono taraf wahi.
#[test]
fn an_old_database_opens_and_upgrades_on_the_first_family() {
    let dir = tempdir().unwrap();
    {
        let db = open(dir.path(), options());
        put_flush(&db, &["a", "b"], "1");
    }
    assert!(
        !dir.path().join("CURRENT").exists(),
        "bina family: purana layout"
    );
    let id = {
        let db = open(dir.path(), options());
        assert_eq!(db.get(b"a").unwrap(), Some(b("1")));
        // Jis prefix mein data hai wahan family nahi banti; data waisa hi.
        let refused = db.declare_family(&[b"a".to_vec()], SIZE_TIERED).unwrap();
        assert_eq!(refused, None);
        let id = declare(&db, "t/", WINDOWS);
        put_flush(&db, &["t/1", "c"], "2");
        id
    };
    assert!(dir.path().join("CURRENT").exists());
    let db = open(dir.path(), options());
    assert_eq!(scan_all(&db).len(), 4);
    let stats = db.family_stats();
    assert_eq!(stats.len(), 2);
    assert_eq!((stats[1].id, stats[1].strategy), (id, WINDOWS));
    assert_eq!(tables(&db, id).len(), 1);
}

// Manifest rewrite (chhoti seema) family ki paribhasha, tables, age aur log number sab bachata hai.
#[test]
fn manifest_rewrite_keeps_families() {
    let dir = tempdir().unwrap();
    let opts = DbOptions {
        max_manifest_bytes: 200,
        ..options()
    };
    let (ids, expected) = {
        let db = open(dir.path(), opts);
        let ids = [declare(&db, "s/", SIZE_TIERED), declare(&db, "w/", WINDOWS)];
        for i in 0..12 {
            let (s, w, d) = (format!("s/{i}"), format!("w/{i}"), format!("d{i}"));
            put_flush(&db, &[&s, &w, &d], "v");
        }
        settle(&db);
        assert!(db.metrics().manifest_rewrites > 0);
        (ids, scan_all(&db))
    };
    let db = open(dir.path(), opts);
    assert_eq!(scan_all(&db), expected);
    assert!(ids.iter().all(|&id| !tables(&db, id).is_empty()));
}

// Route ke niyam: dobara wahi = wahi family, takraane wala prefix mana, khaali family ki strategy badal sakti hai,
// aur `extend_family` naya prefix usi mein jodta hai.
#[test]
fn family_declaration_rules() {
    let dir = tempdir().unwrap();
    let db = open(dir.path(), options());
    let id = declare(&db, "t/", SIZE_TIERED);
    assert_eq!(declare(&db, "t/", WINDOWS), id);
    assert_eq!(db.family_stats()[1].strategy, WINDOWS);
    for clash in ["t", "t/x"] {
        let got = db
            .declare_family(&[clash.as_bytes().to_vec()], SIZE_TIERED)
            .unwrap();
        assert_eq!(got, None, "{clash}");
    }
    assert!(db.extend_family(b"t/", &[b"i/".to_vec()]).unwrap());
    assert!(!db.extend_family(b"zzz", &[b"j/".to_vec()]).unwrap());
    put_flush(&db, &["t/1", "i/1", "j/1"], "v");
    assert_eq!(tables(&db, id).len(), 1);
    assert_eq!(tables(&db, 0).len(), 1);
    drop(db);
    let db = open(dir.path(), options());
    assert_eq!(db.get(b"i/1").unwrap(), Some(b("v")));
    assert_eq!(tables(&db, id).len(), 1);
}

// Size-tiered: chhote runs aapas mein merge hote hain, par purana bada run bahar ho to tombstone **nahi** girta.
#[test]
fn size_tiered_keeps_tombstones_above_older_runs() {
    let dir = tempdir().unwrap();
    let db = open(dir.path(), options());
    let id = declare(&db, "s/", SIZE_TIERED);
    for i in 0..200 {
        db.put(b(&format!("s/{i:04}")), b(&"x".repeat(40))).unwrap();
    }
    db.flush().unwrap();
    let big = tables(&db, id);
    db.delete(b("s/0007")).unwrap();
    db.flush().unwrap();
    for n in 1..4 {
        put_flush(&db, &[&format!("s/new{n}")], "1");
    }
    settle(&db);
    let after = tables(&db, id);
    assert_eq!(
        after.len(),
        big.len() + 1,
        "chaar chhote runs ek hue: {after:?}"
    );
    assert!(big.iter().all(|t| after.contains(t)), "bada run chhua nahi");
    assert_eq!(db.get(b"s/0007").unwrap(), None);
    db.compact_all().unwrap();
    assert_eq!(db.get(b"s/0007").unwrap(), None);
    assert_eq!(scan_all(&db).len(), 202);
    let stats = &db.family_stats()[1];
    assert!(
        stats.write_amp() > 1.0 && stats.space_amp() >= 1.0,
        "{stats:?}"
    );
}

// Time window: alag windows ki files kabhi merge nahi hoti; band window ek run ban jaati hai; reopen par bhi.
#[test]
fn time_windows_are_never_merged_together() {
    let dir = tempdir().unwrap();
    let db = open(dir.path(), options());
    let id = declare(&db, "w/", WINDOWS);
    db.set_clock(1_000);
    put_flush(&db, &["w/a"], "1");
    put_flush(&db, &["w/b"], "1");
    db.set_clock(1_250);
    put_flush(&db, &["w/a"], "2");
    let newest = tables(&db, id)[0];
    settle(&db);
    let after = tables(&db, id);
    assert_eq!(after.len(), 2, "purani window ek run: {after:?}");
    assert_eq!(after[0], newest, "nayi window waisi hi");
    db.compact_all().unwrap();
    assert_eq!(
        tables(&db, id).len(),
        2,
        "full compaction bhi window nahi todti"
    );
    drop(db);
    let db = open(dir.path(), options());
    assert_eq!(db.get(b"w/a").unwrap(), Some(b("2")));
    assert_eq!(db.get(b"w/b").unwrap(), Some(b("1")));
}

// Merge operand bina base ke kabhi nahi girta: base purane run mein ho aur sirf naye runs compact hon.
struct Append;
impl MergeOperator for Append {
    fn apply(&self, base: &[u8], operand: &[u8]) -> Result<Vec<u8>> {
        Ok([base, operand].concat())
    }
}

#[test]
fn merge_operands_survive_when_the_base_is_in_an_older_run() {
    let dir = tempdir().unwrap();
    let db = MvccDb::new(open(dir.path(), options()));
    db.set_merge_operator(Arc::new(Append));
    db.declare_family(&[b"s/".to_vec()], SIZE_TIERED)
        .unwrap()
        .unwrap();
    let mut base = WriteBatch::new();
    base.put(b("s/k"), b("base"));
    for i in 0..200 {
        base.put(b(&format!("s/filler{i:04}")), b(&"x".repeat(40)));
    }
    db.write_batch_at(base, Ts(1)).unwrap();
    db.inner().flush().unwrap();
    for ts in 2..6u64 {
        let merges = vec![(b("s/k"), vec![b(&format!("+{ts}"))])];
        let ticket = db
            .write_merge_batch_deferred(
                WriteBatch::new(),
                &merges,
                Ts(ts),
                crate::Durability::Strict,
            )
            .unwrap();
        db.inner().wait_durable(ticket).unwrap();
        db.inner().flush().unwrap();
    }
    db.set_gc_watermark(Ts(100));
    settle(db.inner());
    assert_eq!(db.inner().family_stats()[1].level_table_ids[0].len(), 2);
    assert_eq!(db.get_at(b"s/k", Ts(100)).unwrap(), Some(b("base+2+3+4+5")));
    db.inner().compact_all().unwrap();
    assert_eq!(db.get_at(b"s/k", Ts(100)).unwrap(), Some(b("base+2+3+4+5")));
}

// Kai families, kai compaction threads, saath likhne wale threads: kuch khota nahi.
#[test]
fn parallel_writers_and_compactors_lose_nothing() {
    let dir = tempdir().unwrap();
    let opts = DbOptions {
        memtable_size_limit: 2000,
        compaction_threads: 4,
        l0_slowdown_trigger: 4,
        l0_stop_trigger: 6,
        l0_slowdown_micros: 10,
        sync_mode: crate::SyncMode::OsDecides,
        ..options()
    };
    let db = Arc::new(open(dir.path(), opts));
    declare(&db, "1/", SIZE_TIERED);
    declare(&db, "2/", CompactionStrategy::Leveled);
    declare(&db, "3/", WINDOWS);
    let writers: Vec<_> = (0..4)
        .map(|p| {
            let db = Arc::clone(&db);
            std::thread::spawn(move || {
                for i in 0..600 {
                    let mut batch = WriteBatch::new();
                    batch.put(b(&format!("{p}/{i:04}")), b(&"v".repeat(50)));
                    batch.put(b(&format!("{}/x{p}-{i:04}", (p + 1) % 4)), b("y"));
                    db.write_batch(batch).unwrap();
                }
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    assert_eq!(scan_all(&db).len(), 4800);
    drop(db);
    let db = open(dir.path(), opts);
    assert_eq!(scan_all(&db).len(), 4800);
}

#[derive(Debug, Clone)]
enum Op {
    Put(u8, u8),
    Delete(u8),
    Batch(u8, u8),
    Flush,
    Tick,
    Settle,
    CompactAll,
    Reopen,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (any::<u8>(), any::<u8>()).prop_map(|(k, v)| Op::Put(k, v)),
        3 => any::<u8>().prop_map(Op::Delete),
        2 => (any::<u8>(), any::<u8>()).prop_map(|(a, c)| Op::Batch(a, c)),
        3 => Just(Op::Flush),
        1 => Just(Op::Tick),
        2 => Just(Op::Settle),
        1 => Just(Op::CompactAll),
        1 => Just(Op::Reopen),
    ]
}

// Chaaron kinds (default, leveled, size-tiered, time-window) mein keys.
fn key(k: u8) -> String {
    format!("{}/{:02}", ["d", "l", "s", "w"][usize::from(k % 4)], k / 16)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    // Model test: har strategy wali family mein get / scan hamesha BTreeMap jaisa, flush, compaction aur reopen ke saath.
    #[test]
    fn every_strategy_matches_the_model(ops in prop::collection::vec(op(), 1..160)) {
        let dir = tempdir().unwrap();
        let opts = DbOptions { memtable_size_limit: 300, sync_mode: crate::SyncMode::OsDecides, ..options() };
        let mut db = open(dir.path(), opts);
        declare(&db, "l/", CompactionStrategy::Leveled);
        declare(&db, "s/", SIZE_TIERED);
        declare(&db, "w/", WINDOWS);
        let mut clock = 1_000;
        db.set_clock(clock);
        let mut model = BTreeMap::new();
        for step in ops {
            match step {
                Op::Put(k, v) => {
                    let value = format!("v{v:0100}");
                    db.put(b(&key(k)), b(&value)).unwrap();
                    model.insert(key(k).into_bytes(), value.into_bytes());
                }
                Op::Delete(k) => {
                    db.delete(b(&key(k))).unwrap();
                    model.remove(key(k).as_bytes());
                }
                Op::Batch(a, c) => {
                    let mut batch = WriteBatch::new();
                    batch.put(b(&key(a)), b("batch"));
                    batch.delete(b(&key(c)));
                    db.write_batch(batch).unwrap();
                    model.insert(key(a).into_bytes(), b"batch".to_vec());
                    model.remove(key(c).as_bytes());
                }
                Op::Flush => db.flush().unwrap(),
                Op::Tick => {
                    clock += 130;
                    db.set_clock(clock);
                }
                Op::Settle => settle(&db),
                Op::CompactAll => db.compact_all().unwrap(),
                Op::Reopen => {
                    drop(db);
                    db = open(dir.path(), opts);
                    db.set_clock(clock);
                }
            }
        }
        for k in 0..=255u8 {
            let got = db.get(key(k).as_bytes()).unwrap().map(|v| v.to_vec());
            prop_assert_eq!(got, model.get(key(k).as_bytes()).cloned());
        }
        prop_assert_eq!(scan_all(&db), model.into_iter().collect::<Vec<_>>());
    }
}
