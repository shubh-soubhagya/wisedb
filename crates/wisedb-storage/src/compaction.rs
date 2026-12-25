//! Compaction picker: "abhi kaunsi tables ko kis level mein merge karna hai" ka faisla, merge karne wale code se alag.
//!
//! KYON alag: Day 49-50 (table/column family ke hisaab se strategy) sirf naya [`CompactionPicker`] likhega; merge,
//! manifest aur state swap (db.rs) wahi rahenge.
//!
//! # Levels (Day 47-48)
//! L0 = flush ki files (aapas mein overlap). L1.. = har level ki files key order mein, bina overlap. L1 ka lakshya
//! `l1_bytes`, har agla level `level_multiplier` guna.
//!
//! # Executor (db.rs) ki shartein, jo har picker ko maanni hain
//! - Ek hi user key ke liye upar ki level ka data neeche wali se **naya** rehna chahiye. Isliye:
//! - L0 se chune gaye tables **sabse purane** wale hon (bich ka/naya akela nahi).
//! - Chune hue data ki (filter se failayi hui) range ko chhoone wali koi table, source se output tak ki kisi level
//!   mein, bahar na rahe. Ek user key ke versions do files mein bante hon to dono saath jaati hain.

use std::collections::BTreeMap;

/// Ek SSTable ki wo jaankari jo picker ko chahiye.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TableMeta<'a> {
    /// File id.
    pub id: u64,
    /// Sabse chhoti key.
    pub first: &'a [u8],
    /// Sabse badi key.
    pub last: &'a [u8],
    /// File ka size bytes mein (level ka score isi se).
    pub bytes: u64,
}

/// `[lo, hi]` -> faili hui range.
pub(crate) type ExpandRange<'a> = dyn Fn(&[u8], &[u8]) -> (Vec<u8>, Vec<u8>) + 'a;

/// Picker ko diya jaane wala input.
pub(crate) struct PickInput<'a> {
    /// `levels[0]` = L0 (newest pehle), `levels[n]` = Ln (key order mein). Kam se kam 2 levels.
    pub levels: Vec<Vec<TableMeta<'a>>>,
    /// L0 ko trigger ka intezaar kiye bina L1 mein daalo (`Db::compact`).
    pub force: bool,
    /// Saari levels ki saari tables dobara likho (`Db::compact_all`).
    pub full: bool,
    /// Range ko failane ka niyam (compaction filter): ek logical key ke saare versions ek compaction mein aayein.
    pub expand: &'a ExpandRange<'a>,
    /// Level -> pichhli compaction ki aakhri key (round-robin).
    pub pointers: &'a BTreeMap<u32, Vec<u8>>,
}

/// Picker ka faisla.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompactionJob {
    /// Input table ids (kisi bhi order mein; executor level aur order khud lagata hai).
    pub inputs: Vec<u64>,
    /// Output kis level mein jaaye.
    pub output_level: u32,
}

/// "Kya compact karna hai" ka niyam.
pub(crate) trait CompactionPicker: Send + Sync {
    /// Koi kaam ho to job, warna `None`.
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob>;
}

/// Leveled compaction: sabse bada score (> 1) wali level se kaam.
#[derive(Debug)]
pub(crate) struct LeveledPicker {
    /// L0 ka score = tables / trigger.
    pub l0_trigger: usize,
    /// L1 ka lakshya size.
    pub l1_bytes: u64,
    /// Har agla level itne guna bada.
    pub multiplier: u64,
    /// Kul levels (L0 samet); aakhri level ka koi lakshya nahi (usse neeche kuch nahi).
    pub max_levels: usize,
}

// Chuni hui tables ki (first, last) range; khaali list par `None`.
fn range_of<'a>(tables: &[&TableMeta<'a>]) -> Option<(&'a [u8], &'a [u8])> {
    let lo = tables.iter().map(|t| t.first).min()?;
    let hi = tables.iter().map(|t| t.last).max()?;
    Some((lo, hi))
}

// `level` ki `chosen` tables mein wo sab jodo jo (chosen + `base`) ki faili range ko chhooti hain, jab tak badlav ruke.
fn close_over<'t, 'a>(
    level: &'t [TableMeta<'a>],
    mut chosen: Vec<&'t TableMeta<'a>>,
    base: &[&TableMeta<'a>],
    expand: &ExpandRange<'_>,
) -> Vec<&'t TableMeta<'a>> {
    loop {
        let all: Vec<&TableMeta<'a>> = base.iter().copied().chain(chosen.iter().copied()).collect();
        let Some((lo, hi)) = range_of(&all) else {
            return chosen;
        };
        let (lo, hi) = expand(lo, hi);
        // Range dono taraf inclusive.
        let next: Vec<&TableMeta<'a>> = level
            .iter()
            .filter(|t| t.last >= &lo[..] && t.first <= &hi[..])
            .collect();
        // Set sirf badh sakta hai (chosen ki range hamesha andar hai), isliye ginti barabar = ruk gaya.
        if next.len() <= chosen.len() {
            return chosen;
        }
        chosen = next;
    }
}

