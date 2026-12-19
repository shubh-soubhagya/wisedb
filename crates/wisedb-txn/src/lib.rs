//! WiseDB transactions: Snapshot Isolation + optimistic (first-committer-wins) conflict check.
//!
//! # Model
//! - `begin` ek `read_ts` deta hai = ab tak ka aakhri committed ts. Transaction ko poori umar wahi snapshot dikhta hai.
//! - `put` / `delete` sirf local buffer mein jaate hain; disk par kuch nahi.
//! - `commit`: agar kisi aur transaction ne **meri likhi hui kisi key** ko mere `read_ts` ke baad commit kiya,
//!   to [`TxnError::Conflict`] (client retry kare). Warna saari writes ek hi atomic batch mein, ek naye `commit_ts` par.
//! - Commit ek lock ke andar hota hai, isliye commit order = ts order, aur koi naya transaction aadha commit nahi dekhta.
//!
//! # Kya guarantee hai, kya nahi
//! Snapshot Isolation hai, Serializable nahi: do transactions alag keys likhkar write-skew kar sakte hain
//! (dono ne ek doosre ki key padhi, dono ne apni likhi). Read-set validation baad mein jodi ja sakti hai.
//!
//! # Crash safety
//! Poora transaction ek `write_batch_at` = ek WAL record. Crash par ya to saari writes aati hain ya ek bhi nahi.
//! `last_ts` bhi usi batch mein ek reserved key mein likha jaata hai, isliye restart par ts peeche nahi jaata.
//!
//! # Seema
//! Ek `MvccDb` par ek hi `TxnManager` banao (dusra manager ts aur conflicts ek doosre ke nahi dekhega).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use wisedb_storage::{MvccDb, MvccEngine, StorageError, Ts, WriteBatch};

/// Is prefix wali keys WiseDB ke andar ki hain; user inhe nahi likh sakta.
const RESERVED_PREFIX: &[u8] = b"\0wisedb\0";
/// Aakhri committed ts yahin likha jaata hai (har commit ke batch mein).
const LAST_TS_KEY: &[u8] = b"\0wisedb\0last_ts";

/// Transaction ke errors.
#[derive(Debug, thiserror::Error)]
pub enum TxnError {
    /// Kisi aur transaction ne meri likhi key ko mere snapshot ke baad commit kar diya. Dobara try karo.
    #[error("write conflict: key kisi aur transaction ne commit kar di")]
    Conflict,
    /// Key `\0wisedb\0` se shuru hoti hai, jo andar ke kaam ke liye reserved hai.
    #[error("key ka prefix reserved hai")]
    ReservedKey,
    /// Neeche ke storage ka error.
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Transactions ka result.
pub type TxnResult<T> = std::result::Result<T, TxnError>;

// Manager ki shared state (ek Mutex ke andar).
#[derive(Debug)]
struct State {
    // Aakhri poori tarah commit hua ts.
    last_committed: u64,
    // Key -> uska aakhri commit ts (sirf wo jo kisi chalte transaction ke liye maayne rakh sakte hain).
    recent: HashMap<Bytes, u64>,
    // Commits ka log, ts ke order mein: pruning ke liye (key-by-key `recent` scan na karna pade).
    log: VecDeque<(u64, Vec<Bytes>)>,
    // Chalte transactions ke `read_ts` aur har ts par kitne.
    active: BTreeMap<u64, usize>,
}

impl State {
    // Transaction khatam: active se hatao aur jo conflict history ab kisi ke kaam ki nahi use saaf karo.
    fn finish(&mut self, read_ts: u64) {
        if let Some(count) = self.active.get_mut(&read_ts) {
            *count -= 1;
            if *count == 0 {
                self.active.remove(&read_ts);
            }
        }
        // Commit sirf tab conflict banata hai jab uska ts kisi chalte transaction ke read_ts se bada ho.
        // Isliye `<= sabse purana read_ts` wali history bekaar hai. Koi chalta nahi to saari.
        let oldest = self.active.keys().next().copied().unwrap_or(u64::MAX);
        while let Some((ts, _)) = self.log.front() {
            if *ts > oldest {
                break;
            }
            let Some((ts, keys)) = self.log.pop_front() else {
                break;
            };
            for key in keys {
                // Key kisi nayi commit se overwrite ho chuki ho to wo entry rehne do.
                if self.recent.get(&key) == Some(&ts) {
                    self.recent.remove(&key);
                }
            }
        }
    }
}

/// Transactions ka manager: ts baantta hai aur conflicts pakadta hai.
#[derive(Debug)]
pub struct TxnManager {
    engine: Arc<MvccDb>,
    state: Mutex<State>,
}

impl TxnManager {
    /// `engine` par manager banata hai. Pichhla aakhri ts storage se padhta hai, isliye restart ke baad ts aage badhte hain.
    pub fn open(engine: Arc<MvccDb>) -> TxnResult<Arc<Self>> {
        let last = match engine.get_at(LAST_TS_KEY, Ts(u64::MAX))? {
            None => 0,
            Some(bytes) => {
                let raw: [u8; 8] = bytes[..].try_into().map_err(|_| {
                    StorageError::Corruption("last_ts ki value 8 bytes ki nahi".into())
                })?;
                u64::from_le_bytes(raw)
            }
        };
        Ok(Arc::new(Self {
            engine,
            state: Mutex::new(State {
                last_committed: last,
                recent: HashMap::new(),
                log: VecDeque::new(),
                active: BTreeMap::new(),
            }),
        }))
    }

