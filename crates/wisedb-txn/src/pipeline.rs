//! Commit pipeline ke do building blocks: key-hash se bati conflict history (`Shards`) aur "1..=upto sab ho gaya"
//! tracker (`Prefix`). Faisle aur proof: `docs/decisions/0033-commit-pipeline.md`.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{
    Condvar, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
    TryLockError,
};

use bytes::Bytes;

use crate::lock;
use crate::locks::LockEntry;
use crate::metrics::Meters;

/// Conflict table ke shards.
const SHARDS: usize = 64;

/// Itne commits tak allot ho sakte hain jo abhi durable prefix mein nahi (ring ka size).
pub(crate) const DEFAULT_WINDOW: usize = 8192;

/// Lock-free "poora ho chuka prefix": `mark(ts)` kisi bhi order mein, `upto` sirf tab aage jab beech mein chhed na ho.
///
/// Slot mein `AtomicBool` ki jagah **ts hi** rakhte hain: "slot[n % N] == n" matlab n ho gaya. Bool ko consume karke
/// saaf karna padta, aur wo saaf karna agle chakkar (n + N) ke mark se race karta.
#[derive(Debug)]
pub(crate) struct Prefix {
    // 1..=upto sab mark ho chuke.
    upto: AtomicU64,
    // Ring: index = ts % window.
    slots: Box<[AtomicU64]>,
}

