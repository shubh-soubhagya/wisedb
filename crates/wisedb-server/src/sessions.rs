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
    /// Khuli transaction ki adhiktam umar.
    pub max_txn_age: Duration,
}

impl Default for SessionLimits {
    fn default() -> Self {
        Self {
            idle_ttl: Duration::from_secs(300),
            max_txn_age: Duration::from_secs(300),
        }
    }
}

/// Table mein rakhi cheez ko "purani transaction hatao" kehne ka tareeka.
pub trait Reapable: Send + Sync + 'static {
    /// Agar is session ki khuli transaction `max` se purani hai to use rollback karo. Session abhi kisi request ke
    /// paas (lock hua) ho to chhod do (agli sweep mein dekhenge).
    fn enforce_txn_age(&self, max: Duration);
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
        let every = (limits.idle_ttl.min(limits.max_txn_age) / 2)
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
        }
    }

    /// Is `id` ka session (na ho to `make()` se banao). `last_used` abhi par.
    pub fn get_or_create(&self, id: &str, make: impl FnOnce() -> T) -> Arc<T> {
        let mut m = lock(&self.map);
        let e = m.entry(id.to_string()).or_insert_with(|| Entry {
            value: Arc::new(make()),
            last_used: Instant::now(),
        });
        e.last_used = Instant::now();
        Arc::clone(&e.value)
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
