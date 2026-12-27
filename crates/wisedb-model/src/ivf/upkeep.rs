//! IVF ki dekhbhaal: drift ka naap, compaction, aur sasta split / merge.
//!
//! Centroids ek baar seekhe jaate hain; data badhta / badalta hai to lists lambi, tedhi aur centroid se door hone lagti
//! hain. Teen naap ([`Drift::needs_retrain`]), aur koi bhi had paar kare to poora naya index (naye centroids). Wo kaam
//! indexer karta hai: snapshot se naya index, log se barabari, swap (`indexer/upkeep.rs`).
//!
//! Badlav do hisson mein hote hain: [`Rework`] banana sirf padhta hai (searches saath chalti hain), [`Ivf::install`] use
//! lagata hai.

use std::sync::atomic::AtomicBool;

use super::kmeans::{self, KMeans, Owner};
use super::{Ivf, List, ONE_LIST_BELOW};
use crate::quant::Work;

// Training ke baad kam se kam itne naye vectors (aur 20%) hon tabhi retrain: poora rebuild inserts ke anupaat mein rahe.
const MIN_NEW: u64 = 1_000;
// N training wale ka itna guna.
const GROWTH: usize = 2;
// Sabse badi list / average list.
const IMBALANCE: f64 = 3.0;
// Kuch data shuru se hi tedha hota hai (GloVe): tab training wale tedhepan se itna guna bhi hona chahiye, warna har retrain
// ke baad phir retrain.
const IMBALANCE_WORSE: f64 = 1.5;
// Centroid se average doori (squared), training wali ka itna guna.
const ERROR: f64 = 1.3;
// List ka kam se kam 1/10 mara hua ho tabhi compact karna faydemand.
const COMPACT_PART: usize = 10;

/// Training ke waqt ka haal, aur uske baad ka hisaab.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Drift {
    /// Training ke waqt ke vectors. `0` = training hui hi nahi (index khaali shuru hua).
    pub(super) trained: u64,
    /// Tab centroid se average doori (squared).
    pub(super) base: f64,
    /// Tab sabse badi list / average.
    pub(super) base_imbalance: f64,
    /// Uske baad jude vectors aur unki dooriyon ka jod.
    pub(super) added: u64,
    pub(super) added_error: f64,
}

impl Drift {
    pub(super) fn after_training(n: usize, error: f64, imbalance: f64) -> Self {
        Self {
            trained: n as u64,
            base: error / n.max(1) as f64,
            base_imbalance: imbalance,
            ..Self::default()
        }
    }

    pub(super) fn note(&mut self, error: f32) {
        self.added += 1;
        self.added_error += f64::from(error);
    }

    // Ab ki average doori / training wali.
    fn error_ratio(&self) -> f64 {
        let count = self.trained + self.added;
        if self.trained == 0 || self.added == 0 {
            return 1.0;
        }
        let now = (self.base * self.trained as f64 + self.added_error) / count as f64;
        if now <= self.base {
            1.0
        } else {
            now / self.base // base 0 (saare vectors centroid par): infinity, yaani retrain
        }
    }

    fn enough_new(&self) -> bool {
        self.added >= MIN_NEW.max(self.trained / 5)
    }

    fn unbalanced(&self, imbalance: f64) -> bool {
        self.trained > 0
            && self.enough_new()
            && imbalance > IMBALANCE
            && imbalance > self.base_imbalance * IMBALANCE_WORSE
    }

    fn needs_retrain(&self, live: usize, imbalance: f64) -> bool {
        if self.trained == 0 {
            return live >= ONE_LIST_BELOW;
        }
        self.enough_new()
            && (live as u64 >= self.trained.saturating_mul(GROWTH as u64)
                || self.error_ratio() > ERROR
                || self.unbalanced(imbalance))
    }
}

/// Drift ke naap (monitoring, benchmark).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IvfMetrics {
    /// Lists.
    pub nlist: usize,
    /// Live vectors.
    pub vectors: usize,
    /// Tombstones jo jagah le rahe hain.
    pub dead: usize,
    /// Sabse badi list / average list.
    pub imbalance: f64,
    /// Lists ke size ka standard deviation / average.
    pub variation: f64,
    /// Centroid se average doori (squared), training wali ke mukable.
    pub error_ratio: f64,
    /// Live vectors / training ke waqt ke vectors (training na hui ho to 0).
    pub growth: f64,
    /// Koi had paar ho chuki: naye centroids chahiye.
    pub needs_retrain: bool,
}

/// Taiyaar badlav: kuch lists ki jagah nayi, aur kuch vectors doosri lists mein.
#[derive(Debug)]
pub(crate) struct Rework {
    lists: Vec<(usize, List, Option<Vec<f32>>)>, // (kaunsi, nayi list, naya centroid)
    moved: Vec<(u64, Vec<f32>, Owner)>,
}

impl Ivf {
    /// Saari rows, tombstones samet.
    pub(crate) fn nodes(&self) -> usize {
        self.lists.iter().map(List::len).sum()
    }

    pub(super) fn imbalance(&self) -> f64 {
        let max = self.lists.iter().map(List::live).max().unwrap_or(0);
        let average = self.places.len() as f64 / self.lists.len() as f64;
        if average > 0.0 {
            max as f64 / average
        } else {
            1.0
        }
    }

    /// Drift ke naap.
    pub fn metrics(&self) -> IvfMetrics {
        let average = self.places.len() as f64 / self.lists.len() as f64;
        let spread: f64 = self
            .lists
            .iter()
            .map(|l| (l.live() as f64 - average).powi(2))
            .sum::<f64>()
            / self.lists.len() as f64;
        IvfMetrics {
            nlist: self.lists.len(),
            vectors: self.places.len(),
            dead: self.dead(),
            imbalance: self.imbalance(),
            variation: if average > 0.0 {
                spread.sqrt() / average
            } else {
                0.0
            },
            error_ratio: self.drift.error_ratio(),
            growth: match self.drift.trained {
                0 => 0.0,
                n => self.places.len() as f64 / n as f64,
            },
            needs_retrain: self.needs_retrain(),
        }
    }