impl LeveledPicker {
    /// Level `n >= 1` ka lakshya size.
    pub(crate) fn target_bytes(&self, level: usize) -> u64 {
        let power = u32::try_from(level.saturating_sub(1)).unwrap_or(u32::MAX);
        // Overflow par sabse bada (yaani "kabhi bhara nahi").
        self.l1_bytes
            .saturating_mul(self.multiplier.saturating_pow(power))
    }

    // Kis level se uthana hai: sabse bada score jo 1 se upar ho (barabari par upar wali level).
    fn busiest_level(&self, input: &PickInput<'_>) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        // Aakhri configured level (aur uske neeche bachi purani levels) se kuch neeche nahi jaata.
        let last = self
            .max_levels
            .saturating_sub(1)
            .min(input.levels.len() - 1);
        for (n, level) in input.levels.iter().enumerate().take(last) {
            let score = if n == 0 {
                level.len() as f64 / self.l0_trigger as f64
            } else {
                let bytes: u64 = level.iter().map(|t| t.bytes).sum();
                bytes as f64 / self.target_bytes(n) as f64
            };
            if score > 1.0 && best.is_none_or(|(_, s)| score > s) {
                best = Some((n, score));
            }
        }
        best.map(|(n, _)| n)
    }

    /// Source level `n` se job: kaunsi files, aur n+1 ki kaunsi overlap wali.
    pub(crate) fn job_for(&self, input: &PickInput<'_>, n: usize) -> Option<CompactionJob> {
        let level = input.levels.get(n)?;
        let next = input.levels.get(n + 1)?;
        let source: Vec<&TableMeta<'_>> = if n == 0 {
            // L0 ki files aapas mein overlap karti hain: saari saath.
            level.iter().collect()
        } else {
            // Round-robin: pointer ke baad wali pehli file, khatam ho to shuru se.
            let pointer = input.pointers.get(&u32::try_from(n).ok()?);
            let seed = level
                .iter()
                .find(|t| pointer.is_none_or(|p| t.last > &p[..]))
                .or_else(|| level.first())?;
            close_over(level, vec![seed], &[], input.expand)
        };
        if source.is_empty() {
            return None;
        }
        let below = close_over(next, Vec::new(), &source, input.expand);
        Some(CompactionJob {
            inputs: source.iter().chain(&below).map(|t| t.id).collect(),
            output_level: u32::try_from(n + 1).ok()?,
        })
    }
}

