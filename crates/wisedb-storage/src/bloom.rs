//! Bloom filter: "ye key is SSTable mein **shayad** hai, ya **pakka nahi** hai" batata hai.
//!
//! KYON: key dhoondhne ke liye disk ka block padhna mehenga hai. Zyadatar lookups un keys ke hote
//! hain jo is file mein hain hi nahi. Bloom filter RAM mein rehta hai aur "nahi hai" ka jawab
//! disk chhue bina de deta hai.
//!
//! - "Nahi hai" kabhi galat nahi hota (koi false negative nahi).
//! - "Shayad hai" kabhi galat ho sakta hai (false positive), tab bas ek block extra padhna padta hai.
//!
//! # Kaise kaam karta hai
//! Ek bit vector hai. Har key ke liye `k` alag jagah ke bits `1` kiye jaate hain. Lookup mein agar
//! un `k` bits mein se koi bhi `0` ho, to key pakka kabhi nahi daali gayi.
//! `k` jagahein ek hi 64-bit hash se nikalte hain (double hashing: `h1 + i * h2`), isliye har key
//! ke liye sirf ek baar hash karna padta hai.
//!
//! # Disk format
//! `k (1B) | bit vector bytes`. `k = 0` ka matlab "filter nahi hai" (har key par "shayad hai").

use xxhash_rust::xxh3::xxh3_64;

use crate::error::{Result, StorageError};

/// `k` (hash functions ki ginti) ki upar ki seema. Isse zyada se faayda nahi, bas time jaata hai.
const MAX_K: u8 = 30;
/// `bits_per_key` ki upar ki seema (galat bade input se memory na phate).
const MAX_BITS_PER_KEY: usize = 64;
/// Filter ke bits ka kam se kam size, chhoti table mein bhi filter kaam kare.
const MIN_BITS: usize = 64;

/// Key ka 64-bit hash.
///
/// xxh3 isliye ki iska output spec se tay hai aur kabhi nahi badalta. Rust ka `DefaultHasher`
/// version ke saath badal sakta hai, aur disk par likhe filter ke liye hash stable hona zaroori hai.
pub(crate) fn key_hash(key: &[u8]) -> u64 {
    xxh3_64(key)
}

/// Bloom filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bloom {
    // Bit vector (bytes mein). Khaali ho to filter "band" hai.
    bits: Vec<u8>,
    // Har key ke liye kitne bits set hote hain. 0 = filter band, hamesha "shayad hai".
    k: u8,
}

impl Bloom {
    /// Aisa filter jo kabhi "nahi hai" nahi kehta (filter band).
    pub fn disabled() -> Self {
        Self {
            bits: Vec::new(),
            k: 0,
        }
    }

    /// Keys ke hashes se filter banata hai.
    ///
    /// `bits_per_key` jitna bada, false positive utna kam: 10 par ~1%, 15 par ~0.1%.
    /// `bits_per_key == 0` ya khaali `hashes` par filter band rehta hai.
    pub fn build(hashes: &[u64], bits_per_key: usize) -> Self {
        if hashes.is_empty() || bits_per_key == 0 {
            return Self::disabled();
        }
        let bits_per_key = bits_per_key.min(MAX_BITS_PER_KEY);
        // Optimal k = bits_per_key * ln(2) ~ 0.69 * bits_per_key.
        let k = ((bits_per_key as f64 * 0.69) as usize).clamp(1, MAX_K as usize) as u8;
        // Kul bits, bytes mein round up; saturating_mul se overflow par bhi panic nahi.
        let nbits = hashes.len().saturating_mul(bits_per_key).max(MIN_BITS);
        let nbytes = nbits.div_ceil(8);
        let mut bloom = Self {
            bits: vec![0u8; nbytes],
            k,
        };
        for &h in hashes {
            bloom.insert(h);
        }
        bloom
    }

    // Ek hash ke `k` bits set karo.
    fn insert(&mut self, hash: u64) {
        let nbits = self.bits.len() as u64 * 8;
        for pos in Self::positions(hash, self.k, nbits) {
            self.bits[(pos / 8) as usize] |= 1 << (pos % 8);
        }
    }

    // Ek hash ke `k` bit-positions (double hashing).
    fn positions(hash: u64, k: u8, nbits: u64) -> impl Iterator<Item = u64> {
        let h1 = hash;
        // `| 1` se step kabhi 0 nahi hota, warna saare k probes ek hi bit par girte.
        let h2 = hash.rotate_left(32) | 1;
        (0..k as u64).map(move |i| h1.wrapping_add(h2.wrapping_mul(i)) % nbits)
    }

    /// `true` agar filter band hai (kuch filter nahi karta).
    pub fn is_disabled(&self) -> bool {
        self.k == 0 || self.bits.is_empty()
    }

    /// `false` = key pakka is filter mein nahi daali gayi. `true` = shayad daali gayi thi.
    pub fn may_contain(&self, hash: u64) -> bool {
        // Band filter kuch nahi jaanta, isliye hamesha "shayad".
        if self.k == 0 || self.bits.is_empty() {
            return true;
        }
        let nbits = self.bits.len() as u64 * 8;
        Self::positions(hash, self.k, nbits)
            .all(|pos| self.bits[(pos / 8) as usize] & (1 << (pos % 8)) != 0)
    }