    // Poisoned lock se bhi state lete hain: state sirf write ke baad (jo fail nahi hota) badalti hai.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Naya transaction shuru karta hai. Snapshot = ab tak ke saare committed writes.
    pub fn begin(self: &Arc<Self>) -> Txn {
        let mut state = self.lock();
        let read_ts = state.last_committed;
        *state.active.entry(read_ts).or_insert(0) += 1;
        Txn {
            manager: Arc::clone(self),
            read_ts: Ts(read_ts),
            writes: BTreeMap::new(),
            finished: false,
        }
    }

    /// Aakhri committed ts.
    pub fn last_committed(&self) -> Ts {
        Ts(self.lock().last_committed)
    }

    /// Conflict history mein abhi kitni keys hain (testing/monitoring ke liye).
    pub fn tracked_keys(&self) -> usize {
        self.lock().recent.len()
    }
}

/// Ek transaction. `commit` ya drop (= rollback) par khatam.
#[derive(Debug)]
pub struct Txn {
    manager: Arc<TxnManager>,
    read_ts: Ts,
    // Local buffer: `Some(value)` = put, `None` = delete. BTreeMap: dobara likhne par aakhri jeete.
    writes: BTreeMap<Bytes, Option<Bytes>>,
    // commit ho chuka (Drop dobara finish na kare).
    finished: bool,
}

impl Txn {
    /// Is transaction ka snapshot ts.
    pub fn read_ts(&self) -> Ts {
        self.read_ts
    }

    /// `key` padhta hai: pehle apni likhi hui (local buffer), warna snapshot se.
    pub fn get(&self, key: &[u8]) -> TxnResult<Option<Bytes>> {
        if let Some(local) = self.writes.get(key) {
            return Ok(local.clone());
        }
        // Reserved key user ko nahi dikhti.
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        Ok(self.manager.engine.get_at(key, self.read_ts)?)
    }

    /// `key` ko `value` par set karta hai (commit tak sirf local).
    pub fn put(&mut self, key: &[u8], value: &[u8]) -> TxnResult<()> {
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        self.writes.insert(
            Bytes::copy_from_slice(key),
            Some(Bytes::copy_from_slice(value)),
        );
        Ok(())
    }

    /// `key` ko delete karta hai (commit tak sirf local).
    pub fn delete(&mut self, key: &[u8]) -> TxnResult<()> {
        if key.starts_with(RESERVED_PREFIX) {
            return Err(TxnError::ReservedKey);
        }
        self.writes.insert(Bytes::copy_from_slice(key), None);
        Ok(())
    }