impl Prefix {
    /// `start` tak pehle se poora.
    pub(crate) fn new(start: u64, window: usize) -> Self {
        Self {
            upto: AtomicU64::new(start),
            // 0 kabhi asli ts nahi (ts 1 se shuru), to khaali slot kisi se match nahi karta.
            slots: (0..window.max(1)).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    pub(crate) fn upto(&self) -> u64 {
        self.upto.load(Ordering::SeqCst)
    }

    pub(crate) fn window(&self) -> u64 {
        self.slots.len() as u64
    }

    // `ts` ka ring slot.
    fn slot(&self, ts: u64) -> &AtomicU64 {
        &self.slots[(ts % self.window()) as usize]
    }

    /// Seedha `to` tak poora maano (poora data badla, Day 68). Shart: koi commit in-flight nahi. Peeche kabhi nahi jaata,
    /// isliye ring mein bachi purani ts aage kisi se match nahi karti.
    pub(crate) fn jump(&self, to: u64) {
        self.upto.fetch_max(to, Ordering::SeqCst);
    }

    /// `ts` poora hua. Shart: `ts <= upto + window` (allot karte waqt pakki hoti hai).
    pub(crate) fn mark(&self, ts: u64) {
        // SeqCst zaroori: do threads ts n aur n+1 mark karein to kam se kam ek ko dono dikhein, warna n+1 atak jaata.
        self.slot(ts).store(ts, Ordering::SeqCst);
        loop {
            let current = self.upto();
            let next = current + 1;
            if self.slot(next).load(Ordering::SeqCst) != next {
                break;
            }
            // Fail = kisi aur ne aage badha diya: naye `upto` se dobara dekho.
            let _ = self
                .upto
                .compare_exchange(current, next, Ordering::SeqCst, Ordering::SeqCst);
        }
    }
}

// `Acks` ki lines. Do intezaar karne wale ek line mein tabhi jab unke ts mein itna farq ho.
const LINES: usize = 64;

// Ek line: jin commits ka `ts % LINES` yahi hai wo yahan sote hain.
#[derive(Debug, Default)]
struct Line {
    // Kitne so rahe hain (ya sone ja rahe hain). Jagane wala pehle ise dekhta hai: 0 ho to lock bhi nahi leta.
    sleepers: AtomicUsize,
    gate: Mutex<()>,
    bell: Condvar,
}

/// "Prefix mere ts tak pahunch gaya" ki ghanti, har ts ki apni line (decision 0061).
///
/// Ek hi condvar par `notify_all` se har commit saare intezaar karne walon ko jagata tha (64 threads par 63 bekaar jaagna);
/// yahan prefix ke aage badhne par sirf unhi ts ki lines jaagti hain jo abhi poore hue.
///
/// Signal kyun nahi khota: sone wala pehle `sleepers` badhata hai, **phir** shart dobara dekhta hai; jagane wala pehle
/// haalat badalta hai, **phir** `sleepers` padhta hai (sab `SeqCst`). Isliye ya to sone wale ko nayi haalat dikhti hai, ya
/// jagane wale ko sone wala. Aur `gate` lock shart dekhne se `wait` tak pakda rehta hai, to ghanti beech mein nahi bajti.
#[derive(Debug)]
pub(crate) struct Acks(Box<[Line]>);

impl Acks {
    pub(crate) fn new() -> Self {
        Self((0..LINES).map(|_| Line::default()).collect())
    }

    /// Ek ghanti tak so jao, jab tak `done()` pehle se sach na ho. Jaagne ka matlab shart poori hona nahi: dobara dekho.
    pub(crate) fn sleep_unless(&self, ts: u64, done: impl FnOnce() -> bool) {
        let line = &self.0[ts as usize % LINES];
        line.sleepers.fetch_add(1, Ordering::SeqCst);
        let gate = lock(&line.gate);
        if !done() {
            drop(line.bell.wait(gate).unwrap_or_else(PoisonError::into_inner));
        }
        line.sleepers.fetch_sub(1, Ordering::SeqCst);
    }

    /// Prefix `before` se `after` tak badha: un ts ke intezaar karne walon ko jagao. Caller prefix badhane ke BAAD bulaye.
    pub(crate) fn wake(&self, before: u64, after: u64) {
        // LINES se lambi chhalaang mein har line ek hi baar.
        for ts in (before + 1..=after).take(LINES) {
            self.ring(&self.0[ts as usize % LINES]);
        }
    }

    /// Sabko jagao (poison, ya naya fsync-baaki commit).
    pub(crate) fn wake_all(&self) {
        self.0.iter().for_each(|line| self.ring(line));
    }

    fn ring(&self, line: &Line) {
        if line.sleepers.load(Ordering::SeqCst) != 0 {
            // Lock: sone wala "shart dekhi" aur "wait" ke beech ho to uska `wait` shuru hone do.
            drop(lock(&line.gate));
            line.bell.notify_all();
        }
    }
}

/// Ek shard: in keys ka aakhri commit ts, aur ts order mein log (pruning ke liye).
#[derive(Debug, Default)]
pub(crate) struct Shard {
    recent: HashMap<Bytes, u64>,
    log: VecDeque<(u64, Vec<Bytes>)>,
    // Day 42: is shard ki keys par row locks (key -> maalik + line).
    pub(crate) locks: HashMap<Bytes, LockEntry>,
}

impl Shard {
    // `horizon` tak ke commits ab kisi ke conflict check mein nahi aa sakte: bhool jao.
    fn prune(&mut self, horizon: u64) {
        while self.log.front().is_some_and(|(ts, _)| *ts <= horizon) {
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

/// Ek commit ki keys, shard ke hisaab se: shard index badhte order mein (lock ka order yahi hai).
pub(crate) type Plan = Vec<(usize, Vec<Bytes>)>;

/// Lock kiye hue shards, `Plan` ke hi order mein.
pub(crate) struct Locked<'a>(Vec<MutexGuard<'a, Shard>>);

impl Locked<'_> {
    /// Meri pehli key jiska row lock kisi aur (`txn` nahi) ke paas hai.
    pub(crate) fn locked_by_other(&self, plan: &Plan, txn: u64) -> Option<Bytes> {
        self.0.iter().zip(plan).find_map(|(shard, (_, keys))| {
            // Kisi ne lock liya hi nahi to ek `is_empty` ka kharcha.
            if shard.locks.is_empty() {
                return None;
            }
            keys.iter()
                .find(|key| shard.locks.get(*key).is_some_and(|e| e.owner != txn))
                .cloned()
        })
    }

    /// Meri pehli key jise `read_ts` ke baad kisi aur ne commit kiya (`skip` wali keys jaanchi nahi jaati, par `record`
    /// hoti hain, taaki doosre unhe dekhein). Saath mein purani history saaf.
    pub(crate) fn conflicts(
        &mut self,
        plan: &Plan,
        read_ts: u64,
        horizon: u64,
        skip: &HashSet<Bytes>,
        pinned: &HashMap<Bytes, u64>,
    ) -> Option<Bytes> {
        self.0.iter_mut().zip(plan).find_map(|(shard, (_, keys))| {
            shard.prune(horizon);
            keys.iter()
                .find(|key| {
                    // Locked key lock ke waqt dobara padhi gayi: uska snapshot wahi ts hai, `read_ts` nahi.
                    let seen = pinned.get(*key).copied().unwrap_or(read_ts);
                    !skip.contains(*key) && shard.recent.get(*key).is_some_and(|&ts| ts > seen)
                })
                .cloned()
        })
    }

    /// Commit `ts` ki keys history mein daalo. Caller ne `ts` isi lock ke andar liya, to har shard ka log ts order mein hai.
    pub(crate) fn record(&mut self, plan: &Plan, ts: u64) {
        for (shard, (_, keys)) in self.0.iter_mut().zip(plan) {
            for key in keys {
                shard.recent.insert(key.clone(), ts);
            }
            shard.log.push_back((ts, keys.clone()));
        }
    }
}

/// Conflict history ke saare shards.
#[derive(Debug)]
pub(crate) struct Shards {
    shards: Box<[Mutex<Shard>]>,
    // Key -> shard ka hash.
    hasher: RandomState,
    // Abhi kitni keys locked hain (saare shards). Optimistic raasta 64 mutex lene ke bajaye ise padhta hai.
    pub(crate) locked_keys: AtomicUsize,
    // Round-robin: jin shards par naye commit nahi aate unki history bhi dheere-dheere saaf ho.
    next_prune: AtomicUsize,
}

impl Shards {
    pub(crate) fn new() -> Self {
        Self {
            shards: (0..SHARDS).map(|_| Mutex::default()).collect(),
            hasher: RandomState::new(),
            locked_keys: AtomicUsize::new(0),
            next_prune: AtomicUsize::new(0),
        }
    }

    /// `key` kis shard mein.
    pub(crate) fn index_of(&self, key: &Bytes) -> usize {
        (self.hasher.hash_one(key) % SHARDS as u64) as usize
    }

    /// Ek shard lock karo (row lock ke kaam ke liye; contention metric commit ka hi rehta hai).
    pub(crate) fn shard(&self, index: usize) -> MutexGuard<'_, Shard> {
        lock(&self.shards[index])
    }

    /// Kisi shard mein koi row lock hai?
    pub(crate) fn any_locked(&self) -> bool {
        self.locked_keys.load(Ordering::SeqCst) != 0
    }

    /// `key` ka aakhri commit ts, agar history mein hai.
    pub(crate) fn last_commit(&self, key: &Bytes) -> Option<u64> {
        self.shard(self.index_of(key)).recent.get(key).copied()
    }

    /// Keys ko shards mein baanto (shard index ke order mein).
    pub(crate) fn plan<'a>(&self, keys: impl Iterator<Item = &'a Bytes>) -> Plan {
        let mut by_shard: BTreeMap<usize, Vec<Bytes>> = BTreeMap::new();
        for key in keys {
            let shard = self.index_of(key);
            by_shard.entry(shard).or_default().push(key.clone());
        }
        // BTreeMap se nikla order = shard index badhta hua.
        by_shard.into_iter().collect()
    }

    /// `plan` ke shards lock karo, hamesha chhote index se bade ki taraf: do commits ek doosre ka ulta order nahi lete,
    /// isliye deadlock nahi.
    pub(crate) fn lock<'a>(&'a self, plan: &Plan, meters: &Meters) -> Locked<'a> {
        Locked(
            plan.iter()
                .map(|(i, _)| {
                    let mutex = &self.shards[*i];
                    let (guard, contended) = match mutex.try_lock() {
                        Ok(guard) => (guard, false),
                        Err(TryLockError::Poisoned(p)) => (p.into_inner(), false),
                        // Koi aur is shard par hai: ginti karo aur ruko.
                        Err(TryLockError::WouldBlock) => (lock(mutex), true),
                    };
                    meters.shard_lock(contended);
                    guard
                })
                .collect(),
        )
    }

    /// Ek shard (baari-baari) saaf karo, agar khaali ho; intezaar nahi.
    pub(crate) fn prune_one(&self, horizon: u64) {
        let i = self.next_prune.fetch_add(1, Ordering::Relaxed) % SHARDS;
        if let Ok(mut shard) = self.shards[i].try_lock() {
            shard.prune(horizon);
        }
    }

    /// Sab saaf karo aur bachi keys gino.
    pub(crate) fn prune_all(&self, horizon: u64) -> usize {
        self.shards
            .iter()
            .map(|mutex| {
                let mut shard = lock(mutex);
                shard.prune(horizon);
                shard.recent.len()
            })
            .sum()
    }
}

