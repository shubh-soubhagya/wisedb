//! Block cache: decode ho chuke (crc-verified) data blocks ko RAM mein rakhta hai taaki baar-baar wahi block
//! padhne par disk read + crc dobara na ho.
//!
//! # Design
//! - Key: `(table id, block index)`. File ids kabhi dobara use nahi hote, isliye stale entry galat data nahi
//!   de sakti; hata hui table ki entries LRU se apne aap nikal jaati hain.
//! - **Shards**: cache kai chhote hisson (har ka apna Mutex) mein bata hai, taaki kai reader threads ek hi
//!   lock par na ruken.
//! - **LRU**: har access par shard ka `tick` badhta hai; sabse chhote tick wali entry sabse purani hai.
//!   `BTreeMap<tick, key>` se eviction O(log n).
//! - Capacity bytes mein. Ek block poori capacity se bada ho to cache nahi hota.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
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

    fn insert(&mut self, key: BlockKey, data: Arc<Vec<u8>>, capacity: usize) {
        if data.len() > capacity {
            return;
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
        // Jagah kam ho to sabse purani entries nikaalo.
        while self.bytes > capacity {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some(slot) = self.map.remove(&oldest) {
                self.bytes -= slot.data.len();
            }
        }
    }
}

/// Sharded LRU block cache. `Arc` mein rakh kar saari SSTables ke beech baanto.
pub struct BlockCache {
    shards: Vec<Mutex<Shard>>,
    // Har shard ki capacity (bytes).
    shard_capacity: usize,
    hits: AtomicU64,
    misses: AtomicU64,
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
            shard_capacity: capacity_bytes / SHARDS,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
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
        self.shard((table, index))
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((table, index), data, self.shard_capacity);
    }

    /// Cache hits ki ginti.
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    /// Cache misses ki ginti.
    pub fn misses(&self) -> u64 {
        self.misses.load(Ordering::Relaxed)
    }

    /// Abhi cache mein kul kitne bytes hain.
    pub fn size_bytes(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().unwrap_or_else(PoisonError::into_inner).bytes)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(n: usize, fill: u8) -> Arc<Vec<u8>> {
        Arc::new(vec![fill; n])
    }

    // Insert ke baad get wahi data de, miss par None.
    #[test]
    fn hit_and_miss_are_counted() {
        let cache = BlockCache::new(1 << 20);
        assert!(cache.get(1, 0).is_none());
        cache.insert(1, 0, block(100, 7));
        assert_eq!(cache.get(1, 0).unwrap()[0], 7);
        assert!(cache.get(1, 1).is_none());
        assert!(cache.get(2, 0).is_none());
        assert_eq!((cache.hits(), cache.misses()), (1, 3));
    }

    // Capacity paar ho to sabse purani nikle; haal hi mein padhi hui bachi rahe.
    #[test]
    fn evicts_least_recently_used() {
        // Ek hi shard mein ek ke baad ek daalne ke liye shard_capacity chhota: 16 shards, har shard 300 bytes.
        let cache = BlockCache::new(300 * SHARDS);
        // Ek hi shard ki keys dhoondo.
        let target = cache.shard((1, 0)) as *const _;
        let same: Vec<usize> = (0..10_000)
            .filter(|&i| std::ptr::eq(cache.shard((1, i)), target))
            .take(4)
            .collect();
        cache.insert(1, same[0], block(100, 0));
        cache.insert(1, same[1], block(100, 1));
        cache.insert(1, same[2], block(100, 2));
        // same[0] ko dobara chhuo: ab same[1] sabse purani hai.
        assert!(cache.get(1, same[0]).is_some());
        cache.insert(1, same[3], block(100, 3));
        assert!(
            cache.get(1, same[1]).is_none(),
            "sabse purani nikalni chahiye thi"
        );
        assert!(cache.get(1, same[0]).is_some());
        assert!(cache.get(1, same[2]).is_some());
        assert!(cache.get(1, same[3]).is_some());
        assert!(cache.size_bytes() <= 300 * SHARDS);
    }

    // Capacity se bada block cache nahi hota; zero capacity = band.
    #[test]
    fn oversized_blocks_and_zero_capacity_are_not_cached() {
        let cache = BlockCache::new(0);
        cache.insert(1, 0, block(1, 0));
        assert!(cache.get(1, 0).is_none());
        let cache = BlockCache::new(160);
        cache.insert(1, 0, block(1000, 0));
        assert!(cache.get(1, 0).is_none());
        assert_eq!(cache.size_bytes(), 0);
    }

    // Same key dobara insert: bytes double-count na hon.
    #[test]
    fn reinserting_does_not_leak_bytes() {
        let cache = BlockCache::new(1 << 20);
        for _ in 0..5 {
            cache.insert(1, 0, block(100, 0));
        }
        assert_eq!(cache.size_bytes(), 100);
    }
}
