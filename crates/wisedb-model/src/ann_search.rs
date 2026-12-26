//! IVF index par search, transaction ke snapshot ke saath.
//!
//! Index hamesha taaza commits ka hota hai, snapshot kisi bhi waqt ka. Teen tarah ki rows ki index wali jagah is snapshot
//! ke liye bharose layak nahi:
//! - **delta:** `indexed_ts` ke baad badli (index mein purani jagah par),
//! - **apni:** is transaction ki uncommitted writes,
//! - **nayi:** snapshot ke baad badli (index mein bhavishya wali jagah par, ya hat chuki).
//!
//! Inhe index search se bahar rakha jaata hai, taaki `k` ki jagah na khaayein, aur alag se snapshot ke vectors par jaancha
//! jaata hai. Isliye "index se `k` poore mile?" ka jawab bhi sirf index ki rows se aata hai. Kam milein to `nprobe` double,
//! aakhir mein saari lists.
//!
//! Snapshot itna purana ho ki "nayi" rows ki list hi na bache ([`AnnIndex::changed_after`]) to storage par exact search:
//! dheema, par sahi.
//!
//! `nprobe >= nlist` = brute force ka hi jawab, barabari ka kram (pk) samet.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use wisedb_storage::WorkMem;

use crate::ann::{AnnIndex, ModelTxn};
use crate::encoding::{decode_key, encode_key};
use crate::error::Result;
use crate::hnsw::SearchStats;
use crate::indexer::{decode_log_value, Slot};
use crate::ivf::nprobe_for_share;
use crate::keys::vector_prefix;
use crate::schema::{TableSchema, VectorColDef};
use crate::store::{ModelStore, VectorHit};
use crate::vector::{decode_vector, distance};

type Pk = Vec<u8>;

/// Encoded pk aur query se doori; kram: paas wala pehle, barabari par pk.
pub(crate) type Scored = (f32, Pk);

/// Ek search ke dauran na badalne wala hissa.
pub(crate) struct IvfQuery<'a> {
    pub(crate) schema: &'a TableSchema,
    pub(crate) vc: &'a VectorColDef,
    pub(crate) slot: &'a Arc<Slot>,
    pub(crate) query: &'a [f32],
    /// Sirf ye pks (filter ka matching set).
    pub(crate) only: Option<&'a HashSet<&'a [u8]>>,
}

/// Delta aur apni uncommitted writes.
pub(crate) struct Changes {
    // Dono ke saare pks, delete aur NULL vector samet.
    all: HashSet<Pk>,
    /// Delta ke zinda vectors, paas wale pehle (apni writes wale pks nahi).
    pub(crate) delta: Vec<Scored>,
    /// Apne likhe vectors.
    pub(crate) own: Vec<Pk>,
}

/// Index ka ek jawab.
pub(crate) struct Probed {
    /// Sirf wo rows jinki index wali jagah is snapshot par sahi hai.
    pub(crate) found: Vec<Scored>,
    /// Snapshot ke baad badli rows: inka purana vector storage mein.
    pub(crate) newer: Vec<Pk>,
    /// Saari lists dekhi, aur `take` par kuch kata nahi.
    pub(crate) complete: bool,
}

pub(crate) fn sort_scored(rows: &mut [Scored]) {
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
}

impl ModelTxn {
    /// Is slot mein IVF index hai? (Schema se nahi: purana transaction purani settings dekh sakta hai.)
    pub(crate) fn is_ivf(&self, slot: &Slot) -> Result<bool> {
        self.db.with_graph(slot, |g| Ok(g.engine.ivf().is_some()))
    }

    // Is snapshot ka vector; `None` = row nahi, NULL, ya expire.
    fn snapshot_distance(&self, q: &IvfQuery<'_>, pk: &[u8]) -> Result<Option<f32>> {
        let mut key = vector_prefix(q.vc.index_id);
        key.extend_from_slice(pk);
        let Some(bytes) = self.txn.get(&key)? else {
            return Ok(None);
        };
        let v = decode_vector(&bytes, usize::from(q.vc.dim))?;
        Ok(Some(distance(q.vc.metric, q.query, &v)))
    }

