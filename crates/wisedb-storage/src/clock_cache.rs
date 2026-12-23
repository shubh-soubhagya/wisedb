//! Clock-sweep block cache (Day 45), HyperClock jaisa: hit par koi lock nahi, sirf atomic operations.
//!
//! # Layout
//! Tay size ki slot table (open addressing). Har key apne "home" slot se shuru hone wale [`WINDOW`] slots mein hi
//! reh sakti hai, isliye lookup ko bas utne slots dekhne hote hain aur delete ke liye tombstone nahi chahiye.
//!
//! # Slot ka `meta` (ek `AtomicU64`)
//! ```text
//! bits 0..2 : state  (EMPTY, BUSY = kisi ek thread ka akela kabza, VISIBLE = padha ja sakta hai)
//! bits 2..4 : usage  (clock ke "mauke", 0..=3)
//! bits 8..  : refs   (kitne readers abhi slot ke andar dekh rahe hain)
//! ```
//!
//! # Niyam (memory safety isi par tiki hai)
//! 1. Slot ka data padhne wala pehle CAS se `refs + 1` karta hai, aur ye CAS sirf VISIBLE state par safal hota hai.
//! 2. Data likhne/hatane wala pehle CAS se state BUSY karta hai, aur `refs == 0` hone par hi data chhoota hai.
//!    BUSY hote hi naye refs band, aur refs sirf `Arc` clone jitni der ke hote hain, isliye intezaar chhota hai.
//!
//! # Capacity
//! Insert pehle `bytes` mein jagah **reserve** karta hai (CAS, capacity se upar kabhi nahi), phir slot bharta hai.
//! Isliye `size_bytes()` capacity se upar sirf tab ho sakta hai jab `set_capacity` abhi chal raha ho (extra <= us
//! waqt chal rahe inserts ke blocks). Readers ke haath mein pakde `Arc` is ginti mein nahi (LRU mein bhi nahi the).

use std::sync::atomic::{AtomicU64 as StatU64, AtomicUsize as StripeId, Ordering};
use std::sync::Arc;

use self::sync::{fence, yield_now, AtomicU64, AtomicUsize, UnsafeCell};

// Normal build mein std; loom test mein loom ke types, taaki har interleaving jaanchi ja sake.
#[cfg(not(all(test, loom)))]
mod sync {
    pub(super) use std::sync::atomic::{fence, AtomicU64, AtomicUsize};
    pub(super) use std::thread::yield_now;

    // std ke `UnsafeCell` par loom jaisa `with` / `with_mut` API.
    pub(super) struct UnsafeCell<T>(std::cell::UnsafeCell<T>);

    impl<T> UnsafeCell<T> {
        pub(super) fn new(value: T) -> Self {
            Self(std::cell::UnsafeCell::new(value))
        }

        // Shared padhne ke liye pointer.
        pub(super) fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
            f(self.0.get())
        }

        // Akele likhne ke liye pointer.
        pub(super) fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
            f(self.0.get())
        }
    }
}

#[cfg(all(test, loom))]
mod sync {
    pub(super) use loom::cell::UnsafeCell;
    pub(super) use loom::sync::atomic::{fence, AtomicU64, AtomicUsize};
    pub(super) use loom::thread::yield_now;
}

/// Ek key apne home slot se itne slots ke andar hi rehti hai.
const WINDOW: usize = 16;
/// Table size ke liye maana hua block size (asli ~4 KiB ka aadha, yaani table aadhi hi bharti hai).
const BYTES_PER_SLOT: usize = 2048;
/// Sabse chhoti slot table.
const MIN_SLOTS: usize = 64;
/// Sabse badi slot table (2 GiB cache tak poora size; usse upar entries ki ginti yahin rukti hai).
const MAX_SLOTS: usize = 1 << 20;
/// Hit/miss counters ke hisse: har thread apne hisse par likhta hai, ek hi cache line par jhagda nahi.
const STRIPES: usize = 16;

