//! IVF, HNSW aur DiskANN index par search, transaction ke snapshot ke saath.
//!
//! Index hamesha taaza commits ka hota hai, snapshot kisi bhi waqt ka. Teen tarah ki rows ki index wali jagah is snapshot
//! ke liye bharose layak nahi:
//! - **delta:** `indexed_ts` ke baad badli (index mein purani jagah par),
//! - **apni:** is transaction ki uncommitted writes,
//! - **nayi:** snapshot ke baad badli (index mein bhavishya wali jagah par, ya hat chuki).
//!
//! Inhe index search se bahar rakha jaata hai, taaki `k` ki jagah na khaayein, aur alag se snapshot ke vectors par jaancha
//! jaata hai. Isliye "index se `k` poore mile?" ka jawab bhi sirf index ki rows se aata hai. Kam milein to `nprobe` (HNSW:
//! beam) double, aakhir mein saari lists.
//!
//! Snapshot itna purana ho ki "nayi" rows ki list na index ko yaad ho ([`AnnIndex::changed_after`]) na commit log mein
//! bachi ho, to storage par exact search:
//! dheema, par sahi.
//!
//! `nprobe >= nlist` = brute force ka hi jawab, barabari ka kram (pk) samet. DiskANN mein `nprobe` ki jagah beam: wo poore data
//! jitni ho jaaye, ya disk file kharab nikle, to wahi exact search.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use wisedb_storage::WorkMem;

use crate::ann::{ann_epoch, AnnIndex, ModelTxn};
use crate::encoding::{decode_key, encode_key};
use crate::error::{ModelError, Result};
use crate::indexer::{decode_log_value, log_from, split_log_key, trim_mark, Slot};
use crate::keys::{ann_log_prefix, prefix_end, vector_prefix};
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
    // Snapshot ke baad `seen` tak badli rows, commit log se. Aam taur par khaali aur `seen` = snapshot: index ko khud yaad hai.
    logged: HashSet<Pk>,
    seen: u64,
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

/// HNSW graph mein is snapshot par kya chhodna hai ([`AnnIndex::set_aside`]).
pub(crate) struct Aside {
    /// Aise nodes jinki jagah is snapshot par galat hai: search inhe raaste ke liye use karti hai, nateeje mein nahi.
    pub(crate) nodes: HashSet<u64>,
    /// Snapshot ke baad badli rows: inka purana vector storage mein.
    pub(crate) newer: Vec<Pk>,
}

impl ModelTxn {
    /// Is slot ka index is module se chalta hai (IVF ya DiskANN)? (Schema se nahi: purana transaction purani settings dekh sakta hai.)
    pub(crate) fn is_ivf(&self, slot: &Slot) -> Result<bool> {
        self.db.with_graph(slot, |g| Ok(g.engine.hnsw().is_none()))
    }

    // Is snapshot ka vector; `None` = row nahi, NULL, ya expire.
    pub(crate) fn snapshot_distance(
        &self,
        vc: &VectorColDef,
        query: &[f32],
        pk: &[u8],
    ) -> Result<Option<f32>> {
        let mut key = vector_prefix(vc.index_id);
        key.extend_from_slice(pk);
        let Some(bytes) = self.txn.get(&key)? else {
            return Ok(None);
        };
        let v = decode_vector(&bytes, usize::from(vc.dim))?;
        Ok(Some(distance(vc.metric, query, &v)))
    }

    /// Index se alag jaanchne wali rows (HNSW ke liye bhi). **Index search se pehle** nikaalo: beech mein indexer aage badhe to bhi koi
    /// badlav dono ke beech nahi chhootta.
    pub(crate) fn ivf_changes(&self, q: &IvfQuery<'_>) -> Result<Changes> {
        let read_ts = self.txn.read_ts().0;
        let (from, known) = self.db.with_graph(q.slot, |g| {
            Ok((g.indexed_ts, g.changed_after(read_ts).is_some()))
        })?;
        let logged = if known {
            None
        } else {
            self.logged_since_snapshot(q.vc)?
        };
        let (logged, seen) = logged.unwrap_or((HashSet::new(), read_ts));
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
        Ok(Changes {
            all,
            delta,
            own,
            logged,
            seen,
        })
    }

