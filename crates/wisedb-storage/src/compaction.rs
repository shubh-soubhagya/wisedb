//! Compaction picker: "abhi kaunsi tables ko kis level mein merge karna hai" ka faisla, merge karne wale code se alag.
//!
//! KYON alag: Day 49-50 (table/column family ke hisaab se strategy) sirf naya [`CompactionPicker`] likhega; merge,
//! manifest aur state swap (db.rs) wahi rahenge. Day 49-50: size-tiered aur time-window picker.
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

use crate::family::CompactionStrategy;
use crate::sstable::TableProperties;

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
    /// Data kitna naya hai (bada = naya). Size-tiered / time-window mein same age wali files ek hi "run" hain.
    pub age: u64,
    /// Data disk par kab aaya (unix seconds): time window isi se.
    pub time: u64,
    /// Kul entries (Day 51).
    pub entries: u64,
    /// Tombstone / TTL ki ginti.
    pub props: TableProperties,
    /// Ye file kab bani (ya Db khulne par kab kholi): tombstone compaction ki umar isi se.
    pub created: u64,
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
    /// Abhi ka waqt (unix seconds): time window band hui ya nahi.
    pub now: u64,
}

/// Picker ka faisla.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompactionJob {
    /// Input table ids (kisi bhi order mein; executor level aur order khud lagata hai).
    pub inputs: Vec<u64>,
    /// Output kis level mein jaaye.
    pub output_level: u32,
    /// Kitna zaroori (bada pehle). Saari families ke jobs isi se compare hote hain.
    pub score: f64,
    /// Job ki kism.
    pub kind: JobKind,
}

/// Job kyun bana (Day 51).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobKind {
    /// Aam merge.
    Merge,
    /// Tombstone ratio zyada: wahi merge, bas alag ginti (aur round-robin pointer nahi hilta).
    Tombstone,
    /// Poori file expire ho chuki: bina padhe hata do.
    Drop,
}

/// "Kya compact karna hai" ka niyam.
pub(crate) trait CompactionPicker: Send + Sync {
    /// Koi kaam ho to job, warna `None`.
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob>;

    /// `input.full` ke saare jobs. Default: ek hi job; time-window har window ka alag deta hai.
    fn pick_full(&self, input: &PickInput<'_>) -> Vec<CompactionJob> {
        self.pick(input).into_iter().collect()
    }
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
    fn busiest_level(&self, input: &PickInput<'_>) -> Option<(usize, f64)> {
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
        best
    }

    /// Source level `n` se job: kaunsi files, aur n+1 ki kaunsi overlap wali.
    pub(crate) fn job_for(&self, input: &PickInput<'_>, n: usize) -> Option<CompactionJob> {
        let level = input.levels.get(n)?;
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
        Self::push_down(input, n, source)
    }

    // `source` (level `n`) + level n+1 ki overlap wali files.
    fn push_down(
        input: &PickInput<'_>,
        n: usize,
        source: Vec<&TableMeta<'_>>,
    ) -> Option<CompactionJob> {
        let next = input.levels.get(n + 1)?;
        if source.is_empty() {
            return None;
        }
        let below = close_over(next, Vec::new(), &source, input.expand);
        Some(CompactionJob {
            inputs: source.iter().chain(&below).map(|t| t.id).collect(),
            output_level: u32::try_from(n + 1).ok()?,
            score: 1.0,
            kind: JobKind::Merge,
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
                score: 1.0,
                kind: JobKind::Merge,
            });
        }
        if input.force {
            // `Db::compact`: sirf L0 -> L1; gehri levels background ka kaam hain.
            return self.job_for(input, 0);
        }
        let (level, score) = self.busiest_level(input)?;
        Some(CompactionJob {
            score,
            ..self.job_for(input, level)?
        })
    }
}

/// Size-tiered ke niyam (Cassandra STCS / RocksDB universal jaisa).
pub(crate) const MIN_THRESHOLD: usize = 4;
// Ek job mein zyada se zyada itne runs.
const MAX_THRESHOLD: usize = 32;
// "Milta-julta size": bucket ke average ka 0.5x se 1.5x.
const BUCKET_LOW: f64 = 0.5;
const BUCKET_HIGH: f64 = 1.5;

