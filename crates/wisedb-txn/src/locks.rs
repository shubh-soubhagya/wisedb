//! Row locks (Day 42): key -> owner + FIFO waiters, conflict history wale hi shards mein, aur deadlock ke liye wait-for
//! graph. Faisle: `docs/decisions/0040-row-locks.md`.
//!
//! Lock table shard ke **andar** hai, isliye commit ka "koi aur lock pakde hai?" aur conflict check + record ek hi mutex
//! ke andar hote hain: check ke baad aur record se pehle koi beech mein lock nahi le sakta.
//!
//! Mutex ka order: `waits` -> shard. Shard pakad kar `waits` kabhi nahi lete.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::pipeline::Shards;
use crate::{lock, TxnError, TxnResult};

/// `--lock-wait-ms` ka default.
pub(crate) const DEFAULT_LOCK_WAIT: Duration = Duration::from_secs(5);

/// Ek locked key ka haal.
#[derive(Debug)]
pub(crate) struct LockEntry {
    /// Abhi ka maalik (txn id).
    pub(crate) owner: u64,
    // Line mein khade txns, aane ke order mein, har ek ka apna condvar: lock chhootne par sirf agla jaagta hai.
    queue: VecDeque<(u64, Arc<Condvar>)>,
}

/// Row locks ke counters ki tasveer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockStats {
    /// Abhi intezaar kar rahe transactions.
    pub waiting: u64,
    /// Ab tak kitni baar kisi ko rukna pada.
    pub waits: u64,
    /// Deadlock ki wajah se abort hue.
    pub deadlocks: u64,
    /// Lock wait timeout se abort hue.
    pub timeouts: u64,
}

// Wait-for graph ka ek node: ek txn ek waqt par ek hi key ke liye rukta hai.
#[derive(Debug)]
struct Waiting {
    key: Bytes,
    // Kitna kaam haath mein hai (locks + writes): victim sabse chhota.
    weight: usize,
    // Detector ne ise victim chuna: jaag kar abort ho.
    doomed: Arc<AtomicBool>,
    // Isi waiter ko jagane ka condvar (key ke shard Mutex ke saath).
    wake: Arc<Condvar>,
}

/// Locks ka shard se bahar wala hissa.
#[derive(Debug)]
pub(crate) struct Locks {
    // txn id -> wo kis ke liye ruka hai.
    waits: Mutex<HashMap<u64, Waiting>>,
    // Lock wait ki seema, microseconds mein.
    wait_us: AtomicU64,
    waiting: AtomicU64,
    total_waits: AtomicU64,
    deadlocks: AtomicU64,
    timeouts: AtomicU64,
    // Sirf tests: waiters kul kitni baar jaage (thundering herd pakadne ke liye).
    #[cfg(test)]
    wakeups: AtomicU64,
}

impl Default for Locks {
    fn default() -> Self {
        Self {
            waits: Mutex::default(),
            wait_us: AtomicU64::new(DEFAULT_LOCK_WAIT.as_micros() as u64),
            waiting: AtomicU64::new(0),
            total_waits: AtomicU64::new(0),
            deadlocks: AtomicU64::new(0),
            timeouts: AtomicU64::new(0),
            #[cfg(test)]
            wakeups: AtomicU64::new(0),
        }
    }
}

impl Locks {
    pub(crate) fn set_wait(&self, wait: Duration) {
        // u64 microseconds mein na samaye to "bahut lamba" kaafi hai.
        let us = u64::try_from(wait.as_micros()).unwrap_or(u64::MAX);
        self.wait_us.store(us, Ordering::SeqCst);
    }

    pub(crate) fn stats(&self) -> LockStats {
        LockStats {
            waiting: self.waiting.load(Ordering::SeqCst),
            waits: self.total_waits.load(Ordering::SeqCst),
            deadlocks: self.deadlocks.load(Ordering::SeqCst),
            timeouts: self.timeouts.load(Ordering::SeqCst),
        }
    }

