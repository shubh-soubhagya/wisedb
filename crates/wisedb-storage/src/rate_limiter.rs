//! Token bucket rate limiter: compaction ka disk I/O itne bytes/sec se aage na jaaye.
//!
//! KYON: compaction background ka kaam hai; bina limit ke wo poora disk bandwidth kha jaati hai aur usi waqt
//! foreground reads/WAL fsync dheeme ho jaate hain.
//!
//! # Kaise
//! Bucket mein har second `rate` tokens (bytes) aate hain, zyada se zyada `burst` (100 ms ka hissa) jama hote hain.
//! Kharch karne par balance **minus** mein ja sakta hai (udhaar); utni der so jaate hain jitne mein udhaar chukta ho.
//! Isse `burst` se badi request bhi kabhi atakti nahi, aur lamba average `rate` hi rehta hai.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

// Sona kitne tukdon mein: shutdown itni der mein dikh jaata hai.
const SLEEP_SLICE: Duration = Duration::from_millis(20);

#[derive(Debug)]
struct Bucket {
    // Abhi ke tokens (minus = udhaar).
    tokens: f64,
    // Pichhli baar kab bhara.
    last: Instant,
}

/// Bytes/sec ki limit. Kai threads ek hi limiter baant sakte hain.
#[derive(Debug)]
pub(crate) struct RateLimiter {
    // Bytes per second; 0 = koi limit nahi.
    rate: u64,
    // Zyada se zyada jama tokens.
    burst: u64,
    bucket: Mutex<Bucket>,
}

impl RateLimiter {
    /// `rate` bytes/sec (0 = band).
    pub(crate) fn new(rate: u64) -> Self {
        // 100 ms jitna burst, kam se kam 1 byte.
        let burst = (rate / 10).max(1);
        Self {
            rate,
            burst,
            bucket: Mutex::new(Bucket {
                tokens: burst as f64,
                last: Instant::now(),
            }),
        }
    }

    /// Ek baar mein kitne bytes ka hisaab maangna theek hai (chhoti rate par chhote tukde, taaki lambi neend na ho).
    pub(crate) fn chunk(&self) -> u64 {
        if self.rate == 0 {
            u64::MAX
        } else {
            self.burst.min(64 * 1024)
        }
    }

    // `bytes` kharch karo aur batao kitna rukna hai. Time bahar se aata hai, isliye test bina sleep ke ho sakta hai.
    fn reserve(&self, bytes: u64, now: Instant) -> Duration {
        if self.rate == 0 {
            return Duration::ZERO;
        }
        let mut b = self.bucket.lock().unwrap_or_else(PoisonError::into_inner);
        // Beete waqt ke tokens jodo, burst se upar nahi.
        let earned = now.saturating_duration_since(b.last).as_secs_f64() * self.rate as f64;
        b.tokens = (b.tokens + earned).min(self.burst as f64);
        b.last = b.last.max(now);
        b.tokens -= bytes as f64;
        if b.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-b.tokens / self.rate as f64)
        }
    }

    /// `bytes` ka I/O karne ki ijazat lo (zaroorat ho to so kar). Return: kitna ruke.
    /// `cancel` true ho jaaye (Db band) to turant laut aata hai.
    pub(crate) fn acquire(&self, bytes: u64, cancel: &AtomicBool) -> Duration {
        let wait = self.reserve(bytes, Instant::now());
        if wait.is_zero() {
            return wait;
        }
        let started = Instant::now();
        while !cancel.load(Ordering::SeqCst) {
            let left = wait.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(SLEEP_SLICE));
        }
        started.elapsed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ghadi haath se: burst muft, uske baad bilkul rate ke hisaab se intezaar, aur khaali waqt mein bharta hai.
    #[test]
    fn bucket_math_follows_the_rate() {
        let limiter = RateLimiter::new(1000); // burst = 100
        let t0 = limiter.bucket.lock().unwrap().last;
        assert_eq!(limiter.reserve(100, t0), Duration::ZERO);
        // 500 bytes udhaar -> 0.5 s.
        assert_eq!(limiter.reserve(500, t0), Duration::from_millis(500));
        // 0.5 s baad udhaar chukta: agle 100 bytes -> 0.1 s.
        let t1 = t0 + Duration::from_millis(500);
        assert_eq!(limiter.reserve(100, t1), Duration::from_millis(100));
        // Bahut der khaali: sirf burst jama hota hai, poora waqt nahi.
        let t2 = t0 + Duration::from_secs(60);
        assert_eq!(limiter.reserve(100, t2), Duration::ZERO);
        assert_eq!(limiter.reserve(100, t2), Duration::from_millis(100));
    }

    // Rate 0 = koi limit nahi; cancel hone par lamba intezaar toot jaata hai.
    #[test]
    fn zero_rate_and_cancel_never_block() {
        let off = RateLimiter::new(0);
        let cancel = AtomicBool::new(false);
        assert_eq!(off.acquire(u64::MAX, &cancel), Duration::ZERO);
        let slow = RateLimiter::new(1);
        cancel.store(true, Ordering::SeqCst);
        // 1000 s ka udhaar, par cancel set hai.
        assert!(slow.acquire(1000, &cancel) < Duration::from_secs(5));
    }
}
