//! Recall target se `nprobe` chunna.
//!
//! HNSW ki tarah alag-alag `nprobe` par search chala kar dekhna nahi padta. IVF mein asli padosi tabhi milta hai jab uski
//! list dekhi jaaye, to bas itna chahiye: har sample query ke asli top-`k` padosi kis **number** ki list mein hain (query
//! ke paas wali list = 0). Un numbers se har `nprobe` ki recall seedhe nikalti hai.
//!
//! Query = koi stored vector, wahi khud jawab se bahar.

use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{kmeans, Ivf};
use crate::hnsw::OrdF32;
use crate::quant::Work;

struct Sample {
    id: u64,
    v: Vec<f32>,
    // List ka number -> query se paas hone mein uska kram (`u32::MAX` = tab khaali thi).
    rank: Vec<u32>,
}

impl Ivf {
    /// Sabse chhota `nprobe` jiske saath recall@`k` `target` (0..=1) tak pahunche, `samples` stored vectors ko query maan kar.
    pub fn tune_nprobe(&self, target: f64, k: usize, samples: usize, threads: usize) -> usize {
        let stop = AtomicBool::new(false);
        let lend = |f: &mut dyn FnMut(&Ivf)| f(self);
        tune_on(
            &lend,
            target,
            k,
            samples,
            &Work {
                threads,
                stop: &stop,
            },
        )
        .unwrap_or(1)
    }
}

/// [`Ivf::tune_nprobe`], par index `lend` se thodi-thodi der ke liye (ek baar mein ek list): beech mein writer lock le
/// sake. Is dauran lists badli (split / compaction / swap) nahi jaani chahiye, bas aage badh sakti hain. `None` = roka gaya.
pub(crate) fn tune_on(
    lend: &(impl Fn(&mut dyn FnMut(&Ivf)) + Sync),
    target: f64,
    k: usize,
    samples: usize,
    work: &Work<'_>,
) -> Option<usize> {
    let mut picked = Vec::new();
    let mut nlist = 0;
    lend(&mut |ivf| {
        nlist = ivf.lists.len();
        let mut wanted = kmeans::spread(ivf.places.len(), samples, ivf.params.seed)
            .into_iter()
            .peekable();
        let live = ivf
            .lists
            .iter()
            .flat_map(|l| l.alive().map(move |i| (l, i)));
        for (n, (list, i)) in live.enumerate() {
            if wanted.next_if_eq(&n).is_none() {
                continue;
            }
            let v = list.vectors.get(i).to_vec();
            let mut rank = vec![u32::MAX; nlist];
            for (r, l) in ivf.ranked(&v, nlist).into_iter().enumerate() {
                rank[l as usize] = r as u32;
            }
            let id = list.ids[i];
            picked.push(Sample { id, v, rank });
        }
    });
    // `ranks[r]` = kitne asli padosi `r`-wein number ki list mein mile.
    let ranks: Vec<std::sync::atomic::AtomicU64> = (0..nlist).map(|_| Default::default()).collect();
    let per = picked.len().div_ceil(work.threads.max(1)).max(1);
    let done = work.each(picked.chunks(per), |samples| {
        let mut best: Vec<BinaryHeap<(OrdF32, u64, u32)>> =
            samples.iter().map(|_| BinaryHeap::new()).collect();
        for l in 0..nlist {
            if work.stopped() {
                return;
            }
            lend(&mut |ivf| {
                let list = &ivf.lists[l];
                for (s, best) in samples.iter().zip(&mut best) {
                    ivf.scan(list, &s.v, |i, d| {
                        let full = best.len() >= k;
                        if full && best.peek().is_some_and(|w| d >= w.0 .0)
                            || list.is_dead(i)
                            || list.ids[i] == s.id
                        {
                            return;
                        }
                        best.push((OrdF32(d), list.ids[i], l as u32));
                        if full {
                            best.pop();
                        }
                    });
                }
            });
        }
        for (s, best) in samples.iter().zip(best) {
            for (_, _, l) in best {
                if let Some(count) = ranks.get(s.rank[l as usize] as usize) {
                    count.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    });
    if !done {
        return None;
    }
    let ranks: Vec<u64> = ranks.iter().map(|r| r.load(Ordering::Relaxed)).collect();
    let need = target * ranks.iter().sum::<u64>() as f64;
    let mut found = 0;
    for (r, n) in ranks.iter().enumerate() {
        found += n;
        if found > 0 && found as f64 >= need {
            return Some(r + 1);
        }
    }
    Some(nlist.max(1))
}

/// Recall@10 par chune `nprobe` ko `k` nateejon wali query ke liye badhao: zyada padosi thodi zyada lists mein phaile
/// hote hain. `k > 10` par target naapa nahi jaata, ye andaaza hai.
pub(crate) fn nprobe_for_k(tuned: usize, k: usize) -> usize {
    if k <= 10 {
        return tuned;
    }
    (tuned as f64 * (k as f64 / 10.0).sqrt()).ceil() as usize
}

/// Filter `share` (0..=1) vectors hi maanta ho to maanne wale top-`k` door tak phaile hote hain: `nprobe` utna badhao.
pub(crate) fn nprobe_for_share(nprobe: usize, share: f64) -> usize {
    let share = share.clamp(1e-6, 1.0);
    (nprobe as f64 / share.sqrt()).ceil() as usize
}
