//! Admission control + drain: kaun si requests andar aayein, kitni der intezaar karein, aur band hote waqt kya ho.
//!
//! - **Do class:** `Read` (request ki consistency EVENTUAL, aur cursor fetch) aur `Write` (baaki sab). Har class ka apna
//!   semaphore, taaki bhaari writes eventual reads ko bhookha na rakhein. Class request ke field se tay hoti hai, statement
//!   parse karke nahi (bhare hue server par parse bhi kaam hai jo nahi lena chahiye).
//! - **Bounded queue:** permit na mile to zyada se zyada `max_queued` requests `queue_timeout` tak rukti hain (FIFO).
//!   Queue bhari ho to turant, warna timeout par **BUSY**: gRPC `RESOURCE_EXHAUSTED` + metadata `wisedb-code: 10`
//!   (`ErrorCode::Busy`) aur `retry-after-ms`. BUSY wali request chali hi nahi, dobara bhejna safe hai.
//! - **Drain:** `start_drain()` ke baad naye requests turant `UNAVAILABLE` paate hain (client dusre node par ja sakta
//!   hai), pehle se andar (chalte ya queue mein) requests poore hone diye jaate hain (`wait_idle`).
//! - Raft RPC is gate se NAHI guzarte: consensus ko client load se bhookha nahi rakhna.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tonic::metadata::MetadataValue;
use tonic::Status;

use crate::pb::ErrorCode;
use crate::sessions::SessionLimits;
use crate::stream::StreamConfig;

/// Service ki seemayein (sab flags yahin jama hain).
#[derive(Clone, Copy, Debug)]
pub struct ServiceConfig {
    /// Session idle TTL aur txn ki adhiktam umar.
    pub session: SessionLimits,
    /// Ek `Execute` ka adhiktam waqt. Executor cooperative hai: scan beech mein ruk jaata hai; baaki kaam (bada insert,
    /// HNSW build) poora hone tak chalta hai, par client ko pehle `DEADLINE_EXCEEDED` mil jaata hai.
    pub request_timeout: Duration,
    /// Nateeje ki adhiktam rows (zyada ho to error, kaatna nahi).
    pub max_result_rows: usize,
    /// Har class (read / write) mein ek saath chalte requests ki adhiktam ginti. Default: CPU cores x 4 (kam se kam 8).
    pub max_inflight: usize,
    /// Sirf read class ki apni seema (`None` = `max_inflight`).
    pub max_inflight_reads: Option<usize>,
    /// Sirf write class ki apni seema (`None` = `max_inflight`).
    pub max_inflight_writes: Option<usize>,
    /// Har class mein permit ke intezaar mein kitni requests (`None` = us class ki seema x 4).
    pub max_queued: Option<usize>,
    /// Ek statement ke buffers ki seema (`--work-mem`); paar ho to `RESOURCE_EXHAUSTED`.
    pub work_mem: usize,
    /// Ek transaction ke write set ki seema (`--max-txn-bytes`); paar ho to rollback.
    pub max_txn_bytes: usize,
    /// Queue mein zyada se zyada intezaar; iske baad BUSY.
    pub queue_timeout: Duration,
    /// Ek session mein zyada se zyada itne prepared statements (isse zyada par sabse purana hatta hai).
    pub max_prepared: usize,
    /// Streaming aur cursors ki seemayein.
    pub stream: StreamConfig,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            session: SessionLimits::default(),
            request_timeout: Duration::from_secs(30),
            max_result_rows: 100_000,
            max_inflight: default_max_inflight(),
            max_inflight_reads: None,
            max_inflight_writes: None,
            max_queued: None,
            work_mem: DEFAULT_WORK_MEM,
            max_txn_bytes: DEFAULT_MAX_TXN_BYTES,
            queue_timeout: Duration::from_millis(50),
            max_prepared: 256,
            stream: StreamConfig::default(),
        }
    }
}

