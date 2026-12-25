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

use bytes::Bytes;

use crate::error::Result;
use crate::memtable::Entry;

/// Ek compaction ke dauran entries par faisla.
pub trait CompactionSession {
    /// `true` = entry output mein rakho, `false` = hata do. Entries sorted key order mein aati hain.
    fn keep(&mut self, key: &[u8], entry: &Entry) -> Result<bool>;

    /// `keep` ka bada roop (Day 41): entry ko badal bhi sakte hain (merge fold). Jo output mein jaana hai `out` mein daalo,
    /// sorted order mein. Default: `keep` poochho, haan ho to entry waisi hi.
    fn process(&mut self, key: &[u8], entry: Entry, out: &mut Vec<(Bytes, Entry)>) -> Result<()> {
        // Purane filters ko kuch badalna nahi padta.
        if self.keep(key, &entry)? {
            out.push((Bytes::copy_from_slice(key), entry));
        }
        Ok(())
    }

    /// `process`, leveled compaction ke liye (Day 47): `bottommost = false` ka matlab neeche ki kisi level mein is
    /// logical key (`expand_range(key, key)`) ka purana data ho sakta hai. Tab jo entry hatti hai uski jagah tombstone
    /// jaana chahiye, warna neeche ki purani value "zinda" ho jaayegi. Compaction isi method ko bulata hai.
    ///
    /// Default: `process` chalao; neeche data ho aur kuch na nikle to tombstone. Apna `process` entries **rokne** wala
    /// filter isko bhi khud likhe.
    fn process_leveled(
        &mut self,
        key: &[u8],
        entry: Entry,
        bottommost: bool,
        out: &mut Vec<(Bytes, Entry)>,
    ) -> Result<()> {
        // Pehle se tombstone: filter se poochhne ki zaroorat nahi.
        if matches!(entry, Entry::Delete) {
            if !bottommost {
                out.push((Bytes::copy_from_slice(key), Entry::Delete));
            }
            return Ok(());
        }
        let before = out.len();
        self.process(key, entry, out)?;
        // Filter ne entry hataayi, par neeche purani value ho sakti hai.
        if !bottommost && out.len() == before {
            out.push((Bytes::copy_from_slice(key), Entry::Delete));
        }
        Ok(())
    }

    /// Is session ne kitni expire ho chuki (TTL) entries hataayi / tombstone banayi (Day 51 metrics).
    fn expired_dropped(&self) -> u64 {
        // Default: filter TTL jaanta hi nahi.
        0
    }

    /// Stream khatam: koi roki hui entry ho to `out` mein daalo.
    fn finish(&mut self, _out: &mut Vec<(Bytes, Entry)>) -> Result<()> {
        // Default: kuch roka hi nahi.
        Ok(())
    }
}

/// Ek entry ki kism, SSTable properties ke liye (Day 51).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntryClass {
    /// Ye delete marker hai (storage ya MVCC tombstone).
    pub tombstone: bool,
    /// Kab expire hoti hai (unix seconds); 0 = kabhi nahi.
    pub expire_at: u64,
}

impl EntryClass {
    /// Sirf storage-level nazar: `Delete` = tombstone, baaki sab aam data.
    pub fn of(entry: &Entry) -> Self {
        // Upar ki layer na ho to TTL ka koi matlab nahi.
        Self {
            tombstone: matches!(entry, Entry::Delete),
            expire_at: 0,
        }
    }
}

/// Compaction ke niyam jo upar ki layer deti hai.
pub trait CompactionFilter: Send + Sync {
    /// Compaction ki range `[lo, hi]` ko failao taaki boundary par kisi logical key ke versions na bichdein.
    fn expand_range(&self, lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>);

    /// Naye compaction ke liye session.
    fn begin(&self) -> Box<dyn CompactionSession>;

    /// Entry tombstone hai ya TTL wali (Day 51). Default: sirf storage tombstone.
    fn classify(&self, _key: &[u8], entry: &Entry) -> EntryClass {
        // Value ka format upar ki layer jaanti hai, storage nahi.
        EntryClass::of(entry)
    }

    /// Is waqt tak (unix seconds) expire hua data ab kisi reader ko nahi dikhega. Default 0 = TTL nahi.
    fn expiry_horizon(&self) -> u64 {
        0
    }
}