    // Index ko yaad na ho (jaise wo is transaction ke dauran hi bana) to commit log se: snapshot ke baad badli rows, aur
    // kis ts tak dekha. `None` = log ka wo hissa trim ho chuka, badlav bahut zyada, ya data restore hua.
    fn logged_since_snapshot(&self, vc: &VectorColDef) -> Result<Option<(HashSet<Pk>, u64)>> {
        let read_ts = self.txn.read_ts().0;
        let now = self.db.manager().begin();
        if trim_mark(&now, vc.index_id)? > read_ts || ann_epoch(&now)? != ann_epoch(&self.txn)? {
            return Ok(None);
        }
        let prefix = ann_log_prefix(vc.index_id);
        let end = prefix_end(&prefix)
            .ok_or_else(|| ModelError::Decode("prefix ka upper bound nahi".into()))?;
        let mut rows = HashSet::new();
        for (n, item) in now
            .scan(&log_from(vc.index_id, read_ts + 1), &end)?
            .enumerate()
        {
            if n >= RECENT {
                return Ok(None);
            }
            rows.insert(split_log_key(&item?.0, prefix.len())?.1.to_vec());
        }
        Ok(Some((rows, now.read_ts().0)))
    }

    /// `nprobe` lists se sabse paas ke `take`. `None` = snapshot itna purana ki index se sahi jawab nahi ban sakta.
    pub(crate) fn ivf_probe(
        &self,
        q: &IvfQuery<'_>,
        changes: &Changes,
        take: usize,
        nprobe: usize,
    ) -> Result<Option<Probed>> {
        self.db.with_graph(q.slot, |g| {
            let Some(newer) = g.newer_rows(changes) else {
                return Ok(None);
            };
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
            let Some(probed) = g.engine.probe(q.query, take, nprobe, filter)? else {
                return Ok(None);
            };
            let complete = probed.complete;
            let mut found: Vec<Scored> = probed
                .ids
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
            let disk;
            (nprobe, disk) = self.db.with_graph(q.slot, |g| {
                let share = set.len() as f64 / g.len().max(1) as f64;
                let width = g.engine.width_for_share(nprobe, k, share);
                Ok((width, g.engine.disk().is_some()))
            })?;
            // Disk graph mein beam ka har node ek read hai: matching rows itni hi hon to seedhe unhe hi padho.
            if disk && set.len() <= nprobe {
                return self.exact(q, k, work);
            }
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
            return self.merge_changes(q, k, hits, changes, probed.newer);
        }
    }

    /// Index se mile `hits` mein alag rakhi rows jodo (snapshot par jaanch kar): sabse paas ke `k`.
    pub(crate) fn merge_changes(
        &self,
        q: &IvfQuery<'_>,
        k: usize,
        mut hits: Vec<Scored>,
        changes: Changes,
        newer: Vec<Pk>,
    ) -> Result<Vec<Scored>> {
        let mut near_delta = Vec::new();
        self.keep_alive(q, changes.delta, k, &mut near_delta)?;
        hits.extend(near_delta);
        for pk in changes.own.into_iter().chain(newer) {
            if let Some(d) = self.snapshot_distance(q.vc, q.query, &pk)? {
                hits.push((d, pk));
            }
        }
        sort_scored(&mut hits);
        hits.truncate(k);
        Ok(hits)
    }

    /// Bina filter ki HNSW search: sabse paas ke `k`, snapshot par jaanche hue.
    pub(crate) fn hnsw_hits(
        &self,
        q: &IvfQuery<'_>,
        k: usize,
        ef: usize,
    ) -> Result<Vec<VectorHit>> {
        let exact = || as_hits(self.exact(q, k, &mut WorkMem::unlimited())?);
        let changes = self.ivf_changes(q)?;
        // `want`: kitne nateejon ke liye candidates.
        let (mut beam, mut want) = (ef.max(k), k);
        loop {
            let walked = self.db.with_graph(q.slot, |g| {
                let Some(aside) = g.set_aside(&changes, q.only) else {
                    return Ok(None);
                };
                let h = g.hnsw()?;
                // f32 graph: beam ke saare candidates verify hote hain. Quantized: sabse paas ke `candidates`, neeche
                // storage ke asli vectors se rerank.
                let take = if h.is_quantized() {
                    g.candidates(want, beam)
                } else {
                    beam
                };
                let accept = |node: u64| !aside.nodes.contains(&node);
                // Aam haal mein kuch chhodna nahi: tab har candidate par hash lookup bhi nahi.
                let filter: Option<&dyn Fn(u64) -> bool> = match aside.nodes.is_empty() {
                    true => None,
                    false => Some(&accept),
                };
                let found = h.search(q.query, take, beam, filter)?;
                let usable = h.len().saturating_sub(aside.nodes.len());
                let all = found.len() >= usable;
                let pks: Vec<Pk> = found
                    .into_iter()
                    .filter_map(|(node, _)| g.rev.get(&node).cloned())
                    .collect();
                Ok(Some((pks, aside.newer, all, take >= usable)))
            })?;
            let Some((pks, newer, all, widest)) = walked else {
                return exact();
            };
            let mut hits = Vec::with_capacity(pks.len());
            for pk in pks {
                if let Some(d) = self.snapshot_distance(q.vc, q.query, &pk)? {
                    hits.push((d, pk));
                }
            }
            // Expired (TTL) vectors graph mein rebuild tak rehte hain: kam pade to beam chaudi karke dobara.
            if hits.len() >= k || all {
                return as_hits(self.merge_changes(q, k, hits, changes, newer)?);
            }
            // Poori chaudai par bhi kuch nodes tak raasta nahi (graph ke alag tukde).
            if widest {
                return exact();
            }
            beam = beam.saturating_mul(2);
            want = want.saturating_mul(2);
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
            if let Some(d) = self.snapshot_distance(q.vc, q.query, &pk)? {
                out.push((d, pk));
            }
        }
        Ok(())
    }

    // Index ke bina: snapshot ke saare (ya `only` wale) vectors.
    pub(crate) fn exact(
        &self,
        q: &IvfQuery<'_>,
        k: usize,
        work: &mut WorkMem,
    ) -> Result<Vec<Scored>> {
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
            if let Some(d) = self.snapshot_distance(q.vc, q.query, pk)? {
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
        as_hits(self.ivf_search(q, k, nprobe, &mut WorkMem::unlimited())?)
    }
}

fn as_hits(rows: Vec<Scored>) -> Result<Vec<VectorHit>> {
    rows.into_iter()
        .map(|(distance, pk)| {
            Ok(VectorHit {
                pk: decode_key(&pk)?,
                distance,
            })
        })
        .collect()
}

// "Snapshot ke baad kya badla" ki yaad: itne aakhri badlav.
const RECENT: usize = 4_096;

impl AnnIndex {
    /// Ye badlav index mein lag gaya. Badlav ts ke kram mein aate hain (log usi kram mein padha jaata hai).
    pub(crate) fn note_change(&mut self, pk: &[u8], ts: u64) {
        if self.recent.len() >= RECENT {
            if let Some((ts, _)) = self.recent.pop_front() {
                self.recent_from = ts;
            }
        }
        self.recent.push_back((ts, pk.to_vec()));
    }

    /// Snapshot ke baad index mein badli rows; `None` = pakka nahi pata.
    fn newer_rows<'a>(&'a self, changes: &'a Changes) -> Option<HashSet<&'a [u8]>> {
        let mut newer = self.changed_after(changes.seen)?;
        newer.extend(changes.logged.iter().map(Vec::as_slice));
        Some(newer)
    }

    /// HNSW search is snapshot par kin nodes ko chhode aur kin rows ko alag se jaanche. `only` = filter ka
    /// matching set. `None` = snapshot itna purana ki graph se sahi jawab nahi ban sakta.
    pub(crate) fn set_aside(
        &self,
        changes: &Changes,
        only: Option<&HashSet<&[u8]>>,
    ) -> Option<Aside> {
        let newer: Vec<Pk> = self
            .newer_rows(changes)?
            .into_iter()
            .filter(|pk| !changes.all.contains(*pk))
            .filter(|pk| only.is_none_or(|set| set.contains(*pk)))
            .map(<[u8]>::to_vec)
            .collect();
        // Naye insert ka graph mein node hi nahi: wo search ko mehnga nahi karta.
        let nodes = changes
            .all
            .iter()
            .chain(&newer)
            .filter_map(|pk| self.pks.get(pk)?.node)
            .collect();
        Some(Aside { nodes, newer })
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
