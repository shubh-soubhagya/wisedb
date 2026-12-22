//! Named sessions ki table, expiry ke saath.
//!
//! **Kyun:** pehle har `session_id` map mein hamesha rehta tha. `Begin` karke gayab hua client apni transaction khuli
//! chhod deta hai; khuli transaction GC watermark rokti hai (purane versions compaction mein nahi hatte) aur conflict
//! history (`recent` map) badhti jaati hai. Do seemayein:
//! - **idle TTL**: itni der koi request nahi aayi to session hata do (uski khuli txn drop = rollback).
//! - **max txn age**: txn itni purani ho gayi to (client active ho tab bhi) use rollback kar do.
//!
//! Ek background thread (`Weak` pakad kar; table girte hi khud band) har kuch der mein sweep karta hai, taaki cleanup
//! ke liye koi naya request aane ki zaroorat na ho.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// Session ki seemayein.
#[derive(Clone, Copy, Debug)]
pub struct SessionLimits {
    /// Itni der koi request nahi to session hata do.
    pub idle_ttl: Duration,
    /// Khuli transaction ki adhiktam umar. Cursor ki adhiktam umar bhi yahi (cursor bhi snapshot pakadta hai).
    pub max_txn_age: Duration,
    /// Cursor itni der use na hua to hata do (snapshot GC watermark rokta hai, isliye bhule hue cursor ko jaldi chhodo).
    pub cursor_idle_ttl: Duration,
}

impl Default for SessionLimits {
    fn default() -> Self {
        Self {
            idle_ttl: Duration::from_secs(300),
            max_txn_age: Duration::from_secs(300),
            cursor_idle_ttl: Duration::from_secs(60),
        }
    }
}

/// Table mein rakhi cheez ko "purani transaction hatao" kehne ka tareeka.
pub trait Reapable: Send + Sync + 'static {
    /// Agar is session ki khuli transaction `max` se purani hai to use rollback karo. Session abhi kisi request ke
    /// paas (lock hua) ho to chhod do (agli sweep mein dekhenge).
    fn enforce_txn_age(&self, max: Duration);

    /// Jo cursor `idle` se zyada der se use nahi hua ya `max_age` se purana hai use hatao. Default: is type mein cursor nahi.
    fn reap_cursors(&self, _idle: Duration, _max_age: Duration) {}
}

struct Entry<T> {
    value: Arc<T>,
    last_used: Instant,
}

/// `session_id` -> session, expiry ke saath.
pub struct SessionTable<T: Reapable> {
    map: Arc<Mutex<HashMap<String, Entry<T>>>>,
    limits: SessionLimits,
}

fn lock<K>(m: &Mutex<K>) -> MutexGuard<'_, K> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<T: Reapable> SessionTable<T> {
    /// Nayi khaali table; reaper thread shuru (sweep antar = TTL ka aadha, 50 ms se 5 s ke beech).
    pub fn new(limits: SessionLimits) -> Self {
        let map: Arc<Mutex<HashMap<String, Entry<T>>>> = Arc::default();
        let weak = Arc::downgrade(&map);
        let every = (limits
            .idle_ttl
            .min(limits.max_txn_age)
            .min(limits.cursor_idle_ttl)
            / 2)
        .clamp(Duration::from_millis(50), Duration::from_secs(5));
        // Thread band hone ka tareeka: table gira (Weak upgrade fail) to loop khatam.
        let _ = std::thread::Builder::new()
            .name("wisedb-session-reaper".into())
            .spawn(move || loop {
                std::thread::sleep(every);
                let Some(map) = Weak::upgrade(&weak) else {
                    return;
                };
                Self::sweep(&map, limits, Instant::now());
            });
        Self { map, limits }
    }

    // Purane sessions hatao, baaki par txn-age lagu karo.
    fn sweep(map: &Arc<Mutex<HashMap<String, Entry<T>>>>, limits: SessionLimits, now: Instant) {
        let mut m = lock(map);
        // Jis session ko abhi koi request pakde hai (Arc count > 1) use idle nahi maante.
        m.retain(|_, e| {
            Arc::strong_count(&e.value) > 1
                || now.saturating_duration_since(e.last_used) < limits.idle_ttl
        });
        for e in m.values() {
            e.value.enforce_txn_age(limits.max_txn_age);
            e.value
                .reap_cursors(limits.cursor_idle_ttl, limits.max_txn_age);
        }
    }

    /// Naya session: server 128-bit random id banata hai (OS RNG), `make()` se session. Client apna id nahi chun sakta,
    /// isliye doosre ka id guess karke uski khuli transaction mein ghusna mumkin nahi (2^128 mein se ek).
    pub fn create(&self, make: impl FnOnce() -> T) -> Result<(String, Arc<T>), String> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| format!("random id nahi bana: {e}"))?;
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let value = Arc::new(make());
        lock(&self.map).insert(
            id.clone(),
            Entry {
                value: Arc::clone(&value),
                last_used: Instant::now(),
            },
        );
        Ok((id, value))
    }

    /// Maujooda session (`None` = kabhi nahi bana, expire ho gaya, ya server restart hua). Kabhi naya nahi banata.
    /// `last_used` abhi par (idle TTL isi se naapi jaati hai).
    pub fn get(&self, id: &str) -> Option<Arc<T>> {
        let mut m = lock(&self.map);
        let e = m.get_mut(id)?;
        e.last_used = Instant::now();
        Some(Arc::clone(&e.value))
    }

    /// Ginti ka handle jo table ke saath clone hota hai (service server mein move hone ke baad bhi ginti dekhne ke liye).
    /// Ginti lena session ko "use" nahi karta (`last_used` nahi badhta).
    pub fn counter(&self) -> Arc<dyn Fn() -> usize + Send + Sync> {
        let map = Arc::clone(&self.map);
        Arc::new(move || lock(&map).len())
    }

    /// Abhi kitne sessions hain.
    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }

    /// Koi session nahi?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Ye table kin seemaon par chal rahi hai.
    pub fn limits(&self) -> SessionLimits {
        self.limits
    }
}
