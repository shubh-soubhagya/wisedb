//! API freeze guard (Day 14): stable public API ke signatures yahan pakke hain.
//!
//! Koi signature badla, field joda/hataya, ya variant hataya to ye file compile nahi hogi. Compile error aaye to
//! pehle sochiye: kya sach mein API tod rahe hain? (docs/decisions/0012-api-freeze.md)

use std::path::Path;

use wisedb_storage::{
    BatchOp, CompactionFilter, CompactionSession, CompactionStrategy, Db, DbOptions, DbStats,
    Engine, Entry, FamilyStats, Key, MetricsSnapshot, MvccDb, MvccEngine, Result, ScanIter,
    SsTableOptions, StorageError, SyncMode, Ts, Value, WriteBatch,
};

#[test]
#[allow(clippy::type_complexity)]
fn db_signatures_are_frozen() {
    let _: fn(&Path) -> Result<Db> = |p| Db::open(p);
    let _: fn(&Path, SyncMode) -> Result<Db> = |p, m| Db::open_with(p, m);
    let _: fn(&Path, DbOptions) -> Result<Db> = |p, o| Db::open_with_options(p, o);
    let _: fn(&Db) -> Result<()> = Db::sync;
    let _: fn(&Db) -> Result<()> = Db::flush;
    let _: fn(&Db) -> Result<()> = Db::compact;
    let _: fn(&Db) -> Result<()> = Db::compact_all;
    let _: fn(&Db) -> DbStats = Db::stats;
    let _: fn(&Db) -> Vec<FamilyStats> = Db::family_stats;
    let _: fn(&Db, &[Vec<u8>], CompactionStrategy) -> Result<Option<u32>> = Db::declare_family;
    let _: fn(&Db, &[u8], &[Vec<u8>]) -> Result<bool> = Db::extend_family;
    let _: fn(&Db) -> MetricsSnapshot = Db::metrics;
    let _: fn(&Db, std::sync::Arc<dyn CompactionFilter>) = Db::set_compaction_filter;
}

#[test]
fn engine_trait_signatures_are_frozen() {
    let _: fn(&Db, Key, Value) -> Result<()> = <Db as Engine>::put;
    let _: fn(&Db, &[u8]) -> Result<Option<Value>> = <Db as Engine>::get;
    let _: fn(&Db, Key) -> Result<()> = <Db as Engine>::delete;
    let _: for<'a> fn(&'a Db, &[u8], &[u8]) -> Result<ScanIter<'a>> = <Db as Engine>::scan;
    let _: fn(&Db, WriteBatch) -> Result<()> = <Db as Engine>::write_batch;
}

#[test]
#[allow(clippy::type_complexity)]
fn mvcc_signatures_are_frozen() {
    let _: fn(Db) -> MvccDb = MvccDb::new;
    let _: fn(&Path) -> Result<MvccDb> = |p| MvccDb::open(p);
    let _: fn(&MvccDb) -> &Db = MvccDb::inner;
    let _: fn(&MvccDb, Ts) = MvccDb::set_gc_watermark;
    let _: fn(&MvccDb) -> Ts = MvccDb::gc_watermark;
    let _: fn(&MvccDb, &[u8], Ts) -> Result<Option<Value>> = <MvccDb as MvccEngine>::get_at;
    let _: for<'a> fn(&'a MvccDb, &[u8], &[u8], Ts) -> Result<ScanIter<'a>> =
        <MvccDb as MvccEngine>::scan_at;
    let _: fn(&MvccDb, WriteBatch, Ts) -> Result<()> = <MvccDb as MvccEngine>::write_batch_at;
    let _: fn(&[u8], Ts) -> Vec<u8> = wisedb_storage::encode_key;
    let _: fn(&[u8]) -> Result<(Vec<u8>, Ts)> = wisedb_storage::decode_key;
    // Ts ek tuple struct hai jiska field pub hai.
    let Ts(raw) = Ts(7);
    assert_eq!(raw, 7);
}

