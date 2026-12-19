//! Compaction filter: compaction ke dauran upar ki layer (jaise MVCC) ko entries hatane ka mauka.
//!
//! `Db` khud nahi jaanta ki keys ke andar versions hain. MVCC layer yahan apna niyam lagati hai
//! ("watermark se purane versions hata do"), bina `Db` ko MVCC sikhaye.
//!
//! # Zimmedari ka batwara
//! - `expand_range`: compaction ki key range ko aisa failao ki ek logical key ke **saare** versions ek hi
//!   compaction mein aayein. Warna kisi version ko hatane ka faisla adhoora dekh kar hota (jaise purane Put
//!   ke bina tombstone hata dena, jisse purana Put wapas zinda ho jaata).
//! - `begin`: har compaction ke liye naya `CompactionSession`, jo merge ke sorted stream ki har entry par `keep` batata hai.

use crate::error::Result;
use crate::memtable::Entry;

/// Ek compaction ke dauran entries par faisla.
pub trait CompactionSession {
    /// `true` = entry output mein rakho, `false` = hata do. Entries sorted key order mein aati hain.
    fn keep(&mut self, key: &[u8], entry: &Entry) -> Result<bool>;
}

/// Compaction ke niyam jo upar ki layer deti hai.
pub trait CompactionFilter: Send + Sync {
    /// Compaction ki range `[lo, hi]` ko failao taaki boundary par kisi logical key ke versions na bichdein.
    fn expand_range(&self, lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>);

    /// Naye compaction ke liye session.
    fn begin(&self) -> Box<dyn CompactionSession>;
}
