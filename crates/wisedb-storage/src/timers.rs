//! Write path ke timers (Phase P): har lock ka intezaar aur har kaam kitna waqt leta hai, profiler ke bina.
//!
//! Sirf `write-timers` feature par kaam karte hain (benchmark ke liye). Feature band ho to [`Lap`] khaali struct hai aur
//! uske saare calls compile hote hi gayab: aam build mein koi kharcha nahi.
//!
//! [`Lap`] stopwatch ki tarah hai: `hit(spot)` pichhle nishaan se ab tak ka waqt `spot` mein jodta hai. Isliye do
//! nishaanon ke beech kuch chhoot nahi sakta, aur "kul waqt - saare spots" = jo hissa timers samjha nahi paaye.

/// Write path ki ek jagah.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
#[allow(missing_docs)]
pub enum Spot {
    /// `active` map lock ka intezaar (begin, finish, publish).
    ActiveWait,
    /// `active` map lock ke andar ka kaam.
    ActiveHold,
    /// TTL pin lena aur chhodna.
    PinTime,
    /// Conflict check se pehle ki taiyaari (skip set, shard plan).
    Prep,
    /// Schema guard aur conflict shards ka lock.
    ShardWait,
    /// Conflict check, ts, record.
    ShardHold,
    /// Shard ki purani history saaf karna.
    Prune,
    /// Batch banana (MVCC keys samet).
    BuildBatch,
    /// L0 slowdown ki jaanch.
    SlowCheck,
    /// Storage ke write lock ka intezaar.
    WsWait,
    /// Write lock ke andar: error aur stall ki jaanch.
    StallCheck,
    /// Flush ya compaction peeche hone par rukna.
    StallWait,
    /// WAL record encode + crc.
    Encode,
    /// Group commit lock ka intezaar.
    GroupWait,
    /// Group commit lock ke andar (buffer mein copy, syncer ko signal).
    GroupHold,
    /// MemTable insert.
    MemInsert,
    /// Freeze karna hai ya nahi.
    FreezePlan,
    /// Naya WAL aur MemTable (fsync alag gina hai).
    Rotate,
    /// Write lock chhodna (agle ko jagana).
    WsUnlock,
    /// `applied` prefix aage badhana.
    Applied,
    /// `pending` lock ka intezaar.
    PendingWait,
    /// `pending` lock ke andar, `notify_all` samet.
    PendingHold,
    /// Durable ticket padhna (group lock) aur prefix mark karna.
    Advance,
    /// Chhote ts ka intezaar karte hue sona aur jaagna.
    ProgressSleep,
    /// Doosre ke fsync ka intezaar.
    FollowWait,
    /// Leader: WAL file mein likhna.
    LeadWrite,
    /// Leader: fsync.
    LeadSync,
    /// Leader: fsync ke baad group lock wapas lena aur sabko jagana.
    LeadPublish,
}

/// Spots ki ginti.
pub const SPOTS: usize = Spot::LeadPublish as usize + 1;

/// Ek spot ka jod.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpotTotal {
    /// Kitni baar.
    pub hits: u64,
    /// Kul nanoseconds, saare writer threads.
    pub nanos: u64,
    /// Sabse lamba ek hit (nanoseconds).
    pub max_nanos: u64,
}

/// Ek WAL fsync chakkar ki kahani (lag spike kahan se aaya, ye isi se pata chalta hai).
#[derive(Clone, Copy, Debug, Default)]
pub struct SyncCycle {
    /// Fsync background thread ne kiya (warna kisi writer ne).
    pub background: bool,
    /// Fsync shuru hote waqt sabse purani Async write kitni purani thi (us); koi na ho to 0.
    pub age_us: u64,
    /// File write (us).
    pub write_us: u64,
    /// `sync_all` (us).
    pub fsync_us: u64,
    /// Fsync ke baad group lock wapas milne mein (us).
    pub relock_us: u64,
    /// Is batch ke bytes.
    pub bytes: u64,
}

#[cfg(feature = "write-timers")]
pub use on::{record_cycle, take, Lap};

#[cfg(not(feature = "write-timers"))]
pub use off::Lap;

#[cfg(not(feature = "write-timers"))]
mod off {
    use super::Spot;

    /// Band stopwatch: kuch nahi naapta, kuch jagah nahi leta.
    #[derive(Debug)]
    pub struct Lap;

    impl Lap {
        /// Kuch nahi karta.
        #[inline(always)]
        pub fn start() -> Self {
            Self
        }

        /// Kuch nahi karta.
        #[inline(always)]
        pub fn hit(&mut self, _spot: Spot) {}

