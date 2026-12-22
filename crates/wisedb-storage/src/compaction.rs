//! Compaction picker: "abhi kaunsi tables ko kis level mein merge karna hai" ka faisla, merge karne wale code se alag.
//!
//! KYON alag: Day 47-48 (leveled L0..L6) aur Day 49-50 (table/column family ke hisaab se strategy) sirf naya
//! [`CompactionPicker`] likhenge; merge, manifest aur state swap (db.rs) wahi rahenge.
//!
//! # Executor (db.rs) ki shartein, jo har picker ko maanni hain
//! - L0 se chune gaye tables **sabse purane** wale hon (bich ka/naya akela nahi): reads L0 ko L1 se pehle dekhte hain,
//!   to naya data neeche bhej kar purana upar chhodne se purani value "jeet" jaati.
//! - Inputs ki key range ko chhoone wali har L1 table bhi inputs mein ho (L1 non-overlapping rehni chahiye).

/// Ek SSTable ki wo jaankari jo picker ko chahiye.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TableMeta<'a> {
    /// File id.
    pub id: u64,
    /// Sabse chhoti key.
    pub first: &'a [u8],
    /// Sabse badi key.
    pub last: &'a [u8],
    /// File ka size bytes mein (leveled picker ka score isi se banega).
    #[allow(dead_code)] // Day 47 ka leveled picker padhega; L0 picker ko sirf ginti chahiye.
    pub bytes: u64,
}

/// `[lo, hi]` -> faili hui range.
pub(crate) type ExpandRange<'a> = dyn Fn(&[u8], &[u8]) -> (Vec<u8>, Vec<u8>) + 'a;

/// Picker ko diya jaane wala input.
pub(crate) struct PickInput<'a> {
    /// `levels[0]` = L0 (newest pehle), `levels[1]` = L1 (key order mein).
    pub levels: Vec<Vec<TableMeta<'a>>>,
    /// Trigger ka intezaar mat karo (`Db::compact`).
    pub force: bool,
    /// Saari tables dobara likho, L0 khaali ho tab bhi (`Db::compact_all`).
    pub full: bool,
    /// Range ko failane ka niyam (compaction filter): ek logical key ke saare versions ek compaction mein aayein.
    pub expand: &'a ExpandRange<'a>,
}

/// Picker ka faisla.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompactionJob {
    /// Input table ids (kisi bhi order mein; executor newest-pehle khud lagata hai).
    pub inputs: Vec<u64>,
    /// Output kis level mein jaaye.
    pub output_level: u32,
}

/// "Kya compact karna hai" ka niyam.
pub(crate) trait CompactionPicker: Send + Sync {
    /// Koi kaam ho to job, warna `None`.
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob>;
}

/// Aaj ka niyam: L0 ki saari tables + unse overlap karti L1 tables -> L1.
#[derive(Debug)]
pub(crate) struct L0Picker {
    /// L0 mein itne se **zyada** tables hon tab compaction.
    pub trigger: usize,
}

impl CompactionPicker for L0Picker {
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob> {
        // Levels na diye hon to khaali maano.
        let empty = Vec::new();
        let l0 = input.levels.first().unwrap_or(&empty);
        let l1 = input.levels.get(1).unwrap_or(&empty);
        // Kaam hai ya nahi: `full` mein L1 akeli bhi kaafi hai.
        if input.full && l0.is_empty() {
            if l1.is_empty() {
                return None;
            }
        } else if l0.is_empty() || (!input.force && l0.len() <= self.trigger) {
            return None;
        }
        // L0 ki combined key range.
        let lo = l0.iter().map(|t| t.first).min();
        let hi = l0.iter().map(|t| t.last).max();
        // Filter laga ho to range failao (expand mein wahi niyam hai).
        let range = lo.zip(hi).map(|(lo, hi)| (input.expand)(lo, hi));
        // Overlapping L1 tables (range dono taraf inclusive); `full` mein saari.
        let overlapping = l1.iter().filter(|t| {
            input.full
                || range
                    .as_ref()
                    .is_some_and(|(lo, hi)| t.last >= &lo[..] && t.first <= &hi[..])
        });
        Some(CompactionJob {
            inputs: l0.iter().chain(overlapping).map(|t| t.id).collect(),
            output_level: 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t<'a>(id: u64, first: &'a str, last: &'a str) -> TableMeta<'a> {
        TableMeta {
            id,
            first: first.as_bytes(),
            last: last.as_bytes(),
            bytes: 1,
        }
    }

    fn same(lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>) {
        (lo.to_vec(), hi.to_vec())
    }

    // Trigger tak kuch nahi; upar jaate hi saari L0 + sirf overlapping L1.
    #[test]
    fn picks_all_l0_and_only_overlapping_l1() {
        let picker = L0Picker { trigger: 2 };
        let l1 = vec![t(1, "a", "c"), t(2, "d", "f"), t(3, "x", "z")];
        let mut input = PickInput {
            levels: vec![vec![t(5, "e", "g"), t(4, "d", "e")], l1],
            force: false,
            full: false,
            expand: &same,
        };
        assert_eq!(picker.pick(&input), None);
        input.levels[0].push(t(0, "b", "b"));
        assert_eq!(
            picker.pick(&input).map(|j| j.inputs),
            Some(vec![5, 4, 0, 1, 2])
        );
        // force: trigger se kam par bhi.
        input.levels[0].truncate(1);
        input.force = true;
        assert_eq!(picker.pick(&input).map(|j| j.inputs), Some(vec![5, 2]));
        // full: saari L1, L0 khaali ho tab bhi.
        input.levels[0].clear();
        assert_eq!(picker.pick(&input), None);
        input.full = true;
        assert_eq!(picker.pick(&input).map(|j| j.inputs), Some(vec![1, 2, 3]));
    }
}