impl CompactionPicker for LeveledPicker {
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob> {
        if input.full {
            // Sab kuch sabse gehri bhari level (kam se kam L1) mein.
            let deepest = input.levels.iter().rposition(|l| !l.is_empty())?.max(1);
            return Some(CompactionJob {
                inputs: input.levels.iter().flatten().map(|t| t.id).collect(),
                output_level: u32::try_from(deepest).ok()?,
            });
        }
        if input.force {
            // `Db::compact`: sirf L0 -> L1; gehri levels background ka kaam hain.
            return self.job_for(input, 0);
        }
        self.job_for(input, self.busiest_level(input)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t<'a>(id: u64, first: &'a str, last: &'a str, bytes: u64) -> TableMeta<'a> {
        TableMeta {
            id,
            first: first.as_bytes(),
            last: last.as_bytes(),
            bytes,
        }
    }

    fn same(lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>) {
        (lo.to_vec(), hi.to_vec())
    }

    // Pehla byte hi "user key" hai: us akshar ke saare versions ek group.
    fn by_letter(lo: &[u8], hi: &[u8]) -> (Vec<u8>, Vec<u8>) {
        (vec![lo[0]], vec![hi[0], 0xFF])
    }

    fn picker() -> LeveledPicker {
        LeveledPicker {
            l0_trigger: 2,
            l1_bytes: 10,
            multiplier: 10,
            max_levels: 4,
        }
    }

    fn pick(
        levels: Vec<Vec<TableMeta<'_>>>,
        force: bool,
        full: bool,
        pointers: &BTreeMap<u32, Vec<u8>>,
    ) -> Option<(Vec<u64>, u32)> {
        picker()
            .pick(&PickInput {
                levels,
                force,
                full,
                expand: &same,
                pointers,
            })
            .map(|j| (j.inputs, j.output_level))
    }

    // Trigger tak kuch nahi; upar jaate hi saari L0 + sirf overlapping L1. `force` aur `full`.
    #[test]
    fn l0_job_takes_all_l0_and_only_overlapping_l1() {
        let none = BTreeMap::new();
        let l1 = || vec![t(1, "a", "c", 1), t(2, "d", "f", 1), t(3, "x", "z", 1)];
        let two = vec![t(5, "e", "g", 1), t(4, "d", "e", 1)];
        assert_eq!(pick(vec![two.clone(), l1()], false, false, &none), None);
        let mut three = two;
        three.push(t(0, "b", "b", 1));
        assert_eq!(
            pick(vec![three, l1()], false, false, &none),
            Some((vec![5, 4, 0, 1, 2], 1))
        );
        let one = vec![t(5, "e", "g", 1)];
        assert_eq!(
            pick(vec![one, l1()], true, false, &none),
            Some((vec![5, 2], 1))
        );
        assert_eq!(pick(vec![vec![], l1()], true, false, &none), None);
        // full: sab, sabse gehri level mein.
        assert_eq!(
            pick(
                vec![vec![], l1(), vec![t(9, "a", "b", 1)]],
                true,
                true,
                &none
            ),
            Some((vec![1, 2, 3, 9], 2))
        );
        assert_eq!(pick(vec![vec![], vec![]], true, true, &none), None);
    }

    // Sabse bada score wali level; L1 -> L2 mein ek file, round-robin pointer ke baad wali.
    #[test]
    fn highest_score_wins_and_files_rotate() {
        let levels = || {
            vec![
                vec![t(1, "a", "z", 1); 3],
                vec![t(2, "a", "c", 20), t(3, "d", "f", 20), t(4, "g", "i", 20)],
                vec![t(5, "b", "e", 1), t(6, "h", "h", 1)],
            ]
        };
        // L0 score 1.5, L1 score 6.
        let mut pointers = BTreeMap::new();
        assert_eq!(
            pick(levels(), false, false, &pointers),
            Some((vec![2, 5], 2))
        );
        pointers.insert(1, b"c".to_vec());
        assert_eq!(
            pick(levels(), false, false, &pointers),
            Some((vec![3, 5], 2))
        );
        pointers.insert(1, b"f".to_vec());
        assert_eq!(
            pick(levels(), false, false, &pointers),
            Some((vec![4, 6], 2))
        );
        // Aakhri key ke baad: shuru se.
        pointers.insert(1, b"i".to_vec());
        assert_eq!(
            pick(levels(), false, false, &pointers),
            Some((vec![2, 5], 2))
        );
    }

    // Lakshya 10x badhta hai, aur aakhri configured level se kuch nahi uthta.
    #[test]
    fn targets_grow_and_the_last_level_never_overflows() {
        assert_eq!([1, 2, 3].map(|n| picker().target_bytes(n)), [10, 100, 1000]);
        let none = BTreeMap::new();
        let full_bottom = vec![vec![], vec![], vec![], vec![t(1, "a", "b", 1 << 40)]];
        assert_eq!(pick(full_bottom, false, false, &none), None);
        let l2_over = vec![vec![], vec![], vec![t(1, "a", "b", 101)], vec![]];
        assert_eq!(pick(l2_over, false, false, &none), Some((vec![1], 3)));
    }

    // Ek user key ke versions do files mein bante hon to dono saath, source aur output dono level mein.
    #[test]
    fn inputs_are_closed_over_logical_keys() {
        let none = BTreeMap::new();
        let levels = vec![
            vec![],
            vec![
                t(1, "a1", "b1", 20),
                t(2, "b2", "c1", 20),
                t(3, "d1", "d2", 20),
            ],
            vec![
                t(4, "c2", "c3", 1),
                t(5, "c4", "e1", 1),
                t(6, "f1", "f2", 1),
            ],
        ];
        let job = picker().pick(&PickInput {
            levels,
            force: false,
            full: false,
            expand: &by_letter,
            pointers: &none,
        });
        // 1 ke saath 2 ("b"); 2 ka "c" L2 ki 4 aur 5 mein bhi; 3 ("d") upar hi rehta hai.
        assert_eq!(job.map(|j| j.inputs), Some(vec![1, 2, 4, 5]));
    }
}