// meta ke bits.
const STATE_MASK: u64 = 0b11;
const EMPTY: u64 = 0;
const BUSY: u64 = 1;
const VISIBLE: u64 = 2;
const USAGE_ONE: u64 = 1 << 2;
const USAGE_MASK: u64 = 0b11 << 2;
const REF_ONE: u64 = 1 << 8;

// (table id, block index).
type BlockKey = (u64, usize);
// Slot mein rakha saamaan: poori key (tag sirf ishara hai) aur data.
type Entry = Option<(BlockKey, Arc<Vec<u8>>)>;

// Table ka ek khana.
struct Slot {
    // state + usage + refs.
    meta: AtomicU64,
    // Key ka hash (0 = khaali): slot pin kiye bina sasta pehla filter.
    tag: AtomicU64,
    // Key aur data; sirf upar ke do niyamon ke saath chhuo.
    entry: UnsafeCell<Entry>,
}

// SAFETY: `entry` ko sirf module ke upar likhe do niyamon se chhua jaata hai: padhna sirf `refs` pakad kar
// (VISIBLE state mein liya hua), likhna sirf BUSY state + `refs == 0` mein. Dono `meta` ke Acquire/Release se
// ordered hain. Andar ka data (`Arc<Vec<u8>>`) khud `Send + Sync` hai.
unsafe impl Sync for Slot {}

// Cache line jitna alag, taaki do stripes ek line na baantein.
#[repr(align(64))]
#[derive(Default)]
struct Stripe {
    hits: StatU64,
    misses: StatU64,
}

// Is thread ka stripe number (pehli baar par baari-baari se milta hai).
fn stripe() -> usize {
    static NEXT: StripeId = StripeId::new(0);
    thread_local! {
        static MINE: usize = NEXT.fetch_add(1, Ordering::Relaxed) % STRIPES;
    }
    MINE.with(|s| *s)
}

/// Clock-sweep block cache. `Arc` mein rakh kar saari SSTables ke beech baanto.
pub struct BlockCache {
    // Length 2 ki power.
    slots: Box<[Slot]>,
    // Abhi ki byte seema (memory dabav mein badalti hai).
    capacity: AtomicUsize,
    // Reserve/bhare hue data bytes.
    bytes: AtomicUsize,
    // Clock hand: agla slot jise eviction dekhega.
    hand: AtomicUsize,
    // Hit/miss, stripes mein.
    stats: [Stripe; STRIPES],
    // Ye counters miss/eviction raaste par hi badhte hain, stripe ki zaroorat nahi.
    evictions: StatU64,
    retries: StatU64,
}

impl std::fmt::Debug for BlockCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlockCache")
            .field("hits", &self.hits())
            .field("misses", &self.misses())
            .finish_non_exhaustive()
    }
}

// Key ka hash (multiplicative); upar ke bits home slot, poora number (odd, kabhi 0 nahi) tag.
fn hash(key: BlockKey) -> u64 {
    key.0
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(key.1 as u64)
        .wrapping_mul(0xD6E8_FEB8_6659_FD93)
        | 1
}

impl BlockCache {
    /// `capacity_bytes` ka cache. Slot table ka size isi se tay hota hai aur baad mein nahi badalta: `set_capacity`
    /// se capacity bahut badhane par entries ki ginti table ke size tak hi rahegi.
    pub fn new(capacity_bytes: usize) -> Self {
        let slots = (capacity_bytes / BYTES_PER_SLOT)
            .clamp(MIN_SLOTS, MAX_SLOTS)
            .next_power_of_two();
        Self::with_slots(capacity_bytes, slots)
    }

    // `slots` 2 ki power ho (tests chhoti table banate hain).
    fn with_slots(capacity_bytes: usize, slots: usize) -> Self {
        Self {
            slots: (0..slots)
                .map(|_| Slot {
                    meta: AtomicU64::new(EMPTY),
                    tag: AtomicU64::new(0),
                    entry: UnsafeCell::new(None),
                })
                .collect(),
            capacity: AtomicUsize::new(capacity_bytes),
            bytes: AtomicUsize::new(0),
            hand: AtomicUsize::new(0),
            stats: Default::default(),
            evictions: StatU64::new(0),
            retries: StatU64::new(0),
        }
    }