/// `--work-mem` ka default: 64 MiB.
pub const DEFAULT_WORK_MEM: usize = 64 << 20;

/// `--max-txn-bytes` ka default: 64 MiB.
pub const DEFAULT_MAX_TXN_BYTES: usize = 64 << 20;

/// CPU cores x 4, kam se kam 8 (DB ka kaam CPU aur disk par tika hai; sainkdon saath chalane se sab dheeme hote hain).
pub fn default_max_inflight() -> usize {
    std::thread::available_parallelism()
        .map_or(8, |n| n.get().saturating_mul(4))
        .max(8)
}

/// Request ki class: kis gate se guzregi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Eventual read (ya cursor se padhna).
    Read,
    /// Baaki sab.
    Write,
}

impl ServiceConfig {
    // (chalne ki seema, queue ki seema) ek class ke liye.
    fn limits(&self, class: Class) -> (usize, usize) {
        let own = match class {
            Class::Read => self.max_inflight_reads,
            Class::Write => self.max_inflight_writes,
        };
        let running = own.unwrap_or(self.max_inflight).max(1);
        (
            running,
            self.max_queued.unwrap_or(running.saturating_mul(4)),
        )
    }

    /// Dono classes milakar ek saath kitne requests chal sakte hain (blocking thread pool isi se naapa jaata hai).
    pub fn total_inflight(&self) -> usize {
        self.limits(Class::Read)
            .0
            .saturating_add(self.limits(Class::Write).0)
    }
}

// Queue wait ka histogram: bucket `i` = [2^(i-1), 2^i) microsecond. 32 bucket ~ 35 minute tak.
const BUCKETS: usize = 32;

/// Gate ke counters ki tasveer (dono classes milakar).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GateStats {
    /// Abhi chal rahe requests.
    pub running: usize,
    /// Abhi queue mein.
    pub queued: usize,
    /// Ab tak BUSY diye gaye.
    pub rejected_busy: u64,
    /// Memory budget ke paas hone ki wajah se mana kiye gaye.
    pub rejected_memory: u64,
    /// Andar aaye requests ka queue wait, p50 (bucket ki upari seema, microsecond).
    pub queue_wait_p50_us: u64,
    /// Wahi p99.
    pub queue_wait_p99_us: u64,
}

// Ek class ka semaphore aur queue.
struct Lane {
    sem: Arc<Semaphore>,
    capacity: usize,
    queued: AtomicUsize,
    max_queued: usize,
}

impl Lane {
    fn new((capacity, max_queued): (usize, usize)) -> Self {
        Self {
            sem: Arc::new(Semaphore::new(capacity)),
            capacity,
            queued: AtomicUsize::new(0),
            max_queued,
        }
    }
}

// Queue mein ek jagah; drop par (permit mila, timeout, ya client chala gaya) chhoot jaati hai.
struct Queued<'a>(&'a AtomicUsize);

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Server ka darwaza: drain flag, andar ki requests ki ginti, do lanes.
pub struct Gate {
    draining: AtomicBool,
    inflight: AtomicUsize,
    idle: Notify,
    read: Lane,
    write: Lane,
    queue_timeout: Duration,
    rejected: AtomicU64,
    rejected_memory: AtomicU64,
    // Memory dabav ka sawaal (service lagata hai); `Some(wajah)` = naya kaam mat lo.
    pressure: OnceLock<Pressure>,
    waits: [AtomicU64; BUCKETS],
}

/// Memory dabav check: `Some(wajah)` = naye requests mana karo.
pub type Pressure = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// Request ke zinda rehne tak ka haq: semaphore permit + inflight ginti. Drop par dono wapas.
/// Blocking kaam ke closure mein move karo, taaki timeout ke baad bhi kaam khatam hone tak ginti rahe.
pub struct Admission {
    // `None` = lock holder (`admit_holder`): wo lane ki jagah nahi leta.
    _permit: Option<OwnedSemaphorePermit>,
    _inflight: InflightGuard,
}

