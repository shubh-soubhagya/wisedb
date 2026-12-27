//! Quantized graph ka `ef` auto-tune (Day 62).
//!
//! Aise graph mein f32 vectors hain hi nahi, isliye f32 graph wala tune (`hnsw/tune.rs`) yahan nahi chalta. Yahan
//! ground truth **storage** ke vectors ke ek scan se nikalta hai, aur recall theek usi raaste ka naapa jaata hai jisse
//! DB search karta hai: codes par beam, `candidates` nateeje, storage ke asli vectors se rerank, top-`k`.
//!
//! Pehla tune graph banate waqt; baad ke (data do guna, ya codec dobara train) upkeep thread par, `slot.upkeep` lock ke
//! andar: tab tak graph badla nahi ja sakta, aur band hote waqt beech mein ruk jaata hai.

use std::collections::{BinaryHeap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::RwLock;
use std::time::Instant;

use wisedb_txn::Txn;

use super::{all_cores, stopped, Indexer};
use crate::ann::{rd, AnnIndex, TUNE_K, TUNE_SAMPLES};
use crate::error::{ModelError, Result};
use crate::hnsw::{smallest_ef, OrdF32};
use crate::ivf::{tune_on, Ivf};
use crate::keys::{prefix_end, vector_prefix};
use crate::quant::Work;
use crate::schema::VectorColDef;
use crate::vector::{decode_vector, distance};

// Ek baar mein storage se itne vectors padh kar sab sawaalon se milao.
const CHUNK: usize = 1024;

// Ek sawaal: node (graph ka andar wala number aur bahar wala id) aur uska asli vector.
struct Sample {
    node: u32,
    id: u64,
    v: Vec<f32>,
}

type Nearest = BinaryHeap<(OrdF32, u64)>; // sabse door upar

impl Indexer {
    /// Graph quantized (ya index IVF) ho aur tune ka waqt ho to naya `ef` / `nprobe` chuno. `polite`: background mein, har tukde ke baad utna hi
    /// aaram aur ek hi thread.
    pub(super) fn retune_from_storage(
        &self,
        graph: &RwLock<AnnIndex>,
        vc: &VectorColDef,
        polite: bool,
    ) -> Result<()> {
        let (target, before) = {
            let g = rd(graph);
            if !g.engine.tunes_in_upkeep() {
                return Ok(());
            }
            let before = g.tuned_rows.load(Ordering::Relaxed);
            let Some(target) = g.claim_retune() else {
                return Ok(());
            };
            (target, before)
        };
        let ivf = rd(graph).engine.ivf().is_some();
        let tuned = if ivf {
            self.tune_lists(graph, target, polite)
        } else {
            self.tune_from_storage(graph, vc, target, polite)
        };
        let g = rd(graph);
        match tuned {
            Ok(ef) => g.set_tuned_ef(ef),
            // Poora nahi hua: agli baar phir koshish.
            Err(_) => g.tuned_rows.store(before, Ordering::Relaxed),
        }
        tuned.map(|_| ())
    }

    // IVF mein asli vectors RAM mein hi hain: storage ki zaroorat nahi. Ek list ka scan ek udhaar.
    fn tune_lists(&self, graph: &RwLock<AnnIndex>, target: f64, polite: bool) -> Result<usize> {
        let work = Work {
            threads: if polite { 1 } else { all_cores() },
            stop: &self.stopping,
        };
        let lend = |f: &mut dyn FnMut(&Ivf)| {
            let started = Instant::now();
            if let Some(ivf) = rd(graph).engine.ivf() {
                f(ivf);
            }
            rest(polite, started);
        };
        tune_on(&lend, target, TUNE_K, TUNE_SAMPLES, &work).ok_or_else(stopped)
    }

    fn tune_from_storage(
        &self,
        graph: &RwLock<AnnIndex>,
        vc: &VectorColDef,
        target: f64,
        polite: bool,
    ) -> Result<usize> {
        let k = TUNE_K;
        let mut txn = self.manager.begin();
        txn.set_read_tracking(false);
        let (picked, end) = {
            let g = rd(graph);
            let h = g.hnsw()?;
            let end = h.nodes();
            let step = (g.len() / TUNE_SAMPLES).max(1);
            let picked: Vec<(u32, u64, Vec<u8>)> = (0..end)
                .map(|n| (n as u32, h.node(n)))
                .filter(|(_, (_, live))| *live)
                .step_by(step)
                .take(TUNE_SAMPLES)
                .filter_map(|(n, (id, _))| Some((n, id, g.rev.get(&id)?.clone())))
                .collect();
            // Naye node ids hamesha badhte hain: `next_node` se aage wale tune ke baad jude.
            (picked, (end as u32, g.next_node))
        };
        let mut samples = Vec::with_capacity(picked.len());
        for (node, id, pk) in picked {
            if let Some(v) = self.vector(&txn, vc, &pk)? {
                samples.push(Sample { node, id, v });
            }
        }
        let truth = self.truth(&txn, graph, vc, &samples, end.1, k, polite)?;
        let wanted: usize = truth.iter().map(HashSet::len).sum();
        let hits = |ef: usize| -> Result<usize> {
            let mut found = 0;
            for (s, want) in samples.iter().zip(&truth) {
                if self.stopping.load(Ordering::Relaxed) {
                    return Err(stopped());
                }
                let started = Instant::now();
                let cand: Vec<(u64, Vec<u8>)> = {
                    let g = rd(graph);
                    let take = g.candidates(k, ef);
                    let ids = g.hnsw()?.search_without(&s.v, (s.node, end.0), take, ef);
                    ids.into_iter()
                        .filter_map(|id| Some((id, g.rev.get(&id)?.clone())))
                        .collect()
                };
                let mut best = Nearest::with_capacity(k + 1);
                for (id, pk) in cand {
                    if let Some(v) = self.vector(&txn, vc, &pk)? {
                        keep(&mut best, k, (OrdF32(distance(vc.metric, &s.v, &v)), id));
                    }
                }
                found += best.iter().filter(|(_, id)| want.contains(id)).count();
                rest(polite, started);
            }
            Ok(found)
        };
        // Rerank ki gehraai se chhoti beam hoti hi nahi, isliye wahin se shuru.
        let from = rd(graph).candidates(k, k);
        smallest_ef(from, target * wanted as f64, hits)
    }

    // Snapshot se ek asli vector (`None` = row ab nahi, ya expire).
    fn vector(&self, txn: &Txn, vc: &VectorColDef, pk: &[u8]) -> Result<Option<Vec<f32>>> {
        let mut key = vector_prefix(vc.index_id);
        key.extend_from_slice(pk);
        let bytes = txn.get(&key)?;
        bytes
            .map(|b| decode_vector(&b, usize::from(vc.dim)))
            .transpose()
    }

    // Har sample ke asli top-`k` node ids (khud ke siwa), storage ke ek hi scan se.
    #[allow(clippy::too_many_arguments)]
    fn truth(
        &self,
        txn: &Txn,
        graph: &RwLock<AnnIndex>,
        vc: &VectorColDef,
        samples: &[Sample],
        end_id: u64,
        k: usize,
        polite: bool,
    ) -> Result<Vec<HashSet<u64>>> {
        let work = Work {
            threads: if polite { 1 } else { all_cores() },
            stop: &self.stopping,
        };
        let mut best: Vec<Nearest> = samples.iter().map(|_| Nearest::new()).collect();
        let prefix = vector_prefix(vc.index_id);
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        let mut scan = txn.scan(&prefix, &end)?;
        loop {
            let started = Instant::now();
            let mut rows = Vec::with_capacity(CHUNK);
            for item in scan.by_ref().take(CHUNK) {
                let (key, value) = item?;
                let v = decode_vector(&value, usize::from(vc.dim))?;
                rows.push((key[prefix.len()..].to_vec(), v));
            }
            if rows.is_empty() {
                break;
            }
            // Sirf wahi rows jo tune shuru hote waqt graph mein thi.
            let rows: Vec<(u64, Vec<f32>)> = {
                let g = rd(graph);
                rows.into_iter()
                    .filter_map(|(pk, v)| Some((g.pks.get(&pk)?.node?, v)))
                    .filter(|(id, _)| *id < end_id)
                    .collect()
            };
            let done = work.each(best.iter_mut().zip(samples), |(best, s)| {
                for (id, v) in rows.iter().filter(|(id, _)| *id != s.id) {
                    keep(best, k, (OrdF32(distance(vc.metric, &s.v, v)), *id));
                }
            });
            if !done {
                return Err(stopped());
            }
            rest(polite, started);
        }
        Ok(best
            .into_iter()
            .map(|b| b.into_iter().map(|(_, id)| id).collect())
            .collect())
    }
}

// Sabse paas ke `k` mein jodo.
fn keep(best: &mut Nearest, k: usize, item: (OrdF32, u64)) {
    best.push(item);
    if best.len() > k {
        best.pop();
    }
}

fn rest(polite: bool, started: Instant) {
    if polite {
        std::thread::sleep(started.elapsed());
    }
}
