//! API freeze guard (Day 14) `wisedb-txn` ke liye. Compile error = API badal rahi hai; dekho docs/decisions/0012-api-freeze.md.

use std::sync::Arc;

use bytes::Bytes;
use wisedb_storage::{MvccDb, Ts};
use wisedb_txn::{Snapshot, SnapshotScan, Txn, TxnError, TxnManager, TxnResult, TxnStats};

#[test]
fn txn_signatures_are_frozen() {
    let _: fn(Arc<MvccDb>) -> TxnResult<Arc<TxnManager>> = TxnManager::open;
    let _: fn(&Arc<TxnManager>) -> Txn = TxnManager::begin;
    let _: fn(&Arc<TxnManager>) -> Snapshot = TxnManager::snapshot;
    let _: fn(&TxnManager) -> &Arc<MvccDb> = TxnManager::engine;
    let _: fn(&TxnManager) -> TxnStats = TxnManager::stats;
    let _: fn(&TxnManager) -> Ts = TxnManager::last_committed;

    let _: fn(&Txn) -> Ts = Txn::read_ts;
    let _: fn(&Txn, &[u8]) -> TxnResult<Option<Bytes>> = Txn::get;
    let _: for<'a> fn(&'a Txn, &[u8], &[u8]) -> TxnResult<SnapshotScan<'a>> = Txn::scan;
    let _: fn(&mut Txn, &[u8], &[u8]) -> TxnResult<()> = Txn::put;
    let _: fn(&mut Txn, &[u8]) -> TxnResult<()> = Txn::delete;
    let _: fn(Txn) -> TxnResult<Ts> = Txn::commit;
    let _: fn(Txn) = Txn::rollback;

    let _: fn(&Snapshot) -> Ts = Snapshot::read_ts;
    let _: fn(&Snapshot, &[u8]) -> TxnResult<Option<Bytes>> = Snapshot::get;
    let _: for<'a> fn(&'a Snapshot, &[u8], &[u8]) -> TxnResult<SnapshotScan<'a>> = Snapshot::scan;
}

#[test]
fn stats_and_error_shapes_are_frozen() {
    let TxnStats {
        begun: _,
        commits: _,
        read_only_commits: _,
        conflicts: _,
        rollbacks: _,
    } = TxnStats::default();
    // non_exhaustive: bahar se `_` arm zaroori.
    match TxnError::Conflict {
        TxnError::Conflict | TxnError::ReservedKey | TxnError::Storage(_) | _ => {}
    }
}
