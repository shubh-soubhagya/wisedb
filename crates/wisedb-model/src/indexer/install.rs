//! Raft snapshot (checkpoint) ke saath graph files: sender par link karna, receiver par poora data badalte waqt purane
//! graphs hatana aur aayi hui files apnana (Day 68).
//!
//! Graph files sirf cache hain: na aayein ya bemel nikle to graph vectors se dobara banta hai. Isliye yahan ki har
//! gadbad ka ek hi matlab hona chahiye: **purane** data ka graph naye data par kabhi na dikhe.

use std::io;
use std::path::Path;

use wisedb_storage::{PreparedInstall, StorageError};

use super::{lock, wr, Indexer};
use crate::ann_file;
use crate::error::Result;

impl Indexer {
    /// Maujooda graph files `to` mein link karo. Storage ki tasveer isse **baad** mein leni hai, taaki kisi file ka ts data
    /// se aage na ho. Link na bane to wo file chhod dete hain (receiver graph khud bana lega).
    pub(crate) fn link_files(&self, to: &Path) -> Result<()> {
        let files = self.files();
        if files.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(to)?;
        for (id, path) in files {
            if let Err(e) = std::fs::hard_link(&path, ann_file::path_of(to, id)) {
                tracing::warn!(index_id = id, error = %e, "ann graph file checkpoint mein nahi gayi");
            }
        }
        Ok(())
    }

    /// Poora data `ready` se badlo; `ann` = uske saath aayi graph files ka folder.
    pub(crate) fn replace_all(&self, ready: PreparedInstall, ann: &Path) -> Result<()> {
        // Poore badlav ke aar-paar: na trim purana hisaab naye data par likhe, na checkpoint purana graph publish kare.
        // Lock order: trim_gate -> txn gate (trim ka commit bhi isi order mein).
        let _gate = lock(&self.trim_gate);
        self.manager.replace_data(ready, || {
            // Purani files commit se PEHLE: do nodes ka epoch barabar ho sakta hai (dono 0), isliye load ki jaanch purani
            // file ko naye data ki maan sakti thi. Na hate to install hi nahi.
            for (id, path) in self.files() {
                ann_file::remove(&path).map_err(StorageError::Io)?;
                if path.exists() {
                    return Err(StorageError::Io(io::Error::other(format!(
                        "purani ann graph file {id} nahi hati"
                    ))));
                }
            }
            // Files ke BAAD map: is se pehle bana slot map se bahar, baad ka naya data padhega (`begin` abhi ruka hai).
            wr(&self.indexes).clear();
            Ok(())
        })?;
        if let Ok(entries) = std::fs::read_dir(ann) {
            std::fs::create_dir_all(&self.dir)?;
            for e in entries.flatten() {
                let Some(id) = e.file_name().to_str().and_then(ann_file::id_of) else {
                    continue;
                };
                if let Err(e) = std::fs::rename(e.path(), ann_file::path_of(&self.dir, id)) {
                    tracing::warn!(index_id = id, error = %e, "ann graph file nahi aayi: graph dobara banega");
                }
            }
        }
        self.adopt_files();
        Ok(())
    }
}
