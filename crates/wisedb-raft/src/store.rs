//! Raft log storage: apne LSM engine (`Db`) par, **alag directory** mein.
//!
//! Plan mein data ke engine mein hi `[0xF0]`/`[0xF1]` prefix the. Humne alag `Db` instance rakha (decision 0022):
//! data engine MVCC keys (`escaped key ++ ts`) par chalta hai, aur Raft log ki keys us format ki nahi hain; mila dene
//! se MVCC compaction aur GC raw keys par galat chalte. Engine wahi hai, bas alag directory.
//!
//! Keys: `F0 ++ index (be u64)` = entry (JSON); `F1 'v'` = vote; `F1 'c'` = committed; `F1 'p'` = last purged;
//! `F1 'l'` = last log id (har append ke saath usi batch mein, taaki start par poora log scan na karna pade).

use std::fmt::Debug;
use std::io;
use std::ops::{Bound, RangeBounds};
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use openraft::storage::{IOFlushed, LogState, RaftLogStorage};
use openraft::type_config::alias::{EntryOf, LogIdOf, VoteOf};
use openraft::{OptionalSend, RaftLogReader};
use wisedb_storage::{Db, Engine, SyncMode, WriteBatch};

use crate::types::TypeConfig;

const LOG: u8 = 0xF0;
const META: u8 = 0xF1;

fn log_key(index: u64) -> Vec<u8> {
    let mut k = vec![LOG];
    k.extend_from_slice(&index.to_be_bytes());
    k
}
fn meta_key(name: u8) -> Vec<u8> {
    vec![META, name]
}
fn io_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn put_json<T: serde::Serialize>(batch: &mut WriteBatch, key: Vec<u8>, v: &T) -> io::Result<()> {
    batch.put(
        Bytes::from(key),
        Bytes::from(serde_json::to_vec(v).map_err(io_err)?),
    );
    Ok(())
}
fn get_json<T: serde::de::DeserializeOwned>(db: &Db, key: &[u8]) -> io::Result<Option<T>> {
    match db.get(key).map_err(io_err)? {
        None => Ok(None),
        Some(b) => Ok(Some(serde_json::from_slice(&b).map_err(io_err)?)),
    }
}

// Blocking disk kaam tokio worker ko na roke.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(io_err)?
}

/// Log store. `Db` `EveryWrite` sync par khulta hai: `append` ka callback tabhi jab entries disk par hon
/// (Raft ka vote aur log durable hona zaroori hai, warna crash ke baad dohri vote / lost commit ho sakta hai).
#[derive(Clone)]
pub struct LogStore {
    db: Arc<Db>,
    // `StateMachine::alive` jaisa hi; `db` ke baad drop ho.
    alive: Option<tokio::sync::mpsc::Sender<()>>,
}

impl LogStore {
    /// `dir` mein khola (ya banaya) hua log store.
    pub fn open(dir: impl AsRef<Path>) -> io::Result<Self> {
        let db = Db::open_with(dir, SyncMode::EveryWrite).map_err(io_err)?;
        Ok(Self {
            db: Arc::new(db),
            alive: None,
        })
    }

    // Is store ki har copy (log readers bhi) `alive` saath rakhti hai.
    pub(crate) fn tracked(mut self, alive: tokio::sync::mpsc::Sender<()>) -> Self {
        self.alive = Some(alive);
        self
    }
}

impl RaftLogReader<TypeConfig> for LogStore {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + OptionalSend>(
        &mut self,
        range: RB,
    ) -> Result<Vec<EntryOf<TypeConfig>>, io::Error> {
        let start = match range.start_bound() {
            Bound::Included(s) => *s,
            Bound::Excluded(s) => s.saturating_add(1),
            Bound::Unbounded => 0,
        };
        // `end` exclusive key: Included(e) -> e+1, Unbounded -> META prefix (LOG ke baad ka pehla).
        let end_key = match range.end_bound() {
            Bound::Included(e) => log_key(e.saturating_add(1)),
            Bound::Excluded(e) => log_key(*e),
            Bound::Unbounded => vec![META],
        };
        let db = Arc::clone(&self.db);
        blocking(move || {
            let mut out = Vec::new();
            for item in db.scan(&log_key(start), &end_key).map_err(io_err)? {
                let (_, v) = item.map_err(io_err)?;
                out.push(serde_json::from_slice(&v).map_err(io_err)?);
            }
            Ok(out)
        })
        .await
    }