/// Commit ka kisi guard key se rishta (decision 0042). Kram maayne rakhta hai: bada mode chhote ko dhak leta hai.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GuardMode {
    /// Is par nirbhar hoon (writer -> schema). Shared wale aapas mein kabhi nahi takraate.
    Shared,
    /// Ise badal raha hoon: purane snapshot wale nirbhar commit conflict paayen.
    Update,
    /// `Update`, aur mere snapshot ke baad koi nirbhar commit hua ho to main hi conflict paaun (backfill / drop).
    Exclusive,
}

/// Ek txn ke maange guards.
pub(crate) type Wanted = BTreeMap<Bytes, GuardMode>;

/// Ek guard key ki history.
#[derive(Debug, Default)]
pub(crate) struct Guard {
    // Aakhri `Update` / `Exclusive` commit ka ts.
    changed: u64,
    // Aakhri `Shared` commit ka ts. Atomic: shared wale sirf read lock lekar likhte hain.
    used: AtomicU64,
}

/// Guard key -> history.
pub(crate) type GuardMap = HashMap<Bytes, Guard>;

/// Commit ke dauran pakda guard lock (check se record tak, taaki beech mein koi DDL na ghuse).
pub(crate) enum Held<'a> {
    /// Koi guard nahi maanga: koi lock bhi nahi.
    Free,
    /// Sirf `Shared`: kai writers ek saath.
    Read(RwLockReadGuard<'a, GuardMap>),
    /// Schema badalne wala: akela.
    Write(RwLockWriteGuard<'a, GuardMap>),
}

/// Saare guards. Lock ka order: pehle ye, phir conflict shards.
#[derive(Debug, Default)]
pub(crate) struct Guards(RwLock<GuardMap>);

impl Guards {
    /// `wanted` ke hisaab se lock lo.
    pub(crate) fn lock(&self, wanted: &Wanted) -> Held<'_> {
        // aam raw KV write: guard hi nahi
        if wanted.is_empty() {
            return Held::Free;
        }
        // schema badalne wala hai to poora write lock
        if wanted.values().any(|&mode| mode > GuardMode::Shared) {
            return Held::Write(self.0.write().unwrap_or_else(PoisonError::into_inner));
        }
        loop {
            let map = self.0.read().unwrap_or_else(PoisonError::into_inner);
            // saari entries maujood: read lock kaafi hai
            if wanted.keys().all(|key| map.contains_key(key)) {
                return Held::Read(map);
            }
            // pehli baar: entry banao, phir dobara read lock (beech mein prune ho sakta hai, isliye loop)
            drop(map);
            let mut map = self.0.write().unwrap_or_else(PoisonError::into_inner);
            for key in wanted.keys() {
                map.entry(key.clone()).or_default();
            }
        }
    }
}

