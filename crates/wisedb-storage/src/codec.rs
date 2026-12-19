//! Binary format padhne ke chhote, surakshit helpers (WAL aur SSTable dono use karte hain).
//!
//! Disk se aaya data bharose ke laayak nahi hota (adhoora ya kharab ho sakta hai), isliye
//! har padhai pehle check karti hai ki bytes bache hain, aur kabhi panic nahi karti.

use bytes::Bytes;

use crate::error::{Result, StorageError};

/// 4 bytes ko little-endian `u32` padhta hai. Caller guarantee karta hai ki `b` mein kam se kam 4 bytes hain.
pub(crate) fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// 8 bytes ko little-endian `u64` padhta hai. Caller guarantee karta hai ki `b` mein kam se kam 8 bytes hain.
pub(crate) fn le_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Bytes ke upar ek cursor: har padhai bounds check karti hai, kam bytes hon to `Corruption`.
pub(crate) struct Reader<'a> {
    // Poora buffer.
    buf: &'a [u8],
    // Ab tak kitna padh liya.
    pos: usize,
}

impl<'a> Reader<'a> {
    /// Buffer ki shuruaat par cursor.
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// Agle `n` bytes deta hai, ya `Corruption` agar itne bache hi nahi.
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        // checked_add: bahut bada `n` ho to overflow par panic na ho.
        let end = self
            .pos
            .checked_add(n)
            .filter(|&end| end <= self.buf.len())
            .ok_or_else(|| StorageError::Corruption("data adhoora hai".into()))?;
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    /// Ek byte.
    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// Little-endian `u32`.
    pub(crate) fn u32(&mut self) -> Result<u32> {
        Ok(le_u32(self.take(4)?))
    }

    /// Little-endian `u64`.
    pub(crate) fn u64(&mut self) -> Result<u64> {
        Ok(le_u64(self.take(8)?))
    }

    /// Length-prefixed bytes: pehle `u32` length, phir utne bytes (borrowed, copy nahi).
    pub(crate) fn len_prefixed(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }

    /// Length-prefixed bytes ki apni copy (`Bytes`).
    pub(crate) fn bytes(&mut self) -> Result<Bytes> {
        Ok(Bytes::copy_from_slice(self.len_prefixed()?))
    }

    /// Kitne bytes abhi padhne bache hain.
    pub(crate) fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Poora buffer padh liya gaya ya kuch bacha hua hai?
    pub(crate) fn is_done(&self) -> bool {
        self.pos == self.buf.len()
    }
}