    /// Commit: conflict check, phir ek atomic batch. Safal hone par `commit_ts`.
    ///
    /// Sirf padhne wala (koi write nahi) transaction kuch nahi likhta aur apna `read_ts` lautata hai.
    pub fn commit(mut self) -> TxnResult<Ts> {
        let manager = Arc::clone(&self.manager);
        let read_ts = self.read_ts.0;
        // Pura commit ek lock ke andar: check -> write -> state update. Isse commit order = ts order.
        let mut state = manager.lock();
        self.finished = true;

        let result = if self.writes.is_empty() {
            Ok(self.read_ts)
        } else if self
            .writes
            .keys()
            .any(|key| state.recent.get(key).is_some_and(|&ts| ts > read_ts))
        {
            Err(TxnError::Conflict)
        } else {
            let commit_ts = state.last_committed + 1;
            let mut batch = WriteBatch::new();
            for (key, value) in &self.writes {
                match value {
                    Some(value) => batch.put(key.clone(), value.clone()),
                    None => batch.delete(key.clone()),
                }
            }
            // last_ts isi batch mein: ts aur data ek saath atomic.
            batch.put(
                Bytes::from_static(LAST_TS_KEY),
                Bytes::copy_from_slice(&commit_ts.to_le_bytes()),
            );
            match manager.engine.write_batch_at(batch, Ts(commit_ts)) {
                Ok(()) => {
                    let keys: Vec<Bytes> = self.writes.keys().cloned().collect();
                    for key in &keys {
                        state.recent.insert(key.clone(), commit_ts);
                    }
                    state.log.push_back((commit_ts, keys));
                    state.last_committed = commit_ts;
                    Ok(Ts(commit_ts))
                }
                Err(e) => Err(TxnError::Storage(e)),
            }
        };
        state.finish(read_ts);
        result
    }

    /// Transaction chhod do; kuch likha nahi jaata. (Drop se bhi wahi hota hai.)
    pub fn rollback(self) {}
}

impl Drop for Txn {
    // Commit/rollback na hua ho to bhi chalte transactions ki list se hatao, warna conflict history kabhi saaf nahi hoti.
    fn drop(&mut self) {
        if !self.finished {
            self.manager.lock().finish(self.read_ts.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use tempfile::{tempdir, TempDir};
    use wisedb_storage::{Db, DbOptions, SsTableOptions, SyncMode};

    fn db_options() -> DbOptions {
        DbOptions {
            memtable_size_limit: 2048,
            sync_mode: SyncMode::OsDecides,
            sstable: SsTableOptions {
                block_size: 256,
                bloom_bits_per_key: 10,
            },
            l0_compaction_trigger: 2,
            target_file_size: 4096,
            ..DbOptions::default()
        }
    }

    fn open(dir: &TempDir) -> Arc<TxnManager> {
        let db = Db::open_with_options(dir.path(), db_options()).unwrap();
        TxnManager::open(Arc::new(MvccDb::new(db))).unwrap()
    }

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    // Ek key set karke commit.
    fn set(mgr: &Arc<TxnManager>, key: &str, value: &str) -> Ts {
        let mut txn = mgr.begin();
        txn.put(key.as_bytes(), value.as_bytes()).unwrap();
        txn.commit().unwrap()
    }

    // Apni likhi hui value commit se pehle dikhe, aur commit ke baad naye transaction ko.
    #[test]
    fn read_your_own_writes_and_commit_visibility() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let mut t = mgr.begin();
        assert_eq!(t.get(b"k").unwrap(), None);
        t.put(b"k", b"v").unwrap();
        assert_eq!(t.get(b"k").unwrap(), Some(b("v")));
        // Doosre transaction ko abhi nahi dikhta.
        assert_eq!(mgr.begin().get(b"k").unwrap(), None);
        t.delete(b"k").unwrap();
        assert_eq!(t.get(b"k").unwrap(), None);
        t.put(b"k", b"v2").unwrap();
        let ts = t.commit().unwrap();
        assert_eq!(ts, Ts(1));
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("v2")));
    }

