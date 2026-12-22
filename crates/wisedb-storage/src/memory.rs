//! Memory accounting (Day 44): server ka ek hi "bahi-khata" ki RAM kahan kitni lagi hai.
//!
//! - [`MemoryAccountant`]: har hisse ([`Component`]) ka ek atomic counter, aur ek global budget (0 = koi seema nahi).
//!   Do tarah ke hisse: **gauge** (block cache, memtables, index+bloom, HNSW: maalik ke paas size pehle se hai, to
//!   `set` se taaza hota hai) aur **reservation** (query/txn buffers: [`Reservation`] RAII se jodo-ghatao).
//! - [`WorkMem`]: ek query ke buffers ki ginti aur seema (`work_mem`).
//!
//! Ginti **andaaza** hai (allocator ka overhead theek-theek pata nahi), isliye budget ko asli RAM se chhota rakho.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

// Components ki ginti (array ka size).
const COUNT: usize = 6;

/// Memory ka ek hissa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    /// Decoded data blocks ka cache.
    BlockCache,
    /// Active aur frozen MemTables.
    Memtables,
    /// Khuli SSTables ka index aur Bloom filter (RAM mein rehte hain).
    TableMeta,
    /// ANN (HNSW) graphs.
    Hnsw,
    /// Chalti queries ke result / candidate buffers.
    QueryBuffers,
    /// Khuli transactions ke write sets.
    TxnBuffers,
}

impl Component {
    /// Saare hisse, array ke index order mein.
    pub const ALL: [Component; COUNT] = [
        Component::BlockCache,
        Component::Memtables,
        Component::TableMeta,
        Component::Hnsw,
        Component::QueryBuffers,
        Component::TxnBuffers,
    ];

    /// Stats mein dikhne wala naam.
    pub fn name(self) -> &'static str {
        match self {
            Component::BlockCache => "block_cache",
            Component::Memtables => "memtables",
            Component::TableMeta => "table_index_bloom",
            Component::Hnsw => "hnsw",
            Component::QueryBuffers => "query_buffers",
            Component::TxnBuffers => "txn_buffers",
        }
    }
}

/// Har hisse ki ek waqt par tasveer. `total` isi tasveer ke hisson ka jod hai (alag se nahi padha jaata).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    /// Global budget (bytes); 0 = koi seema nahi.
    pub budget: usize,
    /// `Component::ALL` ke order mein bytes.
    pub parts: [usize; COUNT],
}

impl MemoryUsage {
    /// Ek hisse ke bytes.
    pub fn get(&self, c: Component) -> usize {
        self.parts[c as usize]
    }

    /// Saare hisson ka jod.
    pub fn total(&self) -> usize {
        // Saturating: andaaze bahut bade ho to bhi overflow panic nahi.
        self.parts.iter().fold(0, |a, b| a.saturating_add(*b))
    }
}

impl std::fmt::Display for MemoryUsage {
    // Ek line: logs ke liye.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "budget={} total={}", self.budget, self.total())?;
        for c in Component::ALL {
            write!(f, " {}={}", c.name(), self.get(c))?;
        }
        Ok(())
    }
}

/// Global memory ka bahi-khata: atomic counters, koi lock nahi.
#[derive(Debug, Default)]
pub struct MemoryAccountant {
    // Seema (bytes); 0 = unlimited.
    budget: usize,
    // Har component ka abhi ka andaaza.
    used: [AtomicUsize; COUNT],
}

impl MemoryAccountant {
    /// `budget` bytes ka accountant (0 = koi seema nahi).
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            used: Default::default(),
        }
    }

    /// Global budget (0 = unlimited).
    pub fn budget(&self) -> usize {
        self.budget
    }

    /// Gauge component ka naya size.
    pub fn set(&self, c: Component, bytes: usize) {
        self.used[c as usize].store(bytes, Ordering::Relaxed);
    }

    // Counter badhao (sirf `Reservation` se, taaki har add ka jodidar sub ho).
    fn add(&self, c: Component, bytes: usize) {
        self.used[c as usize].fetch_add(bytes, Ordering::Relaxed);
    }

    // Counter ghatao.
    fn sub(&self, c: Component, bytes: usize) {
        self.used[c as usize].fetch_sub(bytes, Ordering::Relaxed);
    }

    /// Saare counters ki tasveer.
    pub fn usage(&self) -> MemoryUsage {
        MemoryUsage {
            budget: self.budget,
            // Har counter ek hi baar padho: total isi array se banta hai.
            parts: std::array::from_fn(|i| self.used[i].load(Ordering::Relaxed)),
        }
    }
}