/// Ek sorted run: same age wali files (aapas mein overlap nahi).
#[derive(Clone, Debug)]
pub(crate) struct Run {
    /// Run ki files.
    pub ids: Vec<u64>,
    /// Kul bytes.
    pub bytes: u64,
    /// Sabse naya data kab aaya (unix seconds).
    pub time: u64,
}

/// L0 ki files (naye pehle) ko runs mein baanto.
pub(crate) fn runs_of(tables: &[TableMeta<'_>]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut last_age = None;
    for t in tables {
        match runs.last_mut() {
            Some(run) if last_age == Some(t.age) => {
                run.ids.push(t.id);
                run.bytes += t.bytes;
                run.time = run.time.max(t.time);
            }
            _ => runs.push(Run {
                ids: vec![t.id],
                bytes: t.bytes,
                time: t.time,
            }),
        }
        last_age = Some(t.age);
    }
    runs
}

// Lagataar runs ki ek job (output L0 mein hi).
fn merge_runs(runs: &[Run], score: f64) -> CompactionJob {
    CompactionJob {
        inputs: runs.iter().flat_map(|r| r.ids.iter().copied()).collect(),
        output_level: 0,
        score,
        kind: JobKind::Merge,
    }
}

// Size-tiered ka faisla. Sirf **lagataar** (age mein pados wale) runs: beech ka run chhod kar merge karte to purana data
// naye ke upar aa jaata. `max_runs` paar ho aur koi bucket na bane to sabse sasta lagataar hissa, taaki runs ki ginti
// bina seema na badhe.
fn tiered(runs: &[Run], max_runs: usize) -> Option<CompactionJob> {
    // Sabse chhote average wala bucket (sabse sasta, aur chhote runs hi read ko sabse zyada kharab karte hain).
    let mut best: Option<(f64, usize, usize)> = None;
    for start in 0..runs.len() {
        let mut total = runs[start].bytes as f64;
        let mut end = start + 1;
        while end < runs.len() && end - start < MAX_THRESHOLD {
            let avg = total / (end - start) as f64;
            let size = runs[end].bytes as f64;
            if size < avg * BUCKET_LOW || size > avg * BUCKET_HIGH {
                break;
            }
            total += size;
            end += 1;
        }
        let avg = total / (end - start) as f64;
        if end - start >= MIN_THRESHOLD && best.is_none_or(|(a, _, _)| avg < a) {
            best = Some((avg, start, end));
        }
    }
    if let Some((_, start, end)) = best {
        let score = (end - start) as f64 / MIN_THRESHOLD as f64;
        return Some(merge_runs(&runs[start..end], score.max(1.0)));
    }
    if runs.len() <= max_runs.max(MIN_THRESHOLD) {
        return None;
    }
    let start = (0..=runs.len() - MIN_THRESHOLD).min_by_key(|&i| {
        runs[i..i + MIN_THRESHOLD]
            .iter()
            .map(|r| r.bytes)
            .sum::<u64>()
    })?;
    let score = runs.len() as f64 / max_runs.max(MIN_THRESHOLD) as f64;
    Some(merge_runs(&runs[start..start + MIN_THRESHOLD], score))
}

/// Size-tiered picker: saari files L0 mein.
#[derive(Debug)]
pub(crate) struct SizeTieredPicker {
    /// Itne se zyada runs hon to bucket na bane tab bhi merge.
    pub max_runs: usize,
}

impl CompactionPicker for SizeTieredPicker {
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob> {
        let runs = runs_of(input.levels.first()?);
        if input.full {
            return (!runs.is_empty()).then(|| merge_runs(&runs, 1.0));
        }
        tiered(&runs, self.max_runs)
    }
}

/// Time-window picker: ek window ke runs hi aapas mein merge hote hain.
#[derive(Debug)]
pub(crate) struct TimeWindowPicker {
    /// Window ki lambai (seconds, 0 nahi).
    pub window_secs: u64,
    /// Abhi wali window mein size-tiered ki seema.
    pub max_runs: usize,
}

impl TimeWindowPicker {
    /// Runs ko window ke hisaab se lagataar tukdon mein: (window number, runs).
    pub(crate) fn windows<'r>(&self, runs: &'r [Run]) -> Vec<(u64, &'r [Run])> {
        let window = |r: &Run| r.time / self.window_secs.max(1);
        runs.chunk_by(|a, b| window(a) == window(b))
            .map(|chunk| (window(&chunk[0]), chunk))
            .collect()
    }
}