    // Hash ki window ke slots.
    fn window(&self, h: u64) -> impl Iterator<Item = &Slot> {
        let mask = self.slots.len() - 1;
        let home = (h >> 32) as usize;
        (0..WINDOW.min(self.slots.len())).map(move |i| &self.slots[home.wrapping_add(i) & mask])
    }

    // VISIBLE slot par ek ref lo aur usage ek badhao. `false` = slot padhne layak nahi.
    fn pin(slot: &Slot) -> bool {
        let mut meta = slot.meta.load(Ordering::Relaxed);
        loop {
            if meta & STATE_MASK != VISIBLE {
                return false;
            }
            let mut new = meta + REF_ONE;
            // Usage 3 par ruk jaata hai.
            if meta & USAGE_MASK != USAGE_MASK {
                new += USAGE_ONE;
            }
            // Acquire: likhne wale ke Release store ke baad ka data dikhe.
            match slot
                .meta
                .compare_exchange_weak(meta, new, Ordering::Acquire, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(now) => meta = now,
            }
        }
    }

    // Ref wapas. Release: humari padhai, agle likhne wale se pehle ho chuki maani jaaye.
    fn unpin(slot: &Slot) {
        slot.meta.fetch_sub(REF_ONE, Ordering::Release);
    }

    // Slot mein `key` ho to uska data.
    fn read(slot: &Slot, key: BlockKey) -> Option<Arc<Vec<u8>>> {
        if !Self::pin(slot) {
            return None;
        }
        let found = slot.entry.with(|p| {
            // SAFETY: humne VISIBLE slot par ref pakda hai, to `unpin` tak koi `entry` ko nahi likhega
            // (likhne wala `refs == 0` ka intezaar karta hai).
            let entry = unsafe { &*p };
            entry
                .as_ref()
                .filter(|(k, _)| *k == key)
                .map(|(_, data)| Arc::clone(data))
        });
        Self::unpin(slot);
        found
    }

    /// Block `(table, index)` agar cache mein ho. Koi lock nahi.
    pub fn get(&self, table: u64, index: usize) -> Option<Arc<Vec<u8>>> {
        let key = (table, index);
        let h = hash(key);
        let found = self
            .window(h)
            // Tag na mile to slot ko chhedo mat (purana tag dikhe to bas ek miss).
            .filter(|s| s.tag.load(Ordering::Relaxed) == h)
            .find_map(|s| Self::read(s, key));
        let stats = &self.stats[stripe()];
        match found {
            Some(_) => stats.hits.fetch_add(1, Ordering::Relaxed),
            None => stats.misses.fetch_add(1, Ordering::Relaxed),
        };
        found
    }

    // BUSY slot (humara kabza) khaali karo: refs khatam hone do, data nikaalo, EMPTY kar do.
    fn clear(&self, slot: &Slot) {
        // BUSY hai isliye naye refs nahi aayenge; purane bas clone karke chhod rahe hain.
        while slot.meta.load(Ordering::Acquire) >= REF_ONE {
            yield_now();
        }
        slot.tag.store(0, Ordering::Relaxed);
        let old = slot.entry.with_mut(|p| {
            // SAFETY: state BUSY humne CAS se ki hai aur refs 0 dekh chuke: is waqt `entry` sirf humari hai.
            unsafe { (*p).take() }
        });
        // Release: agla claim karne wala humara likha dekhe.
        slot.meta.store(EMPTY, Ordering::Release);
        if let Some((_, data)) = old {
            self.bytes.fetch_sub(data.len(), Ordering::SeqCst);
        }
    }