impl Held<'_> {
    /// Pehli guard key jiski wajah se `read_ts` wala commit nahi ho sakta.
    pub(crate) fn conflict(&self, wanted: &Wanted, read_ts: u64) -> Option<Bytes> {
        let map: &GuardMap = match self {
            Held::Free => return None,
            Held::Read(map) => map,
            Held::Write(map) => map,
        };
        wanted
            .iter()
            .find(|(key, &mode)| {
                map.get(*key).is_some_and(|guard| {
                    // mere snapshot ke baad schema badla
                    guard.changed > read_ts
                        // ya main backfill kar raha tha aur koi writer commit ho gaya
                        || (mode == GuardMode::Exclusive
                            && guard.used.load(Ordering::SeqCst) > read_ts)
                })
            })
            .map(|(key, _)| key.clone())
    }

    /// Commit `ts` ko guards par darj karo. `horizon` se purani entries (kisi ke kaam ki nahi) schema badlav par saaf.
    pub(crate) fn record(&mut self, wanted: &Wanted, ts: u64, horizon: u64) {
        match self {
            Held::Free => {}
            // sirf shared: `fetch_max` kyunki kai writers ek saath likhte hain
            Held::Read(map) => {
                for key in wanted.keys() {
                    if let Some(guard) = map.get(key) {
                        guard.used.fetch_max(ts, Ordering::SeqCst);
                    }
                }
            }
            Held::Write(map) => {
                // har chalta txn `horizon` ke baad ka hai, to usse purani history kabhi conflict nahi degi
                map.retain(|_, g| g.changed > horizon || g.used.load(Ordering::SeqCst) > horizon);
                for (key, &mode) in wanted {
                    let guard = map.entry(key.clone()).or_default();
                    if mode == GuardMode::Shared {
                        guard.used.fetch_max(ts, Ordering::SeqCst);
                    } else {
                        guard.changed = ts;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ulte order mein mark: `upto` chhed par rukta hai, chhed bharte hi aakhir tak, aur ring ke kai chakkar baad bhi.
    #[test]
    fn prefix_waits_for_the_hole_and_survives_wraparound() {
        let p = Prefix::new(0, 4);
        for round in 0..5u64 {
            let base = round * 4;
            for ts in [base + 4, base + 2, base + 3] {
                p.mark(ts);
                assert_eq!(p.upto(), base, "ts {ts} ne chhed paar kar liya");
            }
            p.mark(base + 1);
            assert_eq!(p.upto(), base + 4);
        }
    }

    // `wake(before, after)` theek `before + 1 ..= after` ko jagata hai: dono sire shaamil, uske bahar wala sota rahe.
    #[test]
    fn wake_rings_exactly_the_filled_range() {
        use std::sync::{mpsc, Arc};
        use std::time::Duration;
        let acks = Arc::new(Acks::new());
        let upto = Arc::new(AtomicU64::new(4));
        let (woke, up) = mpsc::channel();
        for ts in [5u64, 6, 7, 8] {
            let (acks, upto, woke) = (Arc::clone(&acks), Arc::clone(&upto), woke.clone());
            std::thread::spawn(move || {
                acks.sleep_unless(ts, || upto.load(Ordering::SeqCst) >= ts);
                woke.send(ts).unwrap();
            });
        }
        // Chaaron line mein aa jaayein.
        let end = std::time::Instant::now() + Duration::from_secs(30);
        let asleep = |ts: usize| acks.0[ts].sleepers.load(Ordering::SeqCst) == 1;
        while !(5..=8).all(asleep) {
            assert!(std::time::Instant::now() < end);
            std::thread::yield_now();
        }
        upto.store(7, Ordering::SeqCst);
        acks.wake(4, 7);
        let mut got: Vec<u64> = (0..3)
            .map(|_| up.recv_timeout(Duration::from_secs(30)).unwrap())
            .collect();
        got.sort_unstable();
        assert_eq!(got, [5, 6, 7]);
        assert_eq!(acks.0[8].sleepers.load(Ordering::SeqCst), 1);
        upto.store(8, Ordering::SeqCst);
        acks.wake_all();
        assert_eq!(up.recv_timeout(Duration::from_secs(30)).unwrap(), 8);
    }

    // Plan ke shards badhte order mein (lock order) aur har key ek hi baar.
    #[test]
    fn plan_is_sorted_by_shard() {
        let shards = Shards::new();
        let keys: Vec<Bytes> = (0..500u32)
            .map(|i| Bytes::from(i.to_be_bytes().to_vec()))
            .collect();
        let plan = shards.plan(keys.iter());
        assert!(plan.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(plan.iter().map(|(_, k)| k.len()).sum::<usize>(), 500);
        assert!(plan.len() > 1);
    }
}