        /// Kuch nahi karta.
        #[inline(always)]
        pub fn skip(&mut self) {}
    }
}

#[cfg(feature = "write-timers")]
mod on {
    use std::cell::RefCell;
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::time::Instant;

    use super::{Spot, SpotTotal, SyncCycle, SPOTS};

    // Kacche ticks: x86 par TSC (~10 ns, `Instant` se sasta), baaki jagah nanoseconds.
    #[cfg(target_arch = "x86_64")]
    fn ticks() -> u64 {
        // SAFETY: `rdtsc` har x86_64 CPU par hai aur sirf ek counter padhta hai, memory nahi chhoota.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    fn ticks() -> u64 {
        origin().0.elapsed().as_nanos() as u64
    }

    // Pehla nishaan: baad mein isi se "ek tick kitne ns" nikalta hai.
    fn origin() -> &'static (Instant, u64) {
        static ORIGIN: OnceLock<(Instant, u64)> = OnceLock::new();
        ORIGIN.get_or_init(|| {
            #[cfg(target_arch = "x86_64")]
            let start = ticks();
            #[cfg(not(target_arch = "x86_64"))]
            let start = 0;
            (Instant::now(), start)
        })
    }

    static TOTALS: Mutex<[SpotTotal; SPOTS]> = Mutex::new(
        [SpotTotal {
            hits: 0,
            nanos: 0,
            max_nanos: 0,
        }; SPOTS],
    );
    static CYCLES: Mutex<Vec<SyncCycle>> = Mutex::new(Vec::new());

    // Har thread ka apna khaata (naapne se nayi contention na bane); thread khatam hone par `TOTALS` mein judta hai.
    struct Local {
        totals: [SpotTotal; SPOTS],
        // Engine ke apne threads (`wisedb-*`) writers ke jod mein nahi aate.
        counted: bool,
    }

    impl Drop for Local {
        fn drop(&mut self) {
            if !self.counted {
                return;
            }
            let mut all = TOTALS.lock().unwrap_or_else(PoisonError::into_inner);
            for (sum, mine) in all.iter_mut().zip(&self.totals) {
                sum.hits += mine.hits;
                sum.nanos += mine.nanos;
                sum.max_nanos = sum.max_nanos.max(mine.max_nanos);
            }
        }
    }

    thread_local! {
        static LOCAL: RefCell<Local> = RefCell::new({
            origin();
            Local {
                totals: [SpotTotal::default(); SPOTS],
                counted: !std::thread::current()
                    .name()
                    .is_some_and(|n| n.starts_with("wisedb-")),
            }
        });
    }

    /// Chalu stopwatch.
    #[derive(Debug)]
    pub struct Lap(u64);

    impl Lap {
        /// Abhi se naapna shuru.
        pub fn start() -> Self {
            Self(ticks())
        }

        /// Pichhle nishaan se ab tak ka waqt `spot` ka.
        pub fn hit(&mut self, spot: Spot) {
            let now = ticks();
            let took = now.saturating_sub(self.0);
            self.0 = now;
            // Thread band hote waqt (TLS ja chuka) naap chhod do.
            let _ = LOCAL.try_with(|l| {
                let t = &mut l.borrow_mut().totals[spot as usize];
                t.hits += 1;
                t.nanos += took;
                t.max_nanos = t.max_nanos.max(took);
            });
        }

        /// Ab tak ka waqt kisi ka nahi (andar wale function ne khud gin liya).
        pub fn skip(&mut self) {
            self.0 = ticks();
        }
    }

    /// Ek fsync chakkar likh lo.
    pub fn record_cycle(cycle: SyncCycle) {
        CYCLES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(cycle);
    }

    /// Ab tak ka jod (nanoseconds) aur saare fsync chakkar; dono khaali ho jaate hain. Sirf khatam ho chuke threads
    /// ginte hain, isliye writers ko join karne ke baad bulao.
    pub fn take() -> ([SpotTotal; SPOTS], Vec<SyncCycle>) {
        let (at, start) = origin();
        // Ticks -> nanoseconds.
        let per_tick = at.elapsed().as_nanos() as f64 / (ticks() - start).max(1) as f64;
        let mut totals =
            std::mem::take(&mut *TOTALS.lock().unwrap_or_else(PoisonError::into_inner));
        for t in &mut totals {
            t.nanos = (t.nanos as f64 * per_tick) as u64;
            t.max_nanos = (t.max_nanos as f64 * per_tick) as u64;
        }
        let cycles = std::mem::take(&mut *CYCLES.lock().unwrap_or_else(PoisonError::into_inner));
        (totals, cycles)
    }
}