    // Snapshot: shuru hone ke baad hue commits nahi dikhte.
    #[test]
    fn snapshot_ignores_later_commits() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "k", "old");
        let reader = mgr.begin();
        set(&mgr, "k", "new");
        set(&mgr, "other", "x");
        assert_eq!(reader.get(b"k").unwrap(), Some(b("old")));
        assert_eq!(reader.get(b"other").unwrap(), None);
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("new")));
    }

    // Plan ka checkpoint: 2 transactions same key likhein, ek fail ho.
    #[test]
    fn second_writer_of_same_key_conflicts() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let mut a = mgr.begin();
        let mut c = mgr.begin();
        a.put(b"k", b"from-a").unwrap();
        c.put(b"k", b"from-c").unwrap();
        a.commit().unwrap();
        assert!(matches!(c.commit(), Err(TxnError::Conflict)));
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("from-a")));
        // Retry naye snapshot par chalta hai.
        let mut retry = mgr.begin();
        retry.put(b"k", b"from-c").unwrap();
        retry.commit().unwrap();
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("from-c")));
    }

    // Alag keys likhne wale dono commit hon; delete bhi conflict banata hai.
    #[test]
    fn disjoint_writes_commit_and_delete_conflicts() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "x", "1");
        let mut a = mgr.begin();
        let mut c = mgr.begin();
        a.put(b"a", b"1").unwrap();
        c.put(b"c", b"1").unwrap();
        a.commit().unwrap();
        c.commit().unwrap();
        let mut d1 = mgr.begin();
        let mut d2 = mgr.begin();
        d1.delete(b"x").unwrap();
        d2.put(b"x", b"2").unwrap();
        d1.commit().unwrap();
        assert!(matches!(d2.commit(), Err(TxnError::Conflict)));
        assert_eq!(mgr.begin().get(b"x").unwrap(), None);
    }

    // Read-only commit kuch nahi likhta aur ts nahi badhata. Rollback/drop se kuch nahi likhta.
    #[test]
    fn read_only_and_rollback_write_nothing() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "k", "v");
        let t = mgr.begin();
        assert_eq!(t.commit().unwrap(), Ts(1));
        assert_eq!(mgr.last_committed(), Ts(1));
        let mut t = mgr.begin();
        t.put(b"k", b"lost").unwrap();
        t.rollback();
        let mut t = mgr.begin();
        t.put(b"k", b"lost2").unwrap();
        drop(t);
        assert_eq!(mgr.last_committed(), Ts(1));
        assert_eq!(mgr.begin().get(b"k").unwrap(), Some(b("v")));
    }

    // Reserved keys user ke liye band.
    #[test]
    fn reserved_keys_are_rejected() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let mut t = mgr.begin();
        assert!(matches!(
            t.put(b"\0wisedb\0x", b"v"),
            Err(TxnError::ReservedKey)
        ));
        assert!(matches!(
            t.delete(b"\0wisedb\0"),
            Err(TxnError::ReservedKey)
        ));
        assert!(matches!(t.get(LAST_TS_KEY), Err(TxnError::ReservedKey)));
        // Milti-julti par reserved nahi: theek.
        t.put(b"\0wisedb", b"ok").unwrap();
        t.put(b"wisedb", b"ok").unwrap();
    }

    // Restart ke baad data aur ts dono: ts peeche nahi jaata, purane commits ke saath conflict nahi.
    #[test]
    fn timestamps_and_data_survive_restart() {
        let dir = tempdir().unwrap();
        {
            let mgr = open(&dir);
            set(&mgr, "a", "1");
            set(&mgr, "b", "2");
            set(&mgr, "a", "3");
            assert_eq!(mgr.last_committed(), Ts(3));
        }
        let mgr = open(&dir);
        assert_eq!(mgr.last_committed(), Ts(3));
        let t = mgr.begin();
        assert_eq!(t.read_ts(), Ts(3));
        assert_eq!(t.get(b"a").unwrap(), Some(b("3")));
        assert_eq!(set(&mgr, "a", "4"), Ts(4));
    }

    // Conflict history chalte transactions ke khatam hone par saaf ho jaaye.
    #[test]
    fn conflict_history_is_pruned() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        let long_reader = mgr.begin();
        for i in 0..50 {
            set(&mgr, &format!("k{i}"), "v");
        }
        // long_reader zinda hai: history rakhni padti hai.
        assert_eq!(mgr.tracked_keys(), 50);
        drop(long_reader);
        // Agla transaction khatam hote hi sab saaf.
        mgr.begin().rollback();
        assert_eq!(mgr.tracked_keys(), 0);
        // Commit ke baad bhi (koi chalta nahi).
        set(&mgr, "z", "1");
        assert_eq!(mgr.tracked_keys(), 0);
    }

    // Classic lost-update test: kai threads ek counter badhate hain, conflict par retry. Gina hua total sahi hona chahiye.
    #[test]
    fn concurrent_counter_has_no_lost_updates() {
        let dir = tempdir().unwrap();
        let mgr = open(&dir);
        set(&mgr, "counter", "0");
        const THREADS: usize = 4;
        const PER_THREAD: usize = 50;
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let mgr = Arc::clone(&mgr);
                std::thread::spawn(move || {
                    let mut conflicts = 0usize;
                    for _ in 0..PER_THREAD {
                        loop {
                            let mut t = mgr.begin();
                            let n: u64 =
                                String::from_utf8(t.get(b"counter").unwrap().unwrap().to_vec())
                                    .unwrap()
                                    .parse()
                                    .unwrap();
                            t.put(b"counter", (n + 1).to_string().as_bytes()).unwrap();
                            match t.commit() {
                                Ok(_) => break,
                                Err(TxnError::Conflict) => conflicts += 1,
                                Err(e) => panic!("{e}"),
                            }
                        }
                    }
                    conflicts
                })
            })
            .collect();
        let conflicts: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
        let value = mgr.begin().get(b"counter").unwrap().unwrap();
        assert_eq!(value, b(&(THREADS * PER_THREAD).to_string()));
        // Har safal commit ek ts: 1 (init) + THREADS * PER_THREAD.
        assert_eq!(mgr.last_committed(), Ts(1 + (THREADS * PER_THREAD) as u64));
        eprintln!("conflicts (retry hue): {conflicts}");
        assert_eq!(mgr.tracked_keys(), 0);
    }

    // Transaction ki saari writes crash/restart ke baad saath-saath dikhein (ek atomic batch).
    #[test]
    fn multi_key_transaction_is_all_or_nothing_after_restart() {
        let dir = tempdir().unwrap();
        {
            let mgr = open(&dir);
            let mut t = mgr.begin();
            for i in 0..100 {
                t.put(format!("key{i:03}").as_bytes(), b"v").unwrap();
            }
            t.commit().unwrap();
            // Drop bina flush: sirf WAL mein.
        }
        let mgr = open(&dir);
        let t = mgr.begin();
        for i in 0..100 {
            assert_eq!(
                t.get(format!("key{i:03}").as_bytes()).unwrap(),
                Some(b("v"))
            );
        }
    }

    // Plan ka checkpoint: batch ke beech crash (WAL ka aakhri record adhoora) to poora transaction ya kuch nahi.
    #[test]
    fn torn_commit_record_loses_the_whole_transaction() {
        let dir = tempdir().unwrap();
        {
            let mgr = open(&dir);
            set(&mgr, "safe", "1");
            let mut t = mgr.begin();
            for i in 0..100 {
                t.put(format!("key{i:03}").as_bytes(), b"v").unwrap();
            }
            t.commit().unwrap();
        }
        // Sabse naya WAL: uska aakhri record (bada transaction) beech se kaat do.
        let mut wals: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "wal"))
            .collect();
        wals.sort();
        let wal = wals.last().unwrap();
        let len = std::fs::metadata(wal).unwrap().len();
        let file = std::fs::OpenOptions::new().write(true).open(wal).unwrap();
        file.set_len(len - 10).unwrap();
        drop(file);

        let mgr = open(&dir);
        let t = mgr.begin();
        assert_eq!(t.get(b"safe").unwrap(), Some(b("1")));
        for i in 0..100 {
            assert_eq!(
                t.get(format!("key{i:03}").as_bytes()).unwrap(),
                None,
                "key {i}"
            );
        }
        // last_ts bhi usi batch ke saath gaya: ts peeche aaya, aur naya commit usi ts par ban sakta hai.
        assert_eq!(mgr.last_committed(), Ts(1));
        assert_eq!(set(&mgr, "next", "1"), Ts(2));
    }

    // Model: 3 slots, random begin/put/delete/get/commit/rollback ek thread se interleave. Model SI ke niyam
    // seedhe likhta hai (committed log + conflict = "mere likhe key par read_ts ke baad koi commit").
    #[derive(Clone, Debug)]
    enum Op {
        Begin(usize),
        Put(usize, u8, u8),
        Delete(usize, u8),
        Get(usize, u8),
        Commit(usize),
        Rollback(usize),
    }

    fn op_strategy() -> impl Strategy<Value = Op> {
        prop_oneof![
            3 => (0usize..3).prop_map(Op::Begin),
            6 => (0usize..3, 0u8..5, any::<u8>()).prop_map(|(s, k, v)| Op::Put(s, k, v)),
            2 => (0usize..3, 0u8..5).prop_map(|(s, k)| Op::Delete(s, k)),
            6 => (0usize..3, 0u8..5).prop_map(|(s, k)| Op::Get(s, k)),
            4 => (0usize..3).prop_map(Op::Commit),
            1 => (0usize..3).prop_map(Op::Rollback),
        ]
    }

    // Model ka ek chalta transaction.
    struct ModelTxn {
        read_ts: u64,
        writes: BTreeMap<u8, Option<u8>>,
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        #[test]
        fn matches_snapshot_isolation_model(ops in proptest::collection::vec(op_strategy(), 0..80)) {
            let dir = tempdir().unwrap();
            let mut mgr = open(&dir);
            let mut txns: [Option<Txn>; 3] = [None, None, None];
            let mut models: [Option<ModelTxn>; 3] = [None, None, None];
            // Model ka committed log: (commit_ts, key -> Option<value>).
            let mut log: Vec<(u64, BTreeMap<u8, Option<u8>>)> = Vec::new();
            let mut last = 0u64;
            let visible = |log: &Vec<(u64, BTreeMap<u8, Option<u8>>)>, key: u8, ts: u64| -> Option<u8> {
                log.iter()
                    .rfind(|(cts, w)| *cts <= ts && w.contains_key(&key))
                    .and_then(|(_, w)| w[&key])
            };
            let key_bytes = |k: u8| vec![b'k', k];
            for op in ops {
                match op {
                    Op::Begin(s) => {
                        if txns[s].is_none() {
                            let t = mgr.begin();
                            prop_assert_eq!(t.read_ts(), Ts(last));
                            txns[s] = Some(t);
                            models[s] = Some(ModelTxn { read_ts: last, writes: BTreeMap::new() });
                        }
                    }
                    Op::Put(s, k, v) => {
                        if let (Some(t), Some(m)) = (txns[s].as_mut(), models[s].as_mut()) {
                            t.put(&key_bytes(k), &[v]).unwrap();
                            m.writes.insert(k, Some(v));
                        }
                    }
                    Op::Delete(s, k) => {
                        if let (Some(t), Some(m)) = (txns[s].as_mut(), models[s].as_mut()) {
                            t.delete(&key_bytes(k)).unwrap();
                            m.writes.insert(k, None);
                        }
                    }
                    Op::Get(s, k) => {
                        if let (Some(t), Some(m)) = (txns[s].as_ref(), models[s].as_ref()) {
                            let expected = match m.writes.get(&k) {
                                Some(local) => *local,
                                None => visible(&log, k, m.read_ts),
                            };
                            let got = t.get(&key_bytes(k)).unwrap().map(|b| b[0]);
                            prop_assert_eq!(got, expected);
                        }
                    }
                    Op::Commit(s) => {
                        if let (Some(t), Some(m)) = (txns[s].take(), models[s].take()) {
                            let conflict = m.writes.keys().any(|k| {
                                log.iter().any(|(cts, w)| *cts > m.read_ts && w.contains_key(k))
                            });
                            let result = t.commit();
                            if m.writes.is_empty() {
                                prop_assert_eq!(result.unwrap(), Ts(m.read_ts));
                            } else if conflict {
                                prop_assert!(matches!(result, Err(TxnError::Conflict)));
                            } else {
                                last += 1;
                                prop_assert_eq!(result.unwrap(), Ts(last));
                                log.push((last, m.writes));
                            }
                        }
                    }
                    Op::Rollback(s) => {
                        if let Some(t) = txns[s].take() {
                            t.rollback();
                            models[s] = None;
                        }
                    }
                }
            }
            // Baaki transactions chhodo, restart karo: committed state model jaisi.
            drop(txns);
            drop(mgr);
            mgr = open(&dir);
            prop_assert_eq!(mgr.last_committed(), Ts(last));
            let t = mgr.begin();
            for k in 0u8..5 {
                prop_assert_eq!(t.get(&key_bytes(k)).unwrap().map(|b| b[0]), visible(&log, k, last));
            }
        }
    }
}