    // Slot ko `meta` se BUSY karne ki koshish (refs jaise hain waise rehte hain).
    fn try_busy(slot: &Slot, meta: u64) -> bool {
        slot.meta
            .compare_exchange(
                meta,
                (meta & !STATE_MASK) | BUSY,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_ok()
    }

    // Zabardasti kabza (shrink / replace): VISIBLE rahte tak CAS dohraao. Ek hi koshish kaafi nahi: garam slot par
    // readers `meta` badalte rehte hain aur CAS haarta rehta.
    fn seize(slot: &Slot) -> bool {
        let mut meta = slot.meta.load(Ordering::Relaxed);
        while meta & STATE_MASK == VISIBLE {
            if Self::try_busy(slot, meta) {
                return true;
            }
            meta = slot.meta.load(Ordering::Relaxed);
        }
        false
    }

    // Clock ka ek kadam `slot` par. `true` = entry nikaal kar slot khaali kiya.
    // `force`: usage aur refs ki parwah nahi (capacity ghatate waqt).
    fn sweep_slot(&self, slot: &Slot, force: bool) -> bool {
        let meta = slot.meta.load(Ordering::Relaxed);
        if meta & STATE_MASK != VISIBLE {
            return false;
        }
        if !force {
            // Koi padh raha hai: abhi mat chhedo.
            if meta >= REF_ONE {
                return false;
            }
            // Ek mauka kam karo aur aage badho. CAS haare to koi baat nahi (kisi ne abhi chhua).
            if meta & USAGE_MASK != 0 {
                let _ = slot.meta.compare_exchange(
                    meta,
                    meta - USAGE_ONE,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                );
                return false;
            }
        }
        let won = if force {
            Self::seize(slot)
        } else {
            Self::try_busy(slot, meta)
        };
        if !won {
            return false;
        }
        self.clear(slot);
        self.evictions.fetch_add(1, Ordering::Relaxed);
        true
    }

    // Clock hand aage badhate hue ek entry nikaalo. `false` = ek poori koshish mein kuch na mila.
    fn evict_one(&self, force: bool) -> bool {
        // Normal: usage 3 ko 0 hone mein 3 chakkar, ek evict ke liye. Force: ek chakkar kaafi.
        let steps = if force { 1 } else { 4 } * self.slots.len();
        (0..steps).any(|_| {
            let at = self.hand.fetch_add(1, Ordering::Relaxed) & (self.slots.len() - 1);
            self.sweep_slot(&self.slots[at], force)
        })
    }

    // Bytes capacity ke andar laao. Pehle clock ke hisaab se, na mile to zabardasti.
    fn trim(&self) {
        while self.bytes.load(Ordering::SeqCst) > self.capacity.load(Ordering::SeqCst) {
            // Kuch bhi VISIBLE nahi: baaki bytes chalte inserts ke reservation hain, wo khud trim karenge.
            if !self.evict_one(false) && !self.evict_one(true) {
                break;
            }
        }
    }

    // `len` bytes reserve karo, capacity se upar gaye bina. `false` = jagah nahi ban paayi.
    fn reserve(&self, len: usize) -> bool {
        let mut used = self.bytes.load(Ordering::SeqCst);
        loop {
            let capacity = self.capacity.load(Ordering::SeqCst);
            if len > capacity {
                return false;
            }
            if used.saturating_add(len) <= capacity {
                match self.bytes.compare_exchange(
                    used,
                    used + len,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => return true,
                    // Kisi aur ne bytes badle: dobara.
                    Err(now) => {
                        self.retries.fetch_add(1, Ordering::Relaxed);
                        used = now;
                    }
                }
            } else {
                // Sab pinned/garam: cache optional hai, insert chhod do.
                if !self.evict_one(false) {
                    return false;
                }
                used = self.bytes.load(Ordering::SeqCst);
            }
        }
    }

    // `key` ki purani copy ho to hatao (replace; eviction mein nahi ginta).
    fn remove(&self, h: u64, key: BlockKey) {
        for slot in self.window(h) {
            if slot.tag.load(Ordering::Relaxed) != h || Self::read(slot, key).is_none() {
                continue;
            }
            if Self::seize(slot) {
                // Beech mein slot badal gaya ho tab bhi theek: ek entry nikalna cache ke liye hamesha jaayaz hai.
                self.clear(slot);
            }
        }
    }

    // Window mein khaali slot CAS se apna (BUSY) karo.
    fn claim_empty(&self, h: u64) -> Option<&Slot> {
        self.window(h).find(|slot| {
            if slot.meta.load(Ordering::Relaxed) != EMPTY {
                return false;
            }
            let won = slot
                .meta
                .compare_exchange(EMPTY, BUSY, Ordering::Acquire, Ordering::Relaxed)
                .is_ok();
            if !won {
                self.retries.fetch_add(1, Ordering::Relaxed);
            }
            won
        })
    }

    // Window bhari ho: usi ke andar clock chalao, phir khaali hua slot lo.
    fn claim(&self, h: u64) -> Option<&Slot> {
        // 3 usage mauke + 1 evict wala chakkar.
        for _ in 0..4 {
            if let Some(slot) = self.claim_empty(h) {
                return Some(slot);
            }
            // Pehla evict hote hi ruk jaao.
            self.window(h).any(|s| self.sweep_slot(s, false));
        }
        self.claim_empty(h)
    }

    /// Block cache mein rakho (zaroorat par purane nikaal kar). Jagah na ban paaye to chupchaap chhod deta hai.
    pub fn insert(&self, table: u64, index: usize, data: Arc<Vec<u8>>) {
        let key = (table, index);
        let h = hash(key);
        let len = data.len();
        // Capacity se bada block: kuch mat nikaalo, kuch mat rakho.
        if len > self.capacity.load(Ordering::SeqCst) {
            return;
        }
        // Do threads ek saath miss karein to kabhi do copy ban sakti hain: dono ka data same, ek baad mein nikal
        // jaayegi.
        self.remove(h, key);
        if !self.reserve(len) {
            self.retries.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Some(slot) = self.claim(h) else {
            // Slot nahi mila: reservation wapas.
            self.bytes.fetch_sub(len, Ordering::SeqCst);
            self.retries.fetch_add(1, Ordering::Relaxed);
            return;
        };
        slot.entry.with_mut(|p| {
            // SAFETY: `claim` ne slot ko EMPTY se BUSY kiya, yaani sirf humare paas hai aur refs 0 hain.
            unsafe { *p = Some((key, data)) }
        });
        slot.tag.store(h, Ordering::Relaxed);
        // Publish. Usage 1: nayi entry ko ek mauka. Release: readers ko poora entry dikhe.
        slot.meta.store(VISIBLE | USAGE_ONE, Ordering::Release);
        // `set_capacity` se race: ya to hum yahan nayi capacity dekhte hain, ya wo humare bytes aur slot dekhta hai.
        fence(Ordering::SeqCst);
        self.trim();
    }

    /// Capacity badlo (bytes). Ghatane par extra entries turant nikalti hain; 0 = kuch cache nahi.
    pub fn set_capacity(&self, capacity_bytes: usize) {
        self.capacity.store(capacity_bytes, Ordering::SeqCst);
        // `insert` wale fence ka jodidar.
        fence(Ordering::SeqCst);
        self.trim();
    }

    /// Abhi ki capacity (bytes).
    pub fn capacity(&self) -> usize {
        self.capacity.load(Ordering::SeqCst)
    }

    /// Cache hits ki ginti.
    pub fn hits(&self) -> u64 {
        self.stats
            .iter()
            .map(|s| s.hits.load(Ordering::Relaxed))
            .sum()
    }

    /// Cache misses ki ginti.
    pub fn misses(&self) -> u64 {
        self.stats
            .iter()
            .map(|s| s.misses.load(Ordering::Relaxed))
            .sum()
    }

    /// Capacity ya jagah ki wajah se nikli entries ki ginti.
    pub fn evictions(&self) -> u64 {
        self.evictions.load(Ordering::Relaxed)
    }

    /// Insert mein jhagde: haare hue CAS aur chhode gaye inserts.
    pub fn insert_retries(&self) -> u64 {
        self.retries.load(Ordering::Relaxed)
    }

    /// Abhi cache mein kul kitne data bytes hain (chalte inserts ke reservation samet).
    pub fn size_bytes(&self) -> usize {
        self.bytes.load(Ordering::SeqCst)
    }
}

// Clock ke andar ki baatein (table, pin) aur model test.
#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    // `n` bytes ka block, har byte `fill`.
    fn block(n: usize, fill: u8) -> Arc<Vec<u8>> {
        Arc::new(vec![fill; n])
    }

    // Baar-baar padha gaya block eviction mein bacha rahe (clock ke usage mauke). Teeno blocks ko baari-baari garam
    // karte hain: hash se slot kahin bhi pade, kisi ek case mein garam block clock hand ke raaste mein pehle aata hai.
    #[test]
    fn a_frequently_hit_block_survives_eviction() {
        for hot in 0..3 {
            let cache = BlockCache::new(300);
            for i in 0..3 {
                cache.insert(1, i, block(100, i as u8));
            }
            for _ in 0..3 {
                assert!(cache.get(1, hot).is_some());
            }
            cache.insert(1, 3, block(100, 3));
            assert!(cache.get(1, hot).is_some(), "garam block {hot} nikal gaya");
            assert!(cache.get(1, 3).is_some());
            // Baaki do mein se theek ek nikla.
            let left = (0..3).filter(|&i| cache.get(1, i).is_some()).count();
            assert_eq!(left, 2);
            assert_eq!(cache.evictions(), 1);
            assert_eq!(cache.size_bytes(), 300);
        }
    }

    // Table bytes se pehle bhar jaaye (chhote blocks): window ke andar hi eviction, ginti sahi rahe.
    #[test]
    fn a_full_window_evicts_instead_of_dropping_the_insert() {
        let cache = BlockCache::with_slots(1 << 20, 4);
        for i in 0..100 {
            cache.insert(1, i, block(10, i as u8));
            assert_eq!(cache.get(1, i).map(|b| b[0]), Some(i as u8), "insert {i}");
        }
        assert_eq!(cache.size_bytes(), 40);
        assert_eq!(cache.evictions(), 96);
    }

    // Pinned (padhi ja rahi) entry clock nahi nikaalta; insert haar maan leta hai aur retry ginta hai.
    #[test]
    fn a_pinned_entry_is_not_evicted() {
        let cache = BlockCache::with_slots(100, 1);
        cache.insert(1, 0, block(100, 1));
        assert!(BlockCache::pin(&cache.slots[0]));
        cache.insert(1, 1, block(100, 2));
        assert_eq!(cache.insert_retries(), 1);
        assert_eq!(cache.evictions(), 0);
        BlockCache::unpin(&cache.slots[0]);
        assert!(cache.get(1, 0).is_some());
        cache.insert(1, 1, block(100, 2));
        assert_eq!(cache.get(1, 1).map(|b| b[0]), Some(2));
    }

    // Model test ke kadam.
    #[derive(Debug, Clone)]
    enum Step {
        Insert(u64, usize, usize),
        Get(u64, usize),
        Capacity(usize),
    }

    // Zyada-tar insert/get, kabhi-kabhi capacity badlo.
    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            4 => (0..3u64, 0..40usize, 0..300usize).prop_map(|(t, i, n)| Step::Insert(t, i, n)),
            4 => (0..3u64, 0..40usize).prop_map(|(t, i)| Step::Get(t, i)),
            1 => (0..3000usize).prop_map(Step::Capacity),
        ]
    }

    proptest! {
        // Model test (ek thread): cache kuch bhi nikaal sakta hai, par jo de wo BTreeMap ka sabse naya data ho,
        // aur size_bytes theek unhi entries ka jod ho jo cache mein hain.
        #[test]
        fn matches_a_btreemap_model(steps in prop::collection::vec(step(), 1..300)) {
            let cache = BlockCache::new(2000);
            let mut model: BTreeMap<(u64, usize), Arc<Vec<u8>>> = BTreeMap::new();
            let mut version = 0u8;
            for s in steps {
                match s {
                    Step::Insert(t, i, n) => {
                        version = version.wrapping_add(1);
                        let data = block(n, version);
                        let fits = n <= cache.capacity();
                        cache.insert(t, i, Arc::clone(&data));
                        if fits {
                            // Ek thread, koi pin nahi: fit hone wala block hamesha andar jaata hai.
                            prop_assert_eq!(cache.get(t, i), Some(Arc::clone(&data)));
                            model.insert((t, i), data);
                        }
                    }
                    Step::Get(t, i) => {
                        if let Some(found) = cache.get(t, i) {
                            prop_assert_eq!(Some(&found), model.get(&(t, i)));
                        }
                    }
                    Step::Capacity(c) => cache.set_capacity(c),
                }
                prop_assert!(cache.size_bytes() <= cache.capacity());
                let present: usize = model
                    .keys()
                    .filter_map(|&(t, i)| cache.get(t, i))
                    .map(|b| b.len())
                    .sum();
                prop_assert_eq!(present, cache.size_bytes());
            }
        }
    }
}