impl CompactionPicker for TimeWindowPicker {
    fn pick(&self, input: &PickInput<'_>) -> Option<CompactionJob> {
        let runs = runs_of(input.levels.first()?);
        let current = input.now / self.window_secs.max(1);
        let windows = self.windows(&runs);
        // Band window: saare runs ek mein. Purani windows pehle (list mein aakhri).
        // Sabse naye tukde ke alawa sab band maane jaate hain: ghadi peeche gayi ho to bhi runs jamte nahi rehte.
        for (i, (window, chunk)) in windows.iter().enumerate().rev() {
            if (i > 0 || *window < current) && chunk.len() > 1 {
                let score = 1.0 + chunk.len() as f64 / MIN_THRESHOLD as f64;
                return Some(merge_runs(chunk, score));
            }
        }
        // Khuli window: size-tiered.
        let (window, chunk) = windows.first()?;
        (*window >= current)
            .then(|| tiered(chunk, self.max_runs))
            .flatten()
    }

    fn pick_full(&self, input: &PickInput<'_>) -> Vec<CompactionJob> {
        let runs = runs_of(input.levels.first().map_or(&[][..], |l| &l[..]));
        // Full compaction bhi window ki deewar nahi todti.
        self.windows(&runs)
            .iter()
            .map(|(_, chunk)| merge_runs(chunk, 1.0))
            .collect()
    }
}

/// Tombstone / TTL wale niyam (Day 51). Strategy ke picker ke saath chalte hain, unki jagah nahi.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ExpiryRule {
    /// Tombstone + expired entries itne percent se **zyada** hon to file compact ho (0 = band).
    pub ratio_percent: u32,
    /// File itne seconds se **zyada** purani ho tabhi (abhi bani file baar-baar na ghoome).
    pub min_age_secs: u64,
    /// Is waqt tak expire hua data kisi reader ko nahi dikhta.
    pub horizon: u64,
}

// Do tables ki (filter se failayi) range takraati hai?
fn overlaps(a: &TableMeta<'_>, b: &TableMeta<'_>, expand: &ExpandRange<'_>) -> bool {
    let (lo, hi) = expand(a.first, a.last);
    b.last >= &lo[..] && b.first <= &hi[..]
}

/// Poori dead files: har entry expired TTL ya tombstone, **aur** neeche (purana) koi data nahi jo upar aa jaaye. Aise
/// mein koi reader in files se kuch nahi dekh sakta, to bina padhe hata sakte hain (time-window mein yahi "poori purani
/// window hatao" hai).
pub(crate) fn drop_job(input: &PickInput<'_>, rule: ExpiryRule) -> Option<CompactionJob> {
    let dead = |t: &TableMeta<'_>| {
        // TTL wali entry kam se kam ek: sirf tombstone wali files aam compaction ka kaam.
        t.props.expiring > 0
            && t.props.expiring + t.props.tombstones >= t.entries
            && t.props.max_expire_at <= rule.horizon
    };
    // Sabse purane se naya: L(last) .. L1, phir L0 ulta (L0 newest pehle hai).
    let oldest_first = input.levels.iter().skip(1).rev().flatten().chain(
        input
            .levels
            .first()
            .into_iter()
            .flat_map(|l| l.iter().rev()),
    );
    // `kept` = ab tak ki (purani) tables jo rehni hain.
    let mut kept: Vec<&TableMeta<'_>> = Vec::new();
    let mut inputs = Vec::new();
    for t in oldest_first {
        if dead(t) && !kept.iter().any(|k| overlaps(t, k, input.expand)) {
            inputs.push(t.id);
        } else {
            kept.push(t);
        }
    }
    (!inputs.is_empty()).then_some(CompactionJob {
        inputs,
        output_level: 0,
        // Muft ka kaam: sabse pehle.
        score: f64::MAX,
        kind: JobKind::Drop,
    })
}

// Tombstone + expired ka percent, agar file rule par khari utarti hai.
fn heavy(t: &TableMeta<'_>, rule: ExpiryRule, now: u64) -> Option<u64> {
    let dead = t.props.tombstones + t.props.expired_estimate(rule.horizon);
    let heavy = rule.ratio_percent > 0
        && dead.saturating_mul(100) > t.entries.saturating_mul(u64::from(rule.ratio_percent))
        && now.saturating_sub(t.created) > rule.min_age_secs;
    heavy.then(|| dead.saturating_mul(100) / t.entries.max(1))
}