/// RAII hissa: jitna liya, drop par utna wapas.
#[derive(Debug)]
pub struct Reservation {
    accountant: Arc<MemoryAccountant>,
    component: Component,
    bytes: usize,
}

impl Reservation {
    /// Khaali reservation `component` par.
    pub fn new(accountant: Arc<MemoryAccountant>, component: Component) -> Self {
        Self {
            accountant,
            component,
            bytes: 0,
        }
    }

    /// Aur `bytes` lo.
    pub fn grow(&mut self, bytes: usize) {
        self.accountant.add(self.component, bytes);
        self.bytes += bytes;
    }

    /// Kul size `bytes` kar do (badhe ya ghate).
    pub fn resize(&mut self, bytes: usize) {
        if bytes >= self.bytes {
            self.grow(bytes - self.bytes);
        } else {
            self.accountant.sub(self.component, self.bytes - bytes);
            self.bytes = bytes;
        }
    }
}

impl Drop for Reservation {
    // Query/txn kisi bhi raaste se khatam ho (error, panic unwind, commit), bytes wapas.
    fn drop(&mut self) {
        self.accountant.sub(self.component, self.bytes);
    }
}

/// Query `work_mem` se bahar gayi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkMemOverflow {
    /// Kitne bytes chahiye the (ab tak ke + naye).
    pub used: usize,
    /// Seema.
    pub limit: usize,
}

impl std::fmt::Display for WorkMemOverflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "work_mem paar: {} bytes chahiye, seema {} bytes",
            self.used, self.limit
        )
    }
}

impl std::error::Error for WorkMemOverflow {}

/// Ek query ke buffers: har buffer badhne par `charge`, seema paar ho to error.
#[derive(Debug, Default)]
pub struct WorkMem {
    // `None` = koi seema nahi (embedded use, Raft apply).
    limit: Option<usize>,
    used: usize,
    // Global ginti mein bhi dikhao (`None` = accountant nahi).
    global: Option<Reservation>,
}

impl WorkMem {
    /// Seema `limit` ke saath; `global` diya ho to bytes wahan bhi gine jaate hain.
    pub fn new(limit: Option<usize>, global: Option<Reservation>) -> Self {
        Self {
            limit,
            used: 0,
            global,
        }
    }

    /// Koi seema nahi.
    pub fn unlimited() -> Self {
        Self::default()
    }

    /// `bytes` aur chahiye. Seema paar ho to error (kuch nahi juda).
    pub fn charge(&mut self, bytes: usize) -> Result<(), WorkMemOverflow> {
        let used = self.used.saturating_add(bytes);
        if let Some(limit) = self.limit {
            if used > limit {
                return Err(WorkMemOverflow { used, limit });
            }
        }
        self.used = used;
        if let Some(r) = self.global.as_mut() {
            r.grow(bytes);
        }
        Ok(())
    }

    /// Ab tak charge hue bytes.
    pub fn used(&self) -> usize {
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reservation jodti hai, drop par wapas; total = parts ka jod.
    #[test]
    fn reservations_return_their_bytes_and_total_is_the_sum() {
        let a = Arc::new(MemoryAccountant::new(1000));
        a.set(Component::BlockCache, 10);
        let mut r = Reservation::new(Arc::clone(&a), Component::QueryBuffers);
        r.grow(100);
        r.resize(40);
        assert_eq!(a.usage().get(Component::QueryBuffers), 40);
        assert_eq!(a.usage().total(), 50);
        drop(r);
        assert_eq!(a.usage().total(), 10);
    }

    // Seema ke barabar tak chalta hai, ek byte upar nahi; fail hua charge gina nahi jaata.
    #[test]
    fn work_mem_stops_past_the_limit() {
        let a = Arc::new(MemoryAccountant::new(0));
        let r = Reservation::new(Arc::clone(&a), Component::QueryBuffers);
        let mut w = WorkMem::new(Some(100), Some(r));
        w.charge(100).unwrap();
        assert_eq!(
            w.charge(1),
            Err(WorkMemOverflow {
                used: 101,
                limit: 100
            })
        );
        assert_eq!(w.used(), 100);
        assert_eq!(a.usage().get(Component::QueryBuffers), 100);
        drop(w);
        assert_eq!(a.usage().total(), 0);
    }
}