    /// Centroids purane pad gaye: poora index naye sire se banna chahiye.
    pub(crate) fn needs_retrain(&self) -> bool {
        self.drift
            .needs_retrain(self.places.len(), self.imbalance())
    }

    /// Sirf lists tedhi hui hain ([`Self::plan_split`] se kaam chal sakta hai).
    pub(crate) fn is_unbalanced(&self) -> bool {
        self.drift.unbalanced(self.imbalance())
    }

    /// List `l` bina tombstones ke. `None` = hatane layak kuch nahi.
    pub(crate) fn plan_compact(&self, l: usize) -> Option<Rework> {
        let old = self.lists.get(l)?;
        if old.dead_count == 0 || old.dead_count * COMPACT_PART < old.len() {
            return None;
        }
        Some(Rework {
            lists: vec![(l, self.pick(old, old.alive()), None)],
            moved: Vec::new(),
        })
    }

    // `rows` wali rows ki nayi list.
    fn pick(&self, from: &List, rows: impl Iterator<Item = usize>) -> List {
        let rows: Vec<usize> = rows.collect();
        let mut out = List::new(self.dim);
        out.reserve(rows.len(), self.cosine());
        for i in rows {
            let norm = from.norms.get(i).copied();
            out.push(from.ids[i], from.vectors.get(i), norm);
        }
        out
    }

    /// Sabse badi list ko do mein baanto (local k-means, k = 2). Doosre hisse ki jagah sabse chhoti list ki: uske vectors
    /// baaki centroids mein bant jaate hain, isliye `nlist` wahi rehta hai. `None` = baant nahi sakte.
    ///
    /// Sasta (do lists ka kaam) par adhoora: baaki saare centroids purane hi rehte hain. Isliye `N` do guna hone ya error
    /// badhne par poora retrain phir bhi hota hai.
    pub fn split_largest(&mut self) -> bool {
        match self.plan_split() {
            Some(work) => {
                self.install(work);
                true
            }
            None => false,
        }
    }

    pub(crate) fn plan_split(&self) -> Option<Rework> {
        let size = |l: &usize| self.lists[*l].live();
        let big = (0..self.lists.len()).max_by_key(size)?;
        let small = (0..self.lists.len())
            .filter(|&l| l != big)
            .min_by_key(size)?;
        let list = &self.lists[big];
        let rows: Vec<usize> = list.alive().collect();
        let points = self.prepared(rows.iter().map(|&i| list.vectors.get(i)));
        let stop = AtomicBool::new(false);
        let work = Work {
            threads: 1,
            stop: &stop,
        };
        let opts = KMeans {
            k: 2,
            seed: self.params.seed,
            spherical: self.cosine(),
            mini_batch: false,
            kernels: self.kernels,
        };
        let halves = opts.train(&points, &work)?;
        if halves.len() < 2 {
            return None; // saare vectors ek jaise
        }
        let mut owners = vec![(0, 0.0); rows.len()];
        kmeans::nearest(self.kernels, &halves, &points, 0, &mut owners);
        let half = |h: u32| {
            let mine = rows.iter().zip(&owners).filter(move |(_, o)| o.0 == h);
            self.pick(list, mine.map(|(&i, _)| i))
        };
        let (first, second) = (half(0), half(1));
        if first.len() == 0 || second.len() == 0 {
            return None;
        }
        // Chhoti list ke vectors naye naqshe ke hisaab se kahan jaayein (do nayi lists bhi shamil).
        let mut centroids = self.prepared((0..self.lists.len()).map(|l| self.centroids.get(l)));
        centroids.set(big, halves.get(0));
        centroids.set(small, halves.get(1));
        let from = &self.lists[small];
        let leaving: Vec<usize> = from.alive().collect();
        let points = self.prepared(leaving.iter().map(|&i| from.vectors.get(i)));
        let mut owners = vec![(0, 0.0); leaving.len()];
        kmeans::nearest(self.kernels, &centroids, &points, 0, &mut owners);
        Some(Rework {
            lists: vec![
                (big, first, Some(halves.get(0).to_vec())),
                (small, second, Some(halves.get(1).to_vec())),
            ],
            moved: leaving
                .iter()
                .zip(owners)
                .map(|(&i, o)| (from.ids[i], from.vectors.get(i).to_vec(), o))
                .collect(),
        })
    }

    /// `plan_*` ka badlav lagao. Plan ke baad index mein kuch likha na gaya ho.
    pub(crate) fn install(&mut self, work: Rework) {
        // Pehle purani jagah bhoolo: neeche unki purani list ki jagah nayi aa jaati hai.
        for (id, _, _) in &work.moved {
            self.places.remove(id);
        }
        for (l, list, centroid) in work.lists {
            for (at, id) in list.ids.iter().enumerate() {
                if let Some(p) = self.places.get_mut(id) {
                    (p.list, p.at) = (l as u32, at as u32);
                }
            }
            self.lists[l] = list;
            if let Some(c) = centroid {
                self.centroids.set(l, &c);
            }
        }
        for (id, vector, owner) in work.moved {
            self.append(id, &vector, owner);
        }
    }

    /// Lists itni hi seedhi ho sakti thi: ab yahi tedhapan aam maana jaaye (warna wahi koshish baar-baar).
    pub(crate) fn accept_imbalance(&mut self) {
        self.drift.base_imbalance = self.imbalance();
    }
}
