//! Engine trait: storage ka common interface. Upar ki layers sirf isi se baat karengi.

use bytes::Bytes;

use crate::batch::WriteBatch;
use crate::error::Result;

/// Key ka type: cheap-clone bytes.
pub type Key = Bytes;
/// Value ka type: cheap-clone bytes.
pub type Value = Bytes;

/// Ek storage engine ka interface.
///
/// Saare methods `&self` lete hain aur trait `Send + Sync` hai, isliye ek engine
/// ko `Arc` mein rakh kar kai threads se use kiya ja sakta hai.
pub trait Engine: Send + Sync {
    /// `key` par `value` likhta hai (purani value overwrite).
    fn put(&self, key: Key, value: Value) -> Result<()>;

    /// `key` ki value lautata hai; key na ho ya delete ho chuki ho to `None`.
    fn get(&self, key: &[u8]) -> Result<Option<Value>>;

    /// `key` ko delete karta hai.
    fn delete(&self, key: Key) -> Result<()>;

    /// `start` (inclusive) se `end` (exclusive) tak ke live (delete na hue) key-value jode, sorted order mein.
    ///
    /// Box<dyn Iterator> isliye ki alag engines ke iterator ke type alag hote hain
    /// aur trait object tabhi bana sakte hain jab return type ek hi ho.
    fn scan(&self, start: &[u8], end: &[u8])
        -> Result<Box<dyn Iterator<Item = (Key, Value)> + '_>>;

    /// Batch ke saare operations ek unit ki tarah apply karta hai.
    fn write_batch(&self, batch: WriteBatch) -> Result<()>;
}

// Compile-time check: agar kisi din Engine "dyn compatible" na rahe (jaise generic method
// jod diya), to ye function compile nahi hoga aur hume turant pata chal jaayega.
fn _engine_is_dyn_compatible(_: &dyn Engine) {}
