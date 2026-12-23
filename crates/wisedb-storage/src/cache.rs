//! Block cache: decode ho chuke (crc-verified) data blocks ko RAM mein rakhta hai taaki baar-baar wahi block
//! padhne par disk read + crc dobara na ho.
//!
//! Key: `(table id, block index)`. File ids kabhi dobara use nahi hote, isliye stale entry galat data nahi de
//! sakti; hata hui table ki entries eviction se apne aap nikal jaati hain.
//!
//! Andar do implementation hain, API ek hi (`new`, `get`, `insert`, `set_capacity`, `capacity`, `size_bytes`,
//! `hits`, `misses`, `evictions`, `insert_retries`):
//!
//! - default: `clock_cache.rs` (Day 45), hit par koi lock nahi;
//! - `cache-lru` feature: purana sharded LRU (`lru_cache.rs`), sirf before/after benchmark ke liye.

// Default: clock cache.
#[cfg(not(feature = "cache-lru"))]
pub use crate::clock_cache::BlockCache;
// Feature on: purana LRU.
#[cfg(feature = "cache-lru")]
pub use crate::lru_cache::BlockCache;

// Ye tests dono implementation par chalte hain (`--features cache-lru` se LRU par).
#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    // `n` bytes ka block, har byte `fill`.
    fn block(n: usize, fill: u8) -> Arc<Vec<u8>> {
        Arc::new(vec![fill; n])
    }

    // Insert ke baad get wahi data de, miss par None.
    #[test]
    fn hit_and_miss_are_counted() {
        let cache = BlockCache::new(1 << 20);
        assert!(cache.get(1, 0).is_none());
        cache.insert(1, 0, block(100, 7));
        assert_eq!(cache.get(1, 0).map(|b| b[0]), Some(7));
        assert!(cache.get(1, 1).is_none());
        assert!(cache.get(2, 0).is_none());
        assert_eq!((cache.hits(), cache.misses()), (1, 3));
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

    // Day 44: capacity ghatane par cache turant chhota; wapas badhane par phir bharta hai.
    #[test]
    fn shrinking_capacity_evicts_and_growing_restores() {
        let cache = BlockCache::new(1 << 20);
        for i in 0..64 {
            cache.insert(1, i, block(1000, 0));
        }
        let full = cache.size_bytes();
        cache.set_capacity(16 * 1000);
        assert!(cache.size_bytes() <= 16 * 1000 && cache.size_bytes() < full);
        assert!(cache.evictions() > 0);
        cache.set_capacity(0);
        assert_eq!(cache.size_bytes(), 0);
        cache.set_capacity(1 << 20);
        cache.insert(1, 0, block(1000, 0));
        assert_eq!(cache.size_bytes(), 1000);
    }

    // Same key dobara insert: bytes double-count na hon, aur naya data mile.
    #[test]
    fn reinserting_replaces_without_leaking_bytes() {
        let cache = BlockCache::new(1 << 20);
        for fill in 0..5 {
            cache.insert(1, 0, block(100, fill));
        }
        assert_eq!(cache.size_bytes(), 100);
        assert_eq!(cache.get(1, 0).map(|b| b[0]), Some(4));
        // Replace eviction nahi hai.
        assert_eq!(cache.evictions(), 0);
    }

    // 16 threads ek hot block aur bahut saari thandi blocks par. Har jawab apni key ka hi data ho, aur bytes
    // seema se upar kabhi na jaayein.
    #[test]
    fn hot_key_stress_returns_right_data_within_capacity() {
        // 64 blocks ki jagah, keys 512: lagataar eviction.
        const LEN: usize = 512;
        const CAP: usize = 64 * LEN;
        let cache = BlockCache::new(CAP);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            // Nigrani: poore daur mein seema jaancho.
            let watcher = scope.spawn(|| {
                let mut worst = 0;
                while !stop.load(Ordering::Relaxed) {
                    worst = worst.max(cache.size_bytes());
                    std::thread::yield_now();
                }
                worst
            });
            let workers: Vec<_> = (0..16u64)
                .map(|t| {
                    let cache = &cache;
                    scope.spawn(move || {
                        let mut x = t + 1;
                        for n in 0..20_000u64 {
                            // xorshift: repeatable random.
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            // Aadhe access hot block 0 par.
                            let i = if n % 2 == 0 { 0 } else { (x % 512) as usize };
                            match cache.get(1, i) {
                                Some(b) => assert!(b.iter().all(|&v| v == i as u8), "galat data"),
                                None => cache.insert(1, i, block(LEN, i as u8)),
                            }
                        }
                    })
                })
                .collect();
            // Worker fail ho to bhi watcher ruke, warna test atak jaata.
            let results: Vec<_> = workers.into_iter().map(|w| w.join()).collect();
            stop.store(true, Ordering::Relaxed);
            assert!(results.iter().all(Result::is_ok), "worker panic hua");
            let worst = watcher.join().unwrap_or(usize::MAX);
            assert!(worst <= CAP, "capacity paar: {worst} > {CAP}");
        });
        assert!(cache.hits() > 0);
    }

    // Shrink aur inserts ek saath: aakhir mein bytes nayi capacity ke andar hi.
    #[test]
    fn shrinking_under_load_ends_within_the_new_capacity() {
        let cache = BlockCache::new(1 << 20);
        for round in 0..50usize {
            cache.set_capacity(1 << 20);
            std::thread::scope(|scope| {
                for t in 0..4u64 {
                    let cache = &cache;
                    scope.spawn(move || {
                        for i in 0..200 {
                            cache.insert(t, i, block(1000, 0));
                            cache.get(t, i);
                        }
                    });
                }
                cache.set_capacity(8 * 1000 + round);
            });
            assert!(cache.size_bytes() <= cache.capacity(), "round {round}");
        }
    }
}