// Struct literal: field joda/hataya to compile nahi hoga.
#[test]
fn option_and_stats_shapes_are_frozen() {
    let options = DbOptions {
        memtable_size_limit: 1,
        max_immutables: 1,
        sync_mode: SyncMode::OsDecides,
        sstable: SsTableOptions {
            block_size: 64,
            bloom_bits_per_key: 0,
        },
        block_cache_bytes: 0,
        l0_compaction_trigger: 1,
        target_file_size: 1,
        max_wal_age_secs: 0,
        max_wal_bytes: 0,
        compaction_threads: 1,
        l0_slowdown_trigger: 1,
        l0_stop_trigger: 1,
        l0_slowdown_micros: 0,
        compaction_rate_bytes: 0,
        max_manifest_bytes: 0,
        async_sync_ms: 1,
        async_max_late_ms: 0,
        commit_delay_us: 0,
        commit_siblings: 1,
        wal_disabled: false,
        max_levels: 2,
        l1_bytes: 1,
        level_multiplier: 2,
        twcs_window_secs: 1,
        tombstone_ratio_percent: 0,
        tombstone_min_age_secs: 0,
    };
    assert!(options.validate().is_ok());
    let _: fn(&str) -> Result<DbOptions> = DbOptions::from_toml_str;
    let _: fn(&Path) -> Result<DbOptions> = |p| DbOptions::from_toml_file(p);
    let DbStats {
        memtable_bytes: _,
        immutable_memtables: _,
        l0_table_ids: _,
        l1_table_ids: _,
        level_table_ids: _,
        level_bytes: _,
        group_syncs: _,
    } = Db::open_with_options(tempfile::tempdir().unwrap().path(), options)
        .unwrap()
        .stats();
    let MetricsSnapshot {
        puts: _,
        deletes: _,
        batches: _,
        batch_ops: _,
        gets: _,
        get_hits: _,
        scans: _,
        flushes: _,
        compactions: _,
        bloom_checks: _,
        bloom_skips: _,
        block_cache_hits: _,
        block_cache_misses: _,
        block_cache_evictions: _,
        block_cache_insert_retries: _,
        group_syncs: _,
        write_slowdowns: _,
        write_stops: _,
        stall_micros: _,
        checkpoint_rotations: _,
        compaction_bytes: _,
        compaction_throttle_micros: _,
        manifest_rewrites: _,
        strict_writes: _,
        async_writes: _,
        async_backpressure: _,
        async_lag_ms: _,
        async_lag_max_ms: _,
        flush_bytes_written: _,
        compaction_bytes_written: _,
        trivial_moves: _,
        expired_dropped: _,
        expired_files_dropped: _,
        tombstone_compactions: _,
        tombstones_skipped: _,
        tombstones_skipped_per_scan: _,
    } = MetricsSnapshot::default();
}

// Batch aur Entry: variants aur fields.
#[test]
fn batch_and_entry_shapes_are_frozen() {
    let mut batch = WriteBatch::new();
    batch.put(Key::from_static(b"k"), Value::from_static(b"v"));
    batch.delete(Key::from_static(b"k"));
    assert_eq!(batch.len(), 2);
    for op in batch.iter() {
        match op {
            BatchOp::Put { key: _, value: _ } | BatchOp::Delete { key: _ } => {}
        }
    }
    match Entry::Delete {
        Entry::Put(_) | Entry::Delete => {}
    }
}

// Error enum non_exhaustive hai: bahar se `_` arm zaroori.
#[test]
fn error_variants_are_matchable() {
    let err = StorageError::Corruption("x".into());
    match err {
        StorageError::Io(_) | StorageError::Corruption(_) | StorageError::InvalidConfig(_) | _ => {}
    }
}

// Compaction extension point: trait object-safe aur methods wahi.
#[test]
fn compaction_traits_are_object_safe() {
    fn _filter(_: &dyn CompactionFilter) {}
    fn _session(_: &mut dyn CompactionSession) {}
}