impl std::fmt::Debug for Admission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Admission")
    }
}

struct InflightGuard(Arc<Gate>);

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if self.0.inflight.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}

impl Gate {
    /// Naya gate, `cfg` ki seemaon ke saath.
    pub fn new(cfg: &ServiceConfig) -> Arc<Self> {
        Arc::new(Self {
            draining: AtomicBool::new(false),
            inflight: AtomicUsize::new(0),
            idle: Notify::new(),
            read: Lane::new(cfg.limits(Class::Read)),
            write: Lane::new(cfg.limits(Class::Write)),
            queue_timeout: cfg.queue_timeout,
            rejected: AtomicU64::new(0),
            rejected_memory: AtomicU64::new(0),
            pressure: OnceLock::new(),
            waits: std::array::from_fn(|_| AtomicU64::new(0)),
        })
    }

    fn lane(&self, class: Class) -> &Lane {
        match class {
            Class::Read => &self.read,
            Class::Write => &self.write,
        }
    }

    /// Memory dabav check lagao (ek hi baar; doosri baar ignore).
    pub fn set_pressure_check(&self, check: Pressure) {
        let _ = self.pressure.set(check);
    }

    /// Request ko andar aane do, zaroorat ho to queue mein ruk kar. Drain mein `UNAVAILABLE`, memory budget ke paas
    /// `RESOURCE_EXHAUSTED`, queue bhari / timeout par BUSY (dekho module docs).
    pub async fn admit(self: &Arc<Self>, class: Class) -> Result<Admission, Status> {
        self.enter(class, true).await
    }

    /// Pehle se khuli transaction wali request: memory dabav se NAHI rokte, warna Commit/Rollback (jo memory chhodte
    /// hain) bhi atak jaate. Baaki niyam (drain, queue) wahi.
    pub async fn admit_existing(self: &Arc<Self>, class: Class) -> Result<Admission, Status> {
        self.enter(class, false).await
    }

    /// Row lock pakde hue session ki request (Day 42): lane ki seema aur queue se bahar. Warna saari jagah usi lock ke
    /// waiters ghere hote aur holder ka Commit kabhi andar nahi aata (sab lock timeout tak atke). Drain mein ginti wahi.
    pub fn admit_holder(self: &Arc<Self>) -> Result<Admission, Status> {
        self.inflight.fetch_add(1, Ordering::SeqCst);
        let guard = InflightGuard(Arc::clone(self));
        if self.draining.load(Ordering::SeqCst) {
            return Err(Status::unavailable("server band ho raha hai (drain)"));
        }
        Ok(Admission {
            _permit: None,
            _inflight: guard,
        })
    }