/// Tombstone-heavy file ki compaction, score ka intezaar kiye bina.
///
/// Leveled: file ke neeche kisi level mein data na ho to wahin dobara likho (bottommost, tombstone hat jaate hain);
/// warna agli level mein dhakelo (aakhir mein neeche pahunch kar hat-te hain). Universal: wo run; uske neeche overlap
/// ho to saare purane runs bhi (time-window: sirf usi window ke).
pub(crate) fn tombstone_job(
    input: &PickInput<'_>,
    strategy: CompactionStrategy,
    rule: ExpiryRule,
) -> Option<CompactionJob> {
    // Sabse zyada ratio wali file.
    let (level, table) = input
        .levels
        .iter()
        .enumerate()
        .flat_map(|(n, l)| l.iter().map(move |t| (n, t)))
        .filter_map(|(n, t)| heavy(t, rule, input.now).map(|ratio| (ratio, n, t)))
        .max_by_key(|&(ratio, n, t)| (ratio, n, t.id))
        .map(|(_, n, t)| (n, t))?;
    let job = match strategy {
        CompactionStrategy::Leveled if level == 0 => {
            // L0 ki files aapas mein overlap karti hain: aam L0 -> L1 job.
            let source: Vec<&TableMeta<'_>> = input.levels[0].iter().collect();
            LeveledPicker::push_down(input, 0, source)?
        }
        CompactionStrategy::Leveled => {
            let source = close_over(&input.levels[level], vec![table], &[], input.expand);
            let (lo, hi) = range_of(&source)?;
            let (lo, hi) = (input.expand)(lo, hi);
            let data_below = input.levels[level + 1..]
                .iter()
                .flatten()
                .any(|t| t.last >= &lo[..] && t.first <= &hi[..]);
            if data_below {
                LeveledPicker::push_down(input, level, source)?
            } else {
                CompactionJob {
                    inputs: source.iter().map(|t| t.id).collect(),
                    output_level: u32::try_from(level).ok()?,
                    score: 0.0,
                    kind: JobKind::Merge,
                }
            }
        }
        _ => universal_tombstone_job(input, strategy, table.id)?,
    };
    Some(CompactionJob {
        // Bhari levels (score > 1) pehle.
        score: 0.5,
        kind: JobKind::Tombstone,
        ..job
    })
}

