//! Day 66: jab `CREATE INDEX` vector column par bina type ke aaye to kaunsa ANN index bane (decision 0066).
//!
//! Faisla sirf memory par hai, Day 58-65 ke naap se (`docs/vector-research.md`):
//! HNSW + sq8 (rerank x4) recall mein f32 ke barabar, database ke andar tez, aur aadhi se kam RAM. Wo budget mein na
//! aaye to DiskANN (RAM mein sirf PQ codes). IVF khud nahi chunte: RAM f32 HNSW jitni hi lagti hai.

use crate::schema::{HnswSettings, Quantization};

// HNSW mein vector ke alawa har node ka kharcha (links, pk naksha): 128d par 305 - 128, 1536d par 1718 - 1536.
const HNSW_OVERHEAD: u64 = 177;
// Table banne ke baad badhti hai: itne guna rows ki jagah dekh kar chuno.
const GROWTH: u64 = 2;

/// HNSW + sq8 ki RAM (bytes) `rows` vectors ke liye.
pub fn hnsw_sq8_bytes(rows: u64, dim: usize) -> u64 {
    rows.saturating_mul(dim as u64 + HNSW_OVERHEAD)
}

/// Auto-select: `rows` abhi ki ginti, `free` = memory budget mein bachi jagah (`None` = koi seema nahi).
pub fn auto_ann_settings(rows: u64, dim: usize, free: Option<u64>) -> HnswSettings {
    let need = hnsw_sq8_bytes(rows.saturating_mul(GROWTH), dim);
    if free.is_some_and(|f| need > f) {
        HnswSettings {
            disk_ann: true,
            ..HnswSettings::default()
        }
    } else {
        HnswSettings {
            quantization: Quantization::Sq8,
            ..HnswSettings::default()
        }
    }
}

/// `EXPLAIN` ke liye index ka naam.
pub fn ann_name(settings: Option<&HnswSettings>) -> &'static str {
    match settings {
        None => "Flat",
        Some(s) if s.disk_ann => "DiskANN",
        Some(s) if s.ivf.is_some() => "IVF",
        Some(s) => match s.quantization {
            Quantization::None => "HNSW",
            Quantization::Sq8 => "HNSW+sq8",
            Quantization::Pq => "HNSW+pq",
            Quantization::Binary => "HNSW+binary",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_budget_decides_between_hnsw_and_disk() {
        // Bina budget: hamesha sq8 HNSW, khaali table par bhi.
        for rows in [0, 1_000, 100_000_000] {
            let s = auto_ann_settings(rows, 128, None);
            assert_eq!(ann_name(Some(&s)), "HNSW+sq8");
        }
        // 1M x 128d, do guna badhne tak: 610 MB.
        let need = 2_000_000 * (128 + HNSW_OVERHEAD);
        let fits = auto_ann_settings(1_000_000, 128, Some(need));
        assert_eq!(ann_name(Some(&fits)), "HNSW+sq8");
        let tight = auto_ann_settings(1_000_000, 128, Some(need - 1));
        assert_eq!(ann_name(Some(&tight)), "DiskANN");
    }

    #[test]
    fn estimate_matches_the_measured_sizes() {
        assert_eq!(hnsw_sq8_bytes(1, 128), 305);
        assert_eq!(hnsw_sq8_bytes(1, 1536), 1713);
        assert_eq!(hnsw_sq8_bytes(u64::MAX, 1536), u64::MAX);
    }
}