    /// Disk format ke bytes: `k | bits`.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(1 + self.bits.len());
        out.push(self.k);
        out.extend_from_slice(&self.bits);
        out
    }

    /// `encode` ke bytes se filter banata hai. Galat/khaali bytes par `Corruption`.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let Some((&k, bits)) = bytes.split_first() else {
            return Err(StorageError::Corruption("bloom block khaali hai".into()));
        };
        if k > MAX_K {
            return Err(StorageError::Corruption(format!("bloom k = {k} galat hai")));
        }
        // k > 0 ho to bit vector chahiye, warna `% 0` jaisi gadbad hogi.
        if k > 0 && bits.is_empty() {
            return Err(StorageError::Corruption(
                "bloom filter mein bits nahi hain".into(),
            ));
        }
        Ok(Self {
            bits: bits.to_vec(),
            k,
        })
    }

    /// Filter ka size bytes mein (bit vector).
    pub fn size_bytes(&self) -> usize {
        self.bits.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test ke liye keys ke hashes.
    fn hashes(prefix: &str, n: usize) -> Vec<u64> {
        (0..n)
            .map(|i| key_hash(format!("{prefix}{i:08}").as_bytes()))
            .collect()
    }

    // Jo keys daali, wo hamesha milni chahiye (koi false negative nahi).
    #[test]
    fn no_false_negatives() {
        let present = hashes("key", 100_000);
        let bloom = Bloom::build(&present, 10);
        assert!(present.iter().all(|&h| bloom.may_contain(h)));
    }

    // Plan ka checkpoint: 100k absent keys par false positive 2% se kam.
    #[test]
    fn false_positive_rate_under_two_percent() {
        let bloom = Bloom::build(&hashes("key", 100_000), 10);
        let absent = hashes("absent", 100_000);
        let fp = absent.iter().filter(|&&h| bloom.may_contain(h)).count();
        let rate = fp as f64 / absent.len() as f64;
        assert!(rate < 0.02, "false positive rate {rate}");
        // 10 bits/key par ~0.8% expected; itna kam nahi hona chahiye ki filter bekaar ho.
        assert!(rate > 0.0001, "filter shayad kuch nahi kar raha: {rate}");
    }

    // Zyada bits_per_key se false positive aur kam.
    #[test]
    fn more_bits_means_fewer_false_positives() {
        let present = hashes("key", 20_000);
        let absent = hashes("absent", 50_000);
        let rate = |bpk| {
            let bloom = Bloom::build(&present, bpk);
            absent.iter().filter(|&&h| bloom.may_contain(h)).count()
        };
        assert!(rate(16) < rate(6));
    }

    // Band filter (0 bits) aur khaali keys: hamesha "shayad".
    #[test]
    fn disabled_filter_always_says_maybe() {
        let present = hashes("key", 10);
        for bloom in [
            Bloom::build(&present, 0),
            Bloom::build(&[], 10),
            Bloom::disabled(),
        ] {
            assert!(bloom.may_contain(123));
            assert!(bloom.may_contain(u64::MAX));
        }
    }

    // Ek hi key aur bahut chhoti table: MIN_BITS ki wajah se filter phir bhi kaam kare.
    #[test]
    fn tiny_filters_work() {
        let bloom = Bloom::build(&hashes("only", 1), 10);
        assert!(bloom.may_contain(key_hash(b"only00000000")));
        // Saare 64 bits mein se chand hi set hain, isliye bahut si keys "nahi hai" kahengi.
        let misses = (0..1000)
            .filter(|i| !bloom.may_contain(key_hash(format!("zzz{i}").as_bytes())))
            .count();
        assert!(misses > 500, "misses = {misses}");
    }

    // encode -> decode wahi filter de.
    #[test]
    fn encode_decode_roundtrip() {
        let bloom = Bloom::build(&hashes("key", 1000), 10);
        assert_eq!(Bloom::decode(&bloom.encode()).unwrap(), bloom);
        let off = Bloom::disabled();
        assert_eq!(Bloom::decode(&off.encode()).unwrap(), off);
    }

    // Kharab bytes par error, panic nahi.
    #[test]
    fn decode_rejects_garbage() {
        assert!(Bloom::decode(&[]).is_err());
        // k bahut bada.
        assert!(Bloom::decode(&[200, 1, 2, 3]).is_err());
        // k > 0 par bits nahi.
        assert!(Bloom::decode(&[7]).is_err());
    }

    // bits_per_key ka bahut bada value memory na phaade.
    #[test]
    fn huge_bits_per_key_is_capped() {
        let bloom = Bloom::build(&hashes("key", 10), usize::MAX);
        assert!(bloom.size_bytes() <= 10 * MAX_BITS_PER_KEY / 8 + 8);
    }

    // Hash ka output pakka rehna chahiye: disk par likhe filter ke liye zaroori hai.
    // (xxh3_64 ka known value; ye badla to purani SSTable files ka filter galat ho jaayega.)
    #[test]
    fn key_hash_is_stable() {
        assert_eq!(key_hash(b""), 0x2D06_8005_38D3_94C2);
    }
}
