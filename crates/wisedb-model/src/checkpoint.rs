//! Poore database ka checkpoint, model layer ki nazar se (Day 68): storage ki files + vector graph files. Raft snapshot
//! isi se banta aur lagta hai.

use std::path::Path;
use std::sync::Arc;

use wisedb_storage::{CheckpointCut, PreparedInstall, StagedCheckpoint};
use wisedb_txn::TxnError;

use crate::ann::ModelDb;
use crate::error::Result;
use crate::keys::meta_key;

impl ModelDb {
    /// Abhi ki tasveer: vector graph files `ann_dir` mein link hoti hain aur storage ka cut lautta hai (disk par use
    /// [`CheckpointCut::write_to`] likhta hai).
    pub fn begin_checkpoint(&self, ann_dir: &Path) -> Result<CheckpointCut> {
        // Files pehle, cut baad mein: file ka ts data se aage nahi ho sakta.
        self.indexer().link_files(ann_dir)?;
        Ok(self
            .manager()
            .engine()
            .inner()
            .begin_checkpoint()
            .map_err(TxnError::from)?)
    }

    /// Aaye hue checkpoint ki tables apne folder mein lao aur kholo. Data abhi nahi badalta; galat ya na samajh aane wala
    /// checkpoint, ya bhari disk, yahin pakdi jaati hai.
    pub fn prepare_checkpoint(&self, staged: StagedCheckpoint) -> Result<PreparedInstall> {
        Ok(self
            .manager()
            .engine()
            .inner()
            .prepare_install(staged)
            .map_err(TxnError::from)?)
    }

    /// Poora database ek jhatke mein `ready` se badlo. `ann_dir` = saath aayi graph files (na ho to graphs vectors se
    /// banenge). Chalti transactions [`TxnError::Replaced`] paati hain.
    pub fn install_checkpoint(
        self: &Arc<Self>,
        ready: PreparedInstall,
        ann_dir: &Path,
    ) -> Result<()> {
        self.indexer().replace_all(ready, ann_dir)?;
        self.catalog.forget_data();
        Ok(())
    }
}

/// `meta_put(name)` wali value ki storage key, checkpoint ko bina khole padhne ke liye.
pub fn meta_storage_key(name: &[u8]) -> Vec<u8> {
    meta_key(name)
}
