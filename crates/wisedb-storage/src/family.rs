//! Column families (Day 49-50): ek hi shared WAL, par har family ka apna MemTable, SSTables aur compaction.
//!
//! # Key -> family (routing)
//! Family **key prefix** se tay hoti hai: route table "prefix -> family id" manifest mein pakki hai. Jo key kisi route
//! se nahi milti wo default family (0) ki hai. Isliye WAL record ka format badla hi nahi (cf id key se nikalta hai), aur
//! upar ki layers (txn, Raft, model) ko family ka pata rakhne ki zaroorat nahi.
//!
//! Ye tabhi sahi hai jab route **sirf khaali prefix** par bane aur data rehte kabhi na badle (`Db::declare_family`
//! yahi jaanchta hai).

/// Default family ki id: jis key ka koi route nahi wo yahan.
pub(crate) const DEFAULT_FAMILY: u32 = 0;

/// Ek column family ki compaction strategy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionStrategy {
    /// L0..L6 (Day 47-48): read / update zyada ho to (read aur space amplification kam). Default.
    #[default]
    Leveled,
    /// Milte-julte size ke 4+ runs merge: write zyada ho to (write amplification kam).
    SizeTiered,
    /// Time window ke andar size-tiered; band window ek run. Time-series / log data ke liye.
    TimeWindow {
        /// Window ki lambai (seconds). 0 = `DbOptions::twcs_window_secs`.
        window_secs: u64,
    },
}

// Manifest mein strategy ka tag byte (disk format: kabhi mat badlo).
const TAG_LEVELED: u8 = 0;
const TAG_SIZE_TIERED: u8 = 1;
const TAG_TIME_WINDOW: u8 = 2;

impl CompactionStrategy {
    // Manifest ke liye (tag, window).
    pub(crate) fn to_parts(self) -> (u8, u64) {
        match self {
            Self::Leveled => (TAG_LEVELED, 0),
            Self::SizeTiered => (TAG_SIZE_TIERED, 0),
            Self::TimeWindow { window_secs } => (TAG_TIME_WINDOW, window_secs),
        }
    }

    // Ulta. Anjaana tag ya 0 window = `None` (kharab manifest).
    pub(crate) fn from_parts(tag: u8, window_secs: u64) -> Option<Self> {
        match tag {
            TAG_LEVELED => Some(Self::Leveled),
            TAG_SIZE_TIERED => Some(Self::SizeTiered),
            TAG_TIME_WINDOW if window_secs > 0 => Some(Self::TimeWindow { window_secs }),
            _ => None,
        }
    }

    // Leveled ke alawa sab "universal": saari files L0 mein, age ke order mein sorted runs.
    pub(crate) fn is_leveled(self) -> bool {
        self == Self::Leveled
    }
}

/// Ek family ke numbers (metrics). Counters process restart par 0 se.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FamilyStats {
    /// Family id (0 = default).
    pub id: u32,
    /// Compaction strategy.
    pub strategy: CompactionStrategy,
    /// Har level ke file ids (`[0]` = L0; size-tiered / time-window mein sab kuch yahin, naye pehle).
    pub level_table_ids: Vec<Vec<u64>>,
    /// Har level ka size (bytes).
    pub level_bytes: Vec<u64>,
    /// Active MemTable ke bytes.
    pub memtable_bytes: usize,
    /// Flush ka intezaar karte frozen MemTables.
    pub immutable_memtables: usize,
    /// Flush ne is family mein kitne bytes likhe.
    pub flush_bytes_written: u64,
    /// Compaction ne is family mein kitne bytes likhe.
    pub compaction_bytes_written: u64,
    /// Kitni compactions chali.
    pub compactions: u64,
    /// Abhi compaction ke intezaar mein pade bytes (andaaza).
    pub pending_compaction_bytes: u64,
    /// "Asli data" ka andaaza: leveled mein sabse gehri bhari level, warna sabse purana run.
    pub base_bytes: u64,
}

impl FamilyStats {
    /// Write amplification = disk par likhe (flush + compaction) / flush. Kuch flush na hua ho to 0.
    pub fn write_amp(&self) -> f64 {
        if self.flush_bytes_written == 0 {
            return 0.0;
        }
        (self.flush_bytes_written + self.compaction_bytes_written) as f64
            / self.flush_bytes_written as f64
    }

    /// Space amplification ka andaaza = saari files / `base_bytes`. Khaali family par 0.
    pub fn space_amp(&self) -> f64 {
        if self.base_bytes == 0 {
            return 0.0;
        }
        self.level_bytes.iter().sum::<u64>() as f64 / self.base_bytes as f64
    }
}