fn universal_tombstone_job(
    input: &PickInput<'_>,
    strategy: CompactionStrategy,
    id: u64,
) -> Option<CompactionJob> {
    let l0 = input.levels.first()?;
    let runs = runs_of(l0);
    let at = runs.iter().position(|r| r.ids.contains(&id))?;
    // Is run se purani koi table iski range ko chhooti hai?
    let older_overlaps = |upto: usize| {
        let chosen: Vec<&TableMeta<'_>> = l0
            .iter()
            .filter(|t| runs[at..upto].iter().any(|r| r.ids.contains(&t.id)))
            .collect();
        l0.iter()
            .filter(|t| runs[upto..].iter().any(|r| r.ids.contains(&t.id)))
            .any(|t| chosen.iter().any(|c| overlaps(c, t, input.expand)))
    };
    // Akela run kaafi ho to utna hi.
    let mut end = at + 1;
    if older_overlaps(end) {
        end = match strategy {
            CompactionStrategy::TimeWindow { window_secs } => {
                let window = |r: &Run| r.time / window_secs.max(1);
                at + runs[at..]
                    .iter()
                    .take_while(|r| window(r) == window(&runs[at]))
                    .count()
            }
            _ => runs.len(),
        };
        // Window ke bahar bhi overlap: dobara likhne se tombstone nahi hatenge, bekaar mehnat.
        if older_overlaps(end) {
            return None;
        }
    }
    Some(merge_runs(&runs[at..end], 0.0))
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
            age: id,
            time: 0,
            entries: 0,
            props: TableProperties::default(),
            created: 0,
        }
    }

    // Universal ke test ke liye: (id, age, time, bytes).
    fn run(id: u64, age: u64, time: u64, bytes: u64) -> TableMeta<'static> {
        TableMeta {
            id,
            first: b"a",
            last: b"z",
            bytes,
            age,
            time,
            entries: 0,
            props: TableProperties::default(),
            created: 0,
        }
    }

    fn universal<'a>(
        l0: Vec<TableMeta<'a>>,
        full: bool,
        now: u64,
        pointers: &'a BTreeMap<u32, Vec<u8>>,
    ) -> PickInput<'a> {
        PickInput {
            levels: vec![l0],
            force: false,
            full,
            expand: &same,
            pointers,
            now,
        }
    }

    // Size-tiered: 4 milte-julte lagataar runs; alag size wala bucket tod deta hai; seema paar par sabse sasta hissa.
    #[test]
    fn size_tiered_merges_contiguous_similar_runs() {
        let none = BTreeMap::new();
        let pick = |l0: Vec<TableMeta<'static>>, max_runs| {
            SizeTieredPicker { max_runs }
                .pick(&universal(l0, false, 0, &none))
                .map(|j| (j.inputs, j.output_level))
        };
        let three = vec![run(9, 9, 0, 10), run(8, 8, 0, 11), run(7, 7, 0, 9)];
        assert_eq!(pick(three.clone(), 24), None);
        let mut four = three.clone();
        four.push(run(6, 6, 0, 10));
        four.push(run(5, 5, 0, 1000));
        assert_eq!(pick(four, 24), Some((vec![9, 8, 7, 6], 0)));
        // Beech mein bada run: uske aar-paar merge nahi.
        let split = vec![
            run(9, 9, 0, 10),
            run(8, 8, 0, 10),
            run(7, 7, 0, 1000),
            run(6, 6, 0, 10),
            run(5, 5, 0, 10),
        ];
        assert_eq!(pick(split.clone(), 24), None);
        // Seema (4) paar: sabse kam bytes wale 4 lagataar.
        assert_eq!(pick(split, 4), Some((vec![9, 8, 7, 6], 0)));
        // Do files ek hi run (same age): run poora jaata hai.
        let two_files = vec![
            run(9, 9, 0, 5),
            run(10, 9, 0, 5),
            run(8, 8, 0, 10),
            run(7, 7, 0, 10),
            run(6, 6, 0, 10),
        ];
        assert_eq!(pick(two_files, 24), Some((vec![9, 10, 8, 7, 6], 0)));
    }

    // Time window: band window ke runs ek saath; alag windows kabhi nahi milte.
    #[test]
    fn time_window_never_mixes_windows() {
        let none = BTreeMap::new();
        let picker = TimeWindowPicker {
            window_secs: 100,
            max_runs: 24,
        };
        let l0 = vec![
            run(9, 9, 310, 10),
            run(8, 8, 220, 10),
            run(7, 7, 210, 10),
            run(6, 6, 120, 10),
            run(5, 5, 110, 10),
        ];
        // Sabse purani band window (100..200) pehle.
        let job = picker.pick(&universal(l0.clone(), false, 320, &none));
        assert_eq!(job.map(|j| j.inputs), Some(vec![6, 5]));
        let all: Vec<Vec<u64>> = picker
            .pick_full(&universal(l0.clone(), true, 320, &none))
            .into_iter()
            .map(|j| j.inputs)
            .collect();
        assert_eq!(all, vec![vec![9], vec![8, 7], vec![6, 5]]);
        // Har window mein ek hi run: kuch nahi (4+ runs ho kar bhi alag windows merge nahi).
        let apart: Vec<_> = (0..6).map(|i| run(i, 10 - i, 600 - i * 100, 10)).collect();
        assert_eq!(picker.pick(&universal(apart, false, 1000, &none)), None);
        // Khuli window mein size-tiered.
        let open: Vec<_> = (0..4).map(|i| run(i, 10 - i, 900, 10)).collect();
        let job = picker.pick(&universal(open, false, 950, &none));
        assert_eq!(job.map(|j| j.inputs), Some(vec![0, 1, 2, 3]));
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
                now: 0,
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
            now: 0,
        });
        // 1 ke saath 2 ("b"); 2 ka "c" L2 ki 4 aur 5 mein bhi; 3 ("d") upar hi rehta hai.
        assert_eq!(job.map(|j| j.inputs), Some(vec![1, 2, 4, 5]));
    }
}
