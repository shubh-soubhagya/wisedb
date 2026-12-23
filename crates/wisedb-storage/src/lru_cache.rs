//! Purana block cache (Day 44 tak ka): 16 shards ka LRU, har shard ek `Mutex` ke peeche.
//!
//! Day 45 se ye sirf `cache-lru` cargo feature ke saath banta hai, taaki clock cache (`clock_cache.rs`) se
//! before/after benchmark ho sake.
//!
//! - **Shards**: cache kai chhote hisson (har ka apna Mutex) mein bata hai.
//! - **LRU**: har access par shard ka `tick` badhta hai; sabse chhote tick wali entry sabse purani hai.
//!   `BTreeMap<tick, key>` se eviction O(log n). Isi liye har hit par bhi lock lagta hai.
//! - Capacity bytes mein, shards mein barabar. Shard se bada block cache nahi hota.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Shards ki ginti (2 ki power; shard = hash ke neeche ke bits).
const SHARDS: usize = 16;

type BlockKey = (u64, usize);

struct Slot {
    data: Arc<Vec<u8>>,
    tick: u64,
}

#[derive(Default)]
struct Shard {
    map: HashMap<BlockKey, Slot>,
    // tick -> key (sabse purana pehle).
    order: BTreeMap<u64, BlockKey>,
    bytes: usize,
    tick: u64,
}

impl Shard {
    fn get(&mut self, key: BlockKey) -> Option<Arc<Vec<u8>>> {
        self.tick += 1;
        let tick = self.tick;
        let slot = self.map.get_mut(&key)?;
        // Naya tick: ye entry ab sabse taaza hai.
        self.order.remove(&slot.tick);
        slot.tick = tick;
        self.order.insert(tick, key);
        Some(Arc::clone(&slot.data))
    }

    fn insert(&mut self, key: BlockKey, data: Arc<Vec<u8>>, capacity: usize) -> u64 {
        if data.len() > capacity {
            return 0;
        }
        // Pehle se ho (do threads ne ek saath miss kiya) to purani hata do.
        if let Some(old) = self.map.remove(&key) {
            self.order.remove(&old.tick);
            self.bytes -= old.data.len();
        }
        self.tick += 1;
        self.bytes += data.len();
        self.order.insert(self.tick, key);
        self.map.insert(
            key,
            Slot {
                data,
                tick: self.tick,
            },
        );
        // Kitni entries nikli, wahi lautao.
        self.evict(capacity)
    }

    // Jagah kam ho to sabse purani entries nikaalo (insert aur capacity ghatane, dono par).
    fn evict(&mut self, capacity: usize) -> u64 {
        // Kitni entries nikli.
        let mut count = 0;
        while self.bytes > capacity {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some(slot) = self.map.remove(&oldest) {
                self.bytes -= slot.data.len();
                count += 1;
            }
        }
        count
    }
}

/// Sharded LRU block cache. `Arc` mein rakh kar saari SSTables ke beech baanto.
pub struct BlockCache {
    shards: Vec<Mutex<Shard>>,
    // Har shard ki capacity (bytes). Atomic: memory dabav mein chalte-chalte ghatti/badhti hai (Day 44).
    shard_capacity: AtomicUsize,
    hits: AtomicU64,
    misses: AtomicU64,
    // Capacity ki wajah se nikli entries (dono cache ke metrics ek jaise rahen).
    evictions: AtomicU64,
}

impl std::fmt::Debug for BlockCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlockCache")
            .field("hits", &self.hits())
            .field("misses", &self.misses())
            .finish_non_exhaustive()
    }
}

impl BlockCache {
    /// `capacity_bytes` kul bytes ka cache (shards mein barabar bata hua).
    pub fn new(capacity_bytes: usize) -> Self {
        Self {
            shards: (0..SHARDS).map(|_| Mutex::new(Shard::default())).collect(),
            shard_capacity: AtomicUsize::new(capacity_bytes / SHARDS),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
        }
    }

    // Key se shard: table id aur block index ko mila kar (multiplicative hash).
    fn shard(&self, key: BlockKey) -> &Mutex<Shard> {
        let h = key
            .0
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(key.1 as u64)
            .wrapping_mul(0xD6E8_FEB8_6659_FD93);
        &self.shards[(h >> 32) as usize % SHARDS]
    }

    /// Block `(table, index)` agar cache mein ho.
    pub fn get(&self, table: u64, index: usize) -> Option<Arc<Vec<u8>>> {
        let found = self
            .shard((table, index))
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get((table, index));
        match found {
            Some(_) => self.hits.fetch_add(1, Ordering::Relaxed),
            None => self.misses.fetch_add(1, Ordering::Relaxed),
        };
        found
    }

    /// Block cache mein rakho (zaroorat par purane nikaal kar).
    pub fn insert(&self, table: u64, index: usize, data: Arc<Vec<u8>>) {
        let mut shard = self
            .shard((table, index))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Capacity lock ke ANDAR padho: warna shrink ke saath race mein purani badi capacity se bhar sakta tha.
        let capacity = self.shard_capacity.load(Ordering::Relaxed);
        let evicted = shard.insert((table, index), data, capacity);
        self.evictions.fetch_add(evicted, Ordering::Relaxed);
    }

    /// Capacity badlo (bytes). Ghatane par extra entries turant nikalti hain; 0 = kuch cache nahi.
    pub fn set_capacity(&self, capacity_bytes: usize) {
        let per_shard = capacity_bytes / SHARDS;
        // Pehle naya number, phir har shard saaf: beech ke inserts bhi naya number hi dekhte hain.
        self.shard_capacity.store(per_shard, Ordering::Relaxed);
        for s in &self.shards {
            let evicted = s
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .evict(per_shard);
            self.evictions.fetch_add(evicted, Ordering::Relaxed);
        }
    }

    /// Abhi ki capacity (bytes).
    pub fn capacity(&self) -> usize {
        self.shard_capacity.load(Ordering::Relaxed) * SHARDS
    }

    /// Cache hits ki ginti.
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    /// Cache misses ki ginti.
    pub fn misses(&self) -> u64 {
        self.misses.load(Ordering::Relaxed)
    }

    /// Capacity ki wajah se nikli entries ki ginti.
    pub fn evictions(&self) -> u64 {
        self.evictions.load(Ordering::Relaxed)
    }

    /// LRU mein lock hai, CAS retry nahi: hamesha 0.
    pub fn insert_retries(&self) -> u64 {
        0
    }

    /// Abhi cache mein kul kitne bytes hain.
    pub fn size_bytes(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().unwrap_or_else(PoisonError::into_inner).bytes)
            .sum()
    }
}