    async fn read_vote(&mut self) -> Result<Option<VoteOf<TypeConfig>>, io::Error> {
        let db = Arc::clone(&self.db);
        blocking(move || get_json(&db, &meta_key(b'v'))).await
    }
}

impl RaftLogStorage<TypeConfig> for LogStore {
    type LogReader = LogStore;

    async fn get_log_state(&mut self) -> Result<LogState<TypeConfig>, io::Error> {
        let db = Arc::clone(&self.db);
        blocking(move || {
            let purged: Option<LogIdOf<TypeConfig>> = get_json(&db, &meta_key(b'p'))?;
            let last: Option<LogIdOf<TypeConfig>> = get_json(&db, &meta_key(b'l'))?;
            // Sab purge ho gaya ho to last = purged.
            let last = last.or(purged);
            Ok(LogState {
                last_purged_log_id: purged,
                last_log_id: last,
            })
        })
        .await
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }

    async fn save_vote(&mut self, vote: &VoteOf<TypeConfig>) -> Result<(), io::Error> {
        let db = Arc::clone(&self.db);
        let vote = *vote;
        blocking(move || {
            let mut b = WriteBatch::new();
            put_json(&mut b, meta_key(b'v'), &vote)?;
            db.write_batch(b).map_err(io_err)
        })
        .await
    }

    async fn save_committed(
        &mut self,
        committed: Option<LogIdOf<TypeConfig>>,
    ) -> Result<(), io::Error> {
        let db = Arc::clone(&self.db);
        blocking(move || {
            let mut b = WriteBatch::new();
            put_json(&mut b, meta_key(b'c'), &committed)?;
            db.write_batch(b).map_err(io_err)
        })
        .await
    }

    async fn read_committed(&mut self) -> Result<Option<LogIdOf<TypeConfig>>, io::Error> {
        let db = Arc::clone(&self.db);
        blocking(move || {
            Ok(get_json::<Option<LogIdOf<TypeConfig>>>(&db, &meta_key(b'c'))?.flatten())
        })
        .await
    }

    async fn append<I>(
        &mut self,
        entries: I,
        callback: IOFlushed<TypeConfig>,
    ) -> Result<(), io::Error>
    where
        I: IntoIterator<Item = EntryOf<TypeConfig>> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let entries: Vec<EntryOf<TypeConfig>> = entries.into_iter().collect();
        let db = Arc::clone(&self.db);
        let res = blocking(move || {
            let mut b = WriteBatch::new();
            let mut last = None;
            for e in &entries {
                put_json(&mut b, log_key(e.log_id.index), e)?;
                last = Some(e.log_id);
            }
            if let Some(last) = last {
                // last_log_id usi atomic batch mein.
                put_json(&mut b, meta_key(b'l'), &last)?;
                db.write_batch(b).map_err(io_err)?;
            }
            Ok(())
        })
        .await;
        // Callback result ke saath: fail hone par Raft ko batao.
        match res {
            Ok(()) => {
                callback.io_completed(Ok(()));
                Ok(())
            }
            Err(e) => {
                let msg = e.to_string();
                callback.io_completed(Err(io_err(&msg)));
                Err(io_err(msg))
            }
        }
    }

    async fn truncate_after(
        &mut self,
        last_log_id: Option<LogIdOf<TypeConfig>>,
    ) -> Result<(), io::Error> {
        let db = Arc::clone(&self.db);
        blocking(move || {
            // `last_log_id` ke baad ki saari entries hatao. None = sab hatao.
            let from = last_log_id.as_ref().map_or(0, |l| l.index + 1);
            let mut b = WriteBatch::new();
            for item in db.scan(&log_key(from), &[META]).map_err(io_err)? {
                let (k, _) = item.map_err(io_err)?;
                b.delete(k);
            }
            match &last_log_id {
                Some(l) => put_json(&mut b, meta_key(b'l'), l)?,
                None => b.delete(Bytes::from(meta_key(b'l'))),
            }
            db.write_batch(b).map_err(io_err)
        })
        .await
    }

    async fn purge(&mut self, log_id: LogIdOf<TypeConfig>) -> Result<(), io::Error> {
        let db = Arc::clone(&self.db);
        blocking(move || {
            // `log_id` tak (inclusive) saari entries hatao.
            let mut b = WriteBatch::new();
            for item in db
                .scan(&log_key(0), &log_key(log_id.index + 1))
                .map_err(io_err)?
            {
                let (k, _) = item.map_err(io_err)?;
                b.delete(k);
            }
            put_json(&mut b, meta_key(b'p'), &log_id)?;
            db.write_batch(b).map_err(io_err)
        })
        .await
    }
}