    /// Index se alag jaanchne wali rows. **[`Self::ivf_probe`] se pehle** nikaalo: beech mein indexer aage badhe to bhi koi
    /// badlav dono ke beech nahi chhootta.
    pub(crate) fn ivf_changes(&self, q: &IvfQuery<'_>) -> Result<Changes> {
        let from = self.db.with_graph(q.slot, |g| Ok(g.indexed_ts))?;
        let mut latest: HashMap<Pk, _> = self.delta_latest(q.vc, from, q.only)?;
        let mut all = HashSet::new();
        let mut own = Vec::new();
        for op in self
            .pending
            .iter()
            .filter(|op| op.index_id == q.vc.index_id)
        {
            if q.only.is_some_and(|set| !set.contains(op.pk.as_slice())) {
                continue;
            }
            latest.remove(&op.pk);
            // Ek pk do baar likha ho to ek hi baar; aakhri haal storage batata hai.
            if all.insert(op.pk.clone()) {
                own.push(op.pk.clone());
            }
        }
        let mut delta = Vec::with_capacity(latest.len());
        for (pk, value) in latest {
            if let Some(c) = decode_log_value(&value, usize::from(q.vc.dim))? {
                delta.push((distance(q.vc.metric, q.query, &c.vector), pk.clone()));
            }
            all.insert(pk);
        }
        sort_scored(&mut delta);
        Ok(Changes { all, delta, own })
    }

    /// `nprobe` lists se sabse paas ke `take`. `None` = snapshot itna purana ki index se sahi jawab nahi ban sakta.
    pub(crate) fn ivf_probe(
        &self,
        q: &IvfQuery<'_>,
        changes: &Changes,
        take: usize,
        nprobe: usize,
    ) -> Result<Option<Probed>> {
        let read_ts = self.txn.read_ts().0;
        self.db.with_graph(q.slot, |g| {
            let Some(newer) = g.changed_after(read_ts) else {
                return Ok(None);
            };
            let ivf = g.ivf()?;
            let accept = |id: u64| {
                g.rev.get(&id).is_some_and(|pk| {
                    q.only.is_none_or(|set| set.contains(pk.as_slice()))
                        && !changes.all.contains(pk)
                        && !newer.contains(pk.as_slice())
                })
            };
            // Aam haal mein kuch chhaantna nahi: tab har candidate par hash lookup bhi nahi.
            let plain = q.only.is_none() && changes.all.is_empty() && newer.is_empty();
            let filter: Option<&dyn Fn(u64) -> bool> = if plain { None } else { Some(&accept) };
            let full = nprobe >= ivf.nlist();
            // Saari lists dekhi ja rahi hon tabhi barabari ka faisla exact ho sakta hai.
            let ids = ivf.probe(
                q.query,
                take,
                nprobe,
                filter,
                full,
                &mut SearchStats::default(),
            )?;
            let complete = full && ids.len() < take;
            let mut found: Vec<Scored> = ids
                .into_iter()
                .filter_map(|(id, d)| Some((d, g.rev.get(&id)?.clone())))
                .collect();
            sort_scored(&mut found);
            let newer = newer
                .into_iter()
                .filter(|pk| !changes.all.contains(*pk))
                .filter(|pk| q.only.is_none_or(|set| set.contains(*pk)))
                .map(<[u8]>::to_vec)
                .collect();
            Ok(Some(Probed {
                found,
                newer,
                complete,
            }))
        })
    }