    /// `txn` ke liye `key` ka lock: free ho to turant, warna FIFO line mein. `weight` victim chunne ke liye, `deadline`
    /// request ka apna (lock wait se pehle aaye to wahi laagu). `Ok(true)` = naya mila, `Ok(false)` = pehle se mera.
    pub(crate) fn acquire(
        &self,
        shards: &Shards,
        txn: u64,
        key: &Bytes,
        weight: usize,
        deadline: Option<Instant>,
    ) -> TxnResult<bool> {
        let at = shards.index_of(key);
        // Fast path: khaali key, graph ko chhune ki zaroorat nahi.
        {
            let mut shard = shards.shard(at);
            match shard.locks.get(key) {
                None => {
                    insert(shards, &mut shard.locks, key, txn);
                    return Ok(true);
                }
                Some(entry) if entry.owner == txn => return Ok(false),
                Some(_) => {}
            }
        }
        let doomed = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Condvar::new());
        {
            // `waits` pakad kar line mein lagna + cycle dhoondhna: do waiters ek saath cycle banakar ek doosre ko
            // miss nahi kar sakte.
            let mut waits = lock(&self.waits);
            {
                let mut shard = shards.shard(at);
                match shard.locks.get_mut(key) {
                    // Beech mein chhoot gaya.
                    None => {
                        insert(shards, &mut shard.locks, key, txn);
                        return Ok(true);
                    }
                    Some(entry) => entry.queue.push_back((txn, Arc::clone(&wake))),
                }
            }
            waits.insert(
                txn,
                Waiting {
                    key: key.clone(),
                    weight,
                    doomed: Arc::clone(&doomed),
                    wake: Arc::clone(&wake),
                },
            );
            self.break_cycle(shards, &waits, txn);
        }
        self.total_waits.fetch_add(1, Ordering::SeqCst);
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let result = self.wait(shards, txn, key, &doomed, &wake, deadline);
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        // Jaagne ke baad graph se hato (mila ho ya na mila ho).
        lock(&self.waits).remove(&txn);
        result
    }

    // `start` se owner -> uska intezaar -> owner... wapas `start` par aaye to cycle: sabse chhota (barabar par sabse
    // naya) victim. Har txn ka ek hi bahar jaata edge hai, isliye naye wait se zyada se zyada ek cycle banti hai.
    fn break_cycle(&self, shards: &Shards, waits: &HashMap<u64, Waiting>, start: u64) {
        let mut cycle = vec![start];
        let mut current = start;
        loop {
            let Some(node) = waits.get(&current) else {
                return; // ye txn ruka hua nahi: chain khatam.
            };
            // Pehle se victim: cycle toot rahi hai.
            if node.doomed.load(Ordering::SeqCst) {
                return;
            }
            let shard = shards.shard(shards.index_of(&node.key));
            let Some(owner) = shard.locks.get(&node.key).map(|e| e.owner) else {
                return;
            };
            drop(shard);
            // Lock mil chuka, bas graph se hatna baaki: ye intezaar khatam hai. `start` ke liye bhi (line mein lagne aur
            // is check ke beech holder ne chhoda ho), warna naya maalik khud ko hi deadlock victim bana leta.
            if owner == current {
                return;
            }
            if owner == start {
                break;
            }
            // Cycle jisme main nahi: meri nahi.
            if cycle.contains(&owner) {
                return;
            }
            cycle.push(owner);
            current = owner;
        }
        let victim = cycle
            .iter()
            .filter_map(|id| waits.get(id).map(|w| (w.weight, u64::MAX - *id, w)))
            .min_by_key(|(weight, age, _)| (*weight, *age));
        if let Some((_, _, node)) = victim {
            node.doomed.store(true, Ordering::SeqCst);
            let at = shards.index_of(&node.key);
            // Shard lock lekar notify: victim ke "doomed dekho, phir so jao" ke beech wakeup na khoye.
            let _shard = shards.shard(at);
            node.wake.notify_one();
        }
    }

    // Line mein khade rehkar maalik banne, victim chune jaane ya waqt khatam hone ka intezaar.
    fn wait(
        &self,
        shards: &Shards,
        txn: u64,
        key: &Bytes,
        doomed: &AtomicBool,
        wake: &Condvar,
        deadline: Option<Instant>,
    ) -> TxnResult<bool> {
        let limit = Duration::from_micros(self.wait_us.load(Ordering::SeqCst));
        // `None` = itna lamba ki `Instant` mein na aaye (yaani koi seema nahi).
        let until = Instant::now().checked_add(limit);
        let mut shard = shards.shard(shards.index_of(key));
        loop {
            let now = Instant::now();
            let gave_up = if doomed.load(Ordering::SeqCst) {
                self.deadlocks.fetch_add(1, Ordering::SeqCst);
                Some(TxnError::Deadlock)
            } else if shard.locks.get(key).is_some_and(|e| e.owner == txn) {
                return Ok(true);
            } else if deadline.is_some_and(|d| now >= d) {
                Some(TxnError::DeadlineExceeded)
            } else if until.is_some_and(|u| now >= u) {
                self.timeouts.fetch_add(1, Ordering::SeqCst);
                Some(TxnError::LockTimeout)
            } else {
                None
            };
            if let Some(error) = gave_up {
                // Line se hato; isi beech lock mil gaya ho to aage de do.
                if shard.locks.get(key).is_some_and(|e| e.owner == txn) {
                    pass_on(shards, &mut shard.locks, key);
                } else if let Some(entry) = shard.locks.get_mut(key) {
                    entry.queue.retain(|(t, _)| *t != txn);
                }
                return Err(error);
            }
            // Dono deadlines mein jo pehle: utni hi neend.
            let next = [deadline, until].into_iter().flatten().min();
            shard = match next {
                Some(next) => {
                    wake.wait_timeout(shard, next.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => wake.wait(shard).unwrap_or_else(PoisonError::into_inner),
            };
            #[cfg(test)]
            self.wakeups.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// `txn` ke `keys` ke locks chhodo; har key line ke agle ko milti hai.
    pub(crate) fn release(shards: &Shards, txn: u64, keys: &HashSet<Bytes>) {
        for key in keys {
            let at = shards.index_of(key);
            let mut shard = shards.shard(at);
            if shard.locks.get(key).is_some_and(|e| e.owner == txn) {
                pass_on(shards, &mut shard.locks, key);
            }
        }
    }
}

// Free key ka naya lock. Caller shard lock pakde hai.
fn insert(shards: &Shards, locks: &mut HashMap<Bytes, LockEntry>, key: &Bytes, owner: u64) {
    shards.locked_keys.fetch_add(1, Ordering::SeqCst);
    let entry = LockEntry {
        owner,
        queue: VecDeque::new(),
    };
    locks.insert(key.clone(), entry);
}

// Maalik gaya: line ka pehla naya maalik (sirf wahi jagaaya jaata hai), line khaali ho to entry hi hatao. Caller shard
// lock pakde hai, isliye "maalik bana?" dekh kar sone wale waiter ka wakeup kho nahi sakta.
fn pass_on(shards: &Shards, locks: &mut HashMap<Bytes, LockEntry>, key: &Bytes) {
    let Some(entry) = locks.get_mut(key) else {
        return;
    };
    match entry.queue.pop_front() {
        Some((next, wake)) => {
            entry.owner = next;
            wake.notify_one();
        }
        None => {
            locks.remove(key);
            shards.locked_keys.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Race: waiter line mein laga, aur cycle detector chalne se PEHLE holder ne lock usi ko de diya. Tab "main jis key ke
    // liye ruka hoon wo meri hi hai" deadlock nahi hai.
    #[test]
    fn a_lock_granted_before_detection_is_not_a_deadlock() {
        let shards = Shards::new();
        let locks = Locks::default();
        let key = Bytes::from_static(b"k");
        let at = shards.index_of(&key);
        insert(&shards, &mut shards.shard(at).locks, &key, 7);
        let doomed = Arc::new(AtomicBool::new(false));
        let waits = HashMap::from([(
            7,
            Waiting {
                key: key.clone(),
                weight: 0,
                doomed: Arc::clone(&doomed),
                wake: Arc::new(Condvar::new()),
            },
        )]);
        locks.break_cycle(&shards, &waits, 7);
        assert!(!doomed.load(Ordering::SeqCst));
    }

    // Ek lock ke peeche N waiters: har chhootne par sirf agla jaage. Sabko jagane par ~N*N/2 wakeups hote the.
    #[test]
    fn releasing_a_lock_wakes_only_the_next_waiter() {
        const WAITERS: u64 = 16;
        let shards = Shards::new();
        let locks = Locks::default();
        locks.set_wait(Duration::from_secs(30));
        let key = Bytes::from_static(b"hot");
        let held = HashSet::from([key.clone()]);
        assert!(locks.acquire(&shards, 1, &key, 0, None).unwrap());
        std::thread::scope(|s| {
            for txn in 2..2 + WAITERS {
                let (shards, locks, key, held) = (&shards, &locks, &key, &held);
                s.spawn(move || {
                    assert!(locks.acquire(shards, txn, key, 0, None).unwrap());
                    Locks::release(shards, txn, held);
                });
            }
            let end = Instant::now() + Duration::from_secs(20);
            while locks.stats().waiting != WAITERS {
                assert!(Instant::now() < end, "{:?}", locks.stats());
                std::thread::yield_now();
            }
            Locks::release(&shards, 1, &held);
        });
        // Har waiter ek baar; kuch spurious wakeups ki chhoot.
        let wakeups = locks.wakeups.load(Ordering::SeqCst);
        assert!(wakeups <= 2 * WAITERS, "{wakeups} wakeups");
    }
}