    async fn enter(self: &Arc<Self>, class: Class, shed: bool) -> Result<Admission, Status> {
        // Pehle ginti badhao, PHIR drain dekho: warna `start_drain` + `wait_idle` ke beech ek request ginti se bahar
        // phisal kar andar aa sakti thi.
        self.inflight.fetch_add(1, Ordering::SeqCst);
        let guard = InflightGuard(Arc::clone(self));
        if self.draining.load(Ordering::SeqCst) {
            return Err(Status::unavailable("server band ho raha hai (drain)"));
        }
        // Load shedding: queue mein lagne se PEHLE, taaki mana hone wali request jagah bhi na ghere.
        if shed {
            if let Some(why) = self.pressure.get().and_then(|check| check()) {
                return Err(self.out_of_memory(&why));
            }
        }
        let lane = self.lane(class);
        let asked = Instant::now();
        // Waiters hon to `try_acquire` unse aage nahi nikalta (semaphore FIFO hai).
        let permit = match Arc::clone(&lane.sem).try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                if lane.queued.fetch_add(1, Ordering::SeqCst) >= lane.max_queued {
                    lane.queued.fetch_sub(1, Ordering::SeqCst);
                    return Err(self.busy("queue bhari hai"));
                }
                let _place = Queued(&lane.queued);
                let wait = Arc::clone(&lane.sem).acquire_owned();
                match tokio::time::timeout(self.queue_timeout, wait).await {
                    Ok(Ok(permit)) => permit,
                    // Semaphore kabhi close nahi hota; timeout = BUSY.
                    _ => return Err(self.busy("queue mein waqt nikal gaya")),
                }
            }
        };
        self.record_wait(asked.elapsed());
        Ok(Admission {
            _permit: Some(permit),
            _inflight: guard,
        })
    }

    fn busy(&self, why: &str) -> Status {
        self.rejected.fetch_add(1, Ordering::Relaxed);
        let mut status = Status::resource_exhausted(format!("server BUSY: {why}"));
        let retry = u64::try_from(self.queue_timeout.as_millis())
            .unwrap_or(u64::MAX)
            .max(10);
        let meta = status.metadata_mut();
        meta.insert("retry-after-ms", MetadataValue::from(retry));
        meta.insert("wisedb-code", MetadataValue::from(ErrorCode::Busy as i32));
        status
    }

    // BUSY jaisa hi (retry-after), par code `RESOURCE_EXHAUSTED`: wajah memory hai, queue nahi.
    fn out_of_memory(&self, why: &str) -> Status {
        self.rejected_memory.fetch_add(1, Ordering::Relaxed);
        let mut status = Status::resource_exhausted(format!("resource_exhausted: {why}"));
        let meta = status.metadata_mut();
        meta.insert("retry-after-ms", MetadataValue::from(1000_u64));
        meta.insert(
            "wisedb-code",
            MetadataValue::from(ErrorCode::ResourceExhausted as i32),
        );
        status
    }

    fn record_wait(&self, waited: Duration) {
        let us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
        let bucket = (u64::BITS - us.leading_zeros()) as usize;
        self.waits[bucket.min(BUCKETS - 1)].fetch_add(1, Ordering::Relaxed);
    }

    // `p` (0..1) wala bucket: uski upari seema microsecond mein.
    fn percentile(&self, p: f64) -> u64 {
        let counts: Vec<u64> = self
            .waits
            .iter()
            .map(|b| b.load(Ordering::Relaxed))
            .collect();
        let total: u64 = counts.iter().sum();
        let target = (total as f64 * p).ceil() as u64;
        let mut seen = 0;
        for (i, c) in counts.iter().enumerate() {
            seen += c;
            if seen >= target && total > 0 {
                return (1u64 << i) - 1;
            }
        }
        0
    }

    /// Counters ki tasveer (monitoring).
    pub fn stats(&self) -> GateStats {
        let mut out = GateStats {
            rejected_busy: self.rejected.load(Ordering::Relaxed),
            rejected_memory: self.rejected_memory.load(Ordering::Relaxed),
            queue_wait_p50_us: self.percentile(0.50),
            queue_wait_p99_us: self.percentile(0.99),
            ..GateStats::default()
        };
        for lane in [&self.read, &self.write] {
            out.running += lane.capacity - lane.sem.available_permits().min(lane.capacity);
            out.queued += lane.queued.load(Ordering::SeqCst);
        }
        out
    }

    /// Naye requests mana karna shuru.
    pub fn start_drain(&self) {
        self.draining.store(true, Ordering::SeqCst);
    }

    /// Drain shuru ho chuka?
    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }

    /// Abhi kitne requests andar hain (chalte + queue mein).
    pub fn inflight(&self) -> usize {
        self.inflight.load(Ordering::SeqCst)
    }

    /// Jab tak koi request andar hai ruko (call karne waala `timeout` se bahar kaat sakta hai).
    pub async fn wait_idle(&self) {
        loop {
            // `notified()` pehle banao, phir ginti dekho: beech mein notify aaye to chhoot nahi.
            let notified = self.idle.notified();
            if self.inflight() == 0 {
                return;
            }
            notified.await;
        }
    }
}