// Chalane ke liye: `RUSTFLAGS="--cfg loom" cargo test -p wisedb-storage --release --lib loom_`
#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use loom::sync::Arc as LoomArc;
    use loom::thread;

    // Preemption bound: state space chhota, phir bhi zyada-tar races pakde jaate hain.
    fn model(f: impl Fn() + Sync + Send + 'static) {
        let mut builder = loom::model::Builder::new();
        builder.preemption_bound = Some(3);
        builder.check(f);
    }

    // 10 bytes ka block.
    fn block(fill: u8) -> Arc<Vec<u8>> {
        Arc::new(vec![fill; 10])
    }

    // Insert ke saath lookup: ya miss, ya poora sahi data (UnsafeCell par race ho to loom fail karta hai).
    #[test]
    fn loom_insert_and_lookup() {
        model(|| {
            let cache = LoomArc::new(BlockCache::with_slots(10, 1));
            let c = LoomArc::clone(&cache);
            let writer = thread::spawn(move || c.insert(1, 0, block(1)));
            if let Some(found) = cache.get(1, 0) {
                assert_eq!(found[0], 1);
            }
            assert!(writer.join().is_ok());
            assert_eq!(cache.get(1, 0).map(|b| b[0]), Some(1));
        });
    }

    // Ek slot: insert purani entry nikaalta hai jab reader use pin karke padh raha ho.
    #[test]
    fn loom_lookup_and_evict() {
        model(|| {
            let cache = LoomArc::new(BlockCache::with_slots(10, 1));
            cache.insert(1, 0, block(1));
            let c = LoomArc::clone(&cache);
            let writer = thread::spawn(move || c.insert(1, 1, block(2)));
            if let Some(found) = cache.get(1, 0) {
                assert_eq!(found[0], 1);
            }
            assert!(writer.join().is_ok());
            assert!(cache.size_bytes() <= 10);
            if let Some(found) = cache.get(1, 1) {
                assert_eq!(found[0], 2);
            }
        });
    }

    // Replace aur lookup ek saath: replace pinned slot ko bhi BUSY karta hai, to use reader ke ref chhodne tak
    // rukna hi padega (na ruke to loom `UnsafeCell` par race pakadta hai).
    #[test]
    fn loom_lookup_and_replace() {
        model(|| {
            let cache = LoomArc::new(BlockCache::with_slots(10, 1));
            cache.insert(1, 0, block(1));
            let c = LoomArc::clone(&cache);
            let writer = thread::spawn(move || c.insert(1, 0, block(2)));
            // Purana, naya, ya beech ka miss: teeno theek.
            if let Some(found) = cache.get(1, 0) {
                assert!(found[0] == 1 || found[0] == 2);
            }
            assert!(writer.join().is_ok());
            assert!(cache.size_bytes() <= 10);
        });
    }

    // Capacity 0 aur insert ek saath: aakhir mein kuch bhi cache mein na bache.
    #[test]
    fn loom_shrink_and_insert() {
        model(|| {
            let cache = LoomArc::new(BlockCache::with_slots(10, 1));
            let c = LoomArc::clone(&cache);
            let writer = thread::spawn(move || c.insert(1, 0, block(1)));
            cache.set_capacity(0);
            assert!(writer.join().is_ok());
            assert_eq!(cache.size_bytes(), 0);
            assert!(cache.get(1, 0).is_none());
        });
    }
}