    /// Sabse paas ke `k`, snapshot par jaanche hue. `k` se kam sirf tab jab itni rows hain hi nahi.
    pub(crate) fn ivf_search(
        &self,
        q: &IvfQuery<'_>,
        k: usize,
        nprobe: usize,
        work: &mut WorkMem,
    ) -> Result<Vec<Scored>> {
        if k == 0 {
            return Ok(Vec::new());
        }
        let changes = self.ivf_changes(q)?;
        let (mut take, mut nprobe) = (k, nprobe.max(1));
        if let Some(set) = q.only {
            // Maanne wali rows kam hon to unke paas wale `k` zyada lists mein phaile hote hain.
            let live = self.db.with_graph(q.slot, |g| Ok(g.len()))?;
            nprobe = nprobe_for_share(nprobe, set.len() as f64 / live.max(1) as f64);
        }
        loop {
            let Some(probed) = self.ivf_probe(q, &changes, take, nprobe)? else {
                return self.exact(q, k, work);
            };
            for (_, pk) in &probed.found {
                work.charge(pk.len() + std::mem::size_of::<Scored>())?;
            }
            let cut = probed.found.len() >= take;
            let mut hits = Vec::with_capacity(k);
            // Index ki doori asli vector ki hi hai; storage sirf ye batata hai ki row expire (TTL) to nahi hui.
            self.keep_alive(q, probed.found, k, &mut hits)?;
            if hits.len() < k && !probed.complete {
                if cut {
                    take = take.saturating_mul(2);
                } else {
                    nprobe = nprobe.saturating_mul(2);
                }
                continue;
            }
            let mut near_delta = Vec::new();
            self.keep_alive(q, changes.delta, k, &mut near_delta)?;
            hits.extend(near_delta);
            for pk in changes.own.into_iter().chain(probed.newer) {
                if let Some(d) = self.snapshot_distance(q, &pk)? {
                    hits.push((d, pk));
                }
            }
            sort_scored(&mut hits);
            hits.truncate(k);
            return Ok(hits);
        }
    }

    // `rows` (paas wali pehle) mein se pehli `k` zinda.
    fn keep_alive(
        &self,
        q: &IvfQuery<'_>,
        rows: Vec<Scored>,
        k: usize,
        out: &mut Vec<Scored>,
    ) -> Result<()> {
        for (_, pk) in rows {
            if out.len() >= k {
                break;
            }
            if let Some(d) = self.snapshot_distance(q, &pk)? {
                out.push((d, pk));
            }
        }
        Ok(())
    }

    // Index ke bina: snapshot ke saare (ya `only` wale) vectors.
    fn exact(&self, q: &IvfQuery<'_>, k: usize, work: &mut WorkMem) -> Result<Vec<Scored>> {
        let Some(set) = q.only else {
            let column = &q.schema.columns[q.vc.col].name;
            let hits = ModelStore::vector_search(&self.txn, q.schema, column, q.query, k)?;
            return hits
                .into_iter()
                .map(|h| Ok((h.distance, encode_key(&h.pk)?)))
                .collect();
        };
        let mut hits = Vec::new();
        for pk in set {
            if let Some(d) = self.snapshot_distance(q, pk)? {
                work.charge(pk.len() + std::mem::size_of::<Scored>())?;
                hits.push((d, pk.to_vec()));
            }
        }
        sort_scored(&mut hits);
        hits.truncate(k);
        Ok(hits)
    }

    /// `vector_search_ann` ka IVF roop.
    pub(crate) fn ivf_hits(
        &self,
        q: &IvfQuery<'_>,
        k: usize,
        nprobe: usize,
    ) -> Result<Vec<VectorHit>> {
        self.ivf_search(q, k, nprobe, &mut WorkMem::unlimited())?
            .into_iter()
            .map(|(distance, pk)| {
                Ok(VectorHit {
                    pk: decode_key(&pk)?,
                    distance,
                })
            })
            .collect()
    }
}

// "Snapshot ke baad kya badla" ki yaad: itne aakhri badlav.
const RECENT: usize = 4_096;

impl AnnIndex {
    /// Ye badlav index mein lag gaya. Badlav ts ke kram mein aate hain (log usi kram mein padha jaata hai).
    pub(crate) fn note_change(&mut self, pk: &[u8], ts: u64) {
        if self.engine.ivf().is_none() {
            return;
        }
        if self.recent.len() >= RECENT {
            if let Some((ts, _)) = self.recent.pop_front() {
                self.recent_from = ts;
            }
        }
        self.recent.push_back((ts, pk.to_vec()));
    }

    /// `ts` ke baad index mein badli rows. `None` = pakka nahi pata: utne purane badlav ab yaad nahi, ya index hi us
    /// snapshot ke baad bana.
    pub(crate) fn changed_after(&self, ts: u64) -> Option<HashSet<&[u8]>> {
        if ts >= self.changed_ts {
            return Some(HashSet::new());
        }
        if ts < self.recent_from {
            return None;
        }
        let newer = self.recent.iter().rev().take_while(|c| c.0 > ts);
        Some(newer.map(|c| c.1.as_slice()).collect())
    }
}
