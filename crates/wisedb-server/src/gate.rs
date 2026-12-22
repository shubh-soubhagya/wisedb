//! Admission control + drain: kaun si requests andar aayein, aur band hote waqt kya ho.
//!
//! - **Concurrency limit:** ek global `Semaphore` (max in-flight `Execute`). Limit par request queue mein nahi rakhi
//!   jaati, turant `RESOURCE_EXHAUSTED` (queue lambi hoti to latency badhti aur memory bharti, aur client ko pata nahi chalta).
//! - **Drain:** `start_drain()` ke baad naye `Execute` turant `UNAVAILABLE` paate hain (client dusre node par ja sakta hai),
//!   chalte hue requests poore hone diye jaate hain (`wait_idle`).
//! - Raft RPC is gate se NAHI guzarte: consensus ko client load se bhookha nahi rakhna, aur drain ke dauran bhi
//!   peers ko jawab chahiye jab tak server band na ho.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tonic::Status;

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
    /// Ek saath chalte `Execute` ki adhiktam ginti.
    pub max_inflight: usize,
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
            max_inflight: 256,
            max_prepared: 256,
            stream: StreamConfig::default(),
        }
    }
}

/// Server ka darwaza: drain flag, chalte requests ki ginti, concurrency semaphore.
pub struct Gate {
    draining: AtomicBool,
    inflight: AtomicUsize,
    idle: Notify,
    sem: Arc<Semaphore>,
}

/// Request ke zinda rehne tak ka haq: semaphore permit + inflight ginti. Drop par dono wapas.
/// Blocking kaam ke closure mein move karo, taaki timeout ke baad bhi kaam khatam hone tak ginti rahe.
pub struct Admission {
    _permit: OwnedSemaphorePermit,
    _inflight: InflightGuard,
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
    /// Naya gate, `max_inflight` ek saath requests tak.
    pub fn new(max_inflight: usize) -> Arc<Self> {
        Arc::new(Self {
            draining: AtomicBool::new(false),
            inflight: AtomicUsize::new(0),
            idle: Notify::new(),
            sem: Arc::new(Semaphore::new(max_inflight.max(1))),
        })
    }

    /// Request ko andar aane do. Drain mein `UNAVAILABLE`, bhare hue par `RESOURCE_EXHAUSTED`.
    pub fn admit(self: &Arc<Self>) -> Result<Admission, Status> {
        // Pehle ginti badhao, PHIR drain dekho: warna `start_drain` + `wait_idle` ke beech ek request ginti se bahar
        // phisal kar andar aa sakti thi.
        self.inflight.fetch_add(1, Ordering::SeqCst);
        let guard = InflightGuard(Arc::clone(self));
        if self.draining.load(Ordering::SeqCst) {
            return Err(Status::unavailable("server band ho raha hai (drain)"));
        }
        match Arc::clone(&self.sem).try_acquire_owned() {
            Ok(permit) => Ok(Admission {
                _permit: permit,
                _inflight: guard,
            }),
            Err(_) => Err(Status::resource_exhausted(
                "server bahut vyast hai (max in-flight requests)",
            )),
        }
    }

    /// Naye requests mana karna shuru.
    pub fn start_drain(&self) {
        self.draining.store(true, Ordering::SeqCst);
    }

    /// Drain shuru ho chuka?
    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }

    /// Abhi kitne requests chal rahe hain.
    pub fn inflight(&self) -> usize {
        self.inflight.load(Ordering::SeqCst)
    }

    /// Jab tak koi request chal raha hai ruko (call karne waala `timeout` se bahar kaat sakta hai).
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