// Leveled family mein space amp ka base = sabse **bhaari** level. Sabse gehri level lena galat tha: nayi bani level mein
// pehli chhoti file aate hi ratio 10x+ dikhta tha, jabki data utna phoola nahi hota.
pub(crate) fn leveled_base_bytes(level_bytes: &[u64]) -> u64 {
    level_bytes.iter().copied().max().unwrap_or(0)
}

// `prefix` se shuru hone wali saari keys ke baad ki sabse chhoti key (`None` = koi upper bound nahi).
pub(crate) fn prefix_end(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut end = prefix.to_vec();
    while let Some(last) = end.pop() {
        if last != 0xFF {
            end.push(last + 1);
            return Some(end);
        }
    }
    None
}

/// Prefix -> family ki table. Prefix sorted, aur koi prefix doosre ka prefix nahi (to jawab hamesha ek).
#[derive(Clone, Debug, Default)]
pub(crate) struct Routes(Vec<(Vec<u8>, u32)>);

impl Routes {
    /// Manifest ke (prefix, family) jodon se.
    pub(crate) fn new(mut list: Vec<(Vec<u8>, u32)>) -> Self {
        list.sort();
        Self(list)
    }

    /// Koi route hai hi nahi (sirf default family): fast path.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `key` kis family ki hai.
    pub(crate) fn route(&self, key: &[u8]) -> u32 {
        // `key` se chhota ya barabar sabse bada prefix hi uska prefix ho sakta hai (prefix-free hone se).
        let at = self.0.partition_point(|(p, _)| &p[..] <= key);
        match at.checked_sub(1).map(|i| &self.0[i]) {
            Some((p, id)) if key.starts_with(p) => *id,
            _ => DEFAULT_FAMILY,
        }
    }

    /// `[start, end)` scan ko kin families mein dekhna hai.
    pub(crate) fn families_in(&self, start: &[u8], end: &[u8]) -> Vec<u32> {
        // Poori range ek hi prefix ke andar: sirf wahi family (baaki mein us prefix ka kuch nahi).
        let id = self.route(start);
        if id != DEFAULT_FAMILY {
            let inside = self.0.iter().any(|(p, _)| {
                start.starts_with(p) && prefix_end(p).is_none_or(|limit| end <= &limit[..])
            });
            if inside {
                return vec![id];
            }
        }
        // Warna default + har wo family jiske prefix ki range is scan ko chhooti hai.
        let mut ids = vec![DEFAULT_FAMILY];
        for (p, id) in &self.0 {
            let touches = &p[..] < end && prefix_end(p).is_none_or(|limit| &limit[..] > start);
            if touches && !ids.contains(id) {
                ids.push(*id);
            }
        }
        ids
    }

    /// Kya `prefix` kisi maujooda route se takraata hai (ek doosre ka prefix)?
    pub(crate) fn overlaps(&self, prefix: &[u8]) -> bool {
        self.0
            .iter()
            .any(|(p, _)| p.starts_with(prefix) || prefix.starts_with(p))
    }
}

#[cfg(test)]
mod tests {

    // Abhi-abhi bani chhoti bottom level space amp ka base nahi banti.
    #[test]
    fn a_new_small_bottom_level_is_not_the_space_amp_base() {
        assert_eq!(super::leveled_base_bytes(&[10, 63, 8, 0]), 63);
        assert_eq!(super::leveled_base_bytes(&[10, 63, 700, 0]), 700);
        assert_eq!(super::leveled_base_bytes(&[]), 0);
    }
    use super::*;

    // Routing: prefix match, warna default; scan sirf zaroori families.
    #[test]
    fn routes_pick_the_family_by_prefix() {
        let r = Routes::new(vec![(b"t2".to_vec(), 2), (b"t1".to_vec(), 1)]);
        assert_eq!(
            [&b"t1a"[..], b"t2", b"t3", b"a", b"t"].map(|k| r.route(k)),
            [1, 2, 0, 0, 0]
        );
        assert_eq!(r.families_in(b"t1a", b"t1z"), vec![1]);
        assert_eq!(r.families_in(b"t1", b"t2"), vec![1]);
        assert_eq!(r.families_in(b"t1", b"t2\0"), vec![0, 1, 2]);
        assert_eq!(r.families_in(b"a", b"t1"), vec![0]);
        assert!(r.overlaps(b"t") && r.overlaps(b"t1x") && !r.overlaps(b"t3"));
        assert_eq!(prefix_end(&[1, 0xFF]), Some(vec![2]));
        assert_eq!(prefix_end(&[0xFF]), None);
    }
}
