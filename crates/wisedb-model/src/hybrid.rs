//! Hybrid query: relational filter + vector nearest-neighbour, **ek snapshot par**.
//!
//! Do strategies, `Auto` matching rows ki ginti dekhkar chunta hai:
//! - **PreFilter**: filter (index se) pehle, jo pks mile sirf unpar **exact** distance. Matching kam hon to tez aur
//!   bilkul sahi; graph banane ki zaroorat bhi nahi.
//! - **FilteredAnn**: matching zyada hon to HNSW search mein filter closure (node -> pk matching set mein hai?);
//!   `k` nateeje na milein to `ef` double karke dobara.
//!
//! Filter ka matching set is transaction ke snapshot se (apni likhi hui samet) aata hai, aur har nateeje ka vector
//! bhi wahin se verify hota hai (dekho `ann.rs`).

use std::collections::HashSet;

use wisedb_storage::WorkMem;

use crate::ann::{partition_value, vector_col, ModelTxn};
use crate::datum::Datum;
use crate::encoding::{decode_key, encode_key};
use crate::error::{ModelError, Result};
use crate::hnsw::SearchStats;
use crate::keys::vector_prefix;
use crate::schema::TableSchema;
use crate::store::ModelStore;
use crate::vector::{decode_vector, distance};

/// Row filter. (Abhi: secondary index par barabari, ya seedha pk list.)
#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    /// Koi filter nahi: poori table par ANN.
    None,
    /// `index` (secondary index) ke column ki value `value` ke barabar.
    IndexEq {
        /// Index ka naam.
        index: String,
        /// Matching value.
        value: Datum,
    },
    /// Sirf ye primary keys.
    PkIn(Vec<Vec<Datum>>),
}

/// Strategy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HybridStrategy {
    /// Matching ki ginti se khud chuno.
    Auto,
    /// Filter pehle, matching rows par exact.
    PreFilter,
    /// Filter closure ke saath HNSW. Maanne wale query se door niklein to [`HybridStrategy::Acorn`] khud chal jaata hai.
    FilteredAnn,
    /// HNSW mein sirf maanne wale nodes par chalna, 2-hop ke saath ([`crate::Hnsw::search_acorn`]).
    Acorn,
    /// Bina filter ka HNSW, phir candidates ki rows par filter. Matching rows ki list banti hi nahi.
    PostFilter,
    /// Partition column ki us value ka apna graph, phir rows par (baaki) filter.
    Partition,
}

/// Hybrid search ke options.
#[derive(Clone, Copy, Debug)]
pub struct HybridOptions {
    /// HNSW beam ki shuruaati chaudai (`FilteredAnn` mein zaroorat par double hoti hai).
    pub ef: usize,
    /// `Auto` mein: itne ya kam matching rows ho to `PreFilter`.
    pub prefilter_threshold: usize,
    /// Strategy.
    pub strategy: HybridStrategy,
}

impl Default for HybridOptions {
    fn default() -> Self {
        Self {
            ef: 64,
            prefilter_threshold: 1000,
            strategy: HybridStrategy::Auto,
        }
    }
}

/// Ek nateeja: poori row aur query se distance.
#[derive(Clone, Debug, PartialEq)]
pub struct HybridHit {
    /// Row (`columns` ke order mein).
    pub row: Vec<Datum>,
    /// Query se distance (chhota = nazdeek).
    pub distance: f32,
}

/// Hybrid search ka nateeja.
#[derive(Clone, Debug)]
pub struct HybridResult {
    /// Nazdeek se door, barabari par pk order.
    pub hits: Vec<HybridHit>,
    /// Asal mein kaun si strategy chali (kabhi `Auto` nahi).
    pub strategy: HybridStrategy,
    /// Filter se kitni rows mili (`Filter::None` par `None`).
    pub matched: Option<usize>,
}

// Itne matching pks se 2-hop raasta dobara shuru ho sakta hai.
const SEEDS: usize = 8;
// `PostFilter`: `k` matching milne ko jitne nodes ki ummeed hai, beam usse itna guna.
const POST_MARGIN: f64 = 3.0;

/// [`ModelTxn::checked_search`] kahan aur kitna dhoondhe.
#[derive(Clone, Debug)]
pub struct CheckedOptions {
    /// HNSW beam ki kam se kam chaudai.
    pub ef: usize,
    /// Andaazan kitna hissa (0..=1) rows test maanengi; `partition` ho to us partition ka hissa.
    pub share: f64,
    /// Sirf partition column ki is value ka graph. Test ko phir bhi poora filter (ye value samet) jaanchna hai.
    pub partition: Option<Datum>,
}

// Ek candidate key ki RAM: bytes + `Vec` header (+ score).
fn key_bytes(k: &[u8]) -> usize {
    k.len() + std::mem::size_of::<Vec<u8>>() + std::mem::size_of::<f32>()
}

impl ModelTxn {
    /// Filter + vector search. `column` vector column hai, `k` kitne nateeje. Dekho module docs.
    pub fn hybrid_search(
        &self,
        schema: &TableSchema,
        column: &str,
        query: &[f32],
        k: usize,
        filter: &Filter,
        opts: &HybridOptions,
    ) -> Result<HybridResult> {
        self.hybrid_search_bounded(
            schema,
            column,
            query,
            k,
            filter,
            opts,
            &mut WorkMem::unlimited(),
        )
    }

    /// `hybrid_search`, par candidate buffers `work` mein gine jaate hain (seema paar par `ModelError::WorkMem`).
    #[allow(clippy::too_many_arguments)]
    pub fn hybrid_search_bounded(
        &self,
        schema: &TableSchema,
        column: &str,
        query: &[f32],
        k: usize,
        filter: &Filter,
        opts: &HybridOptions,
        work: &mut WorkMem,
    ) -> Result<HybridResult> {
        let vc = vector_col(schema, column, query)?;
        // Matching pks (encoded, dedupe, sorted).
        let matching: Option<Vec<Vec<u8>>> = match filter {
            Filter::None => None,
            Filter::IndexEq { index, value } => {
                let pks = ModelStore::index_lookup_pks(&self.txn, schema, index, value)?;
                Some(
                    pks.iter()
                        .map(|pk| encode_key(pk))
                        .collect::<Result<Vec<Vec<u8>>>>()?,
                )
            }
            Filter::PkIn(pks) => Some(
                pks.iter()
                    .map(|pk| encode_key(pk))
                    .collect::<Result<Vec<Vec<u8>>>>()?,
            ),
        }
        .map(|mut v| {
            v.sort();
            v.dedup();
            v
        });
        // Matching set (dedupe ke baad) work_mem mein.
        for pk in matching.iter().flatten() {
            work.charge(key_bytes(pk))?;
        }
        let matched = matching.as_ref().map(Vec::len);
        let mut strategy = match (opts.strategy, &matching) {
            (HybridStrategy::Auto, Some(m)) if m.len() <= opts.prefilter_threshold => {
                HybridStrategy::PreFilter
            }
            (HybridStrategy::Auto, _) => HybridStrategy::FilteredAnn,
            (HybridStrategy::PreFilter, None) => HybridStrategy::FilteredAnn, // filter nahi: "sab" par exact = ANN ka kaam
            (s, _) => s,
        };
        if k == 0 || matching.as_ref().is_some_and(Vec::is_empty) {
            return Ok(HybridResult {
                hits: Vec::new(),
                strategy,
                matched,
            });
        }
        let prefix = vector_prefix(vc.index_id);
        // Graph se kitne nateeje maangne hain; expired (TTL) vectors nikalne par kam padein to double.
        let mut want = k;
        let mut scored = loop {
            // `true` = graph mein is se aage bhi candidates ho sakte hain.
            let mut wider = false;
            let mut cand: Vec<Vec<u8>> = match (strategy, &matching) {
                (HybridStrategy::PreFilter, Some(m)) => m.clone(),
                _ => {
                    let set: Option<HashSet<&[u8]>> = matching
                        .as_ref()
                        .map(|m| m.iter().map(Vec::as_slice).collect());
                    let slot = self.db.index(vc)?;
                    // Raasta tootne par dobara shuru karne ko kuch matching pks, poore set mein phaile hue.
                    let spread: Vec<&Vec<u8>> = matching.as_ref().map_or(Vec::new(), |m| {
                        (0..SEEDS)
                            .filter_map(|i| m.get(i * m.len() / SEEDS))
                            .collect()
                    });
                    let (c, indexed_ts, more, used) = self.db.with_graph(&slot, |g| {
                        let mut used = strategy;
                        let mut ef = opts.ef.max(want);
                        let seeds: Vec<u64> = spread
                            .iter()
                            .filter_map(|pk| g.pks.get(*pk)?.node)
                            .collect();
                        let live = g.hnsw.len().max(1);
                        let found = loop {
                            let accept = |node: u64| match &set {
                                None => true,
                                Some(set) => g
                                    .rev
                                    .get(&node)
                                    .is_some_and(|pk| set.contains(pk.as_slice())),
                            };
                            let take = g.candidates(want, ef); // quantized: zyada candidates, neeche asli vectors se rerank
                            let mut st = SearchStats::default();
                            let found = match (used, &set) {
                                (_, None) => g.hnsw.search(query, take, ef, None)?,
                                // Groups wale graph mein 2-hop nahi: har group mein aam raasta.
                                (HybridStrategy::Acorn, Some(_)) if !g.hnsw.is_grouped() => {
                                    g.hnsw.search_acorn(
                                        query, take, ef, &accept, &seeds, true, &mut st,
                                    )?
                                }
                                (_, Some(set)) => {
                                    let share = set.len() as f64 / live as f64;
                                    let (found, two_hop) = g.hnsw.search_filtered(
                                        query, take, ef, &accept, share, &seeds, &mut st,
                                    )?;
                                    if two_hop {
                                        used = HybridStrategy::Acorn;
                                    }
                                    found
                                }
                            };
                            if used == HybridStrategy::Acorn {
                                break found; // kam mile to bada `ef` madad nahi karta: neeche PreFilter
                            }
                            // Maange hue mile, ya poora graph dekh liya: ruko. Warna beam double.
                            if found.len() >= want || ef >= g.hnsw.len().max(1) {
                                break found;
                            }
                            ef = ef.saturating_mul(2);
                        };
                        // Poore `want` mile aur graph mein aur bhi hain: aage maanga ja sakta hai.
                        let more = found.len() >= want && want < g.hnsw.len();
                        let c: Vec<Vec<u8>> = found
                            .into_iter()
                            .filter_map(|(node, _)| g.rev.get(&node).cloned())
                            .collect();
                        Ok((c, g.indexed_ts, more, used))
                    })?;
                    let mut c = c;
                    wider = more;
                    strategy = used;
                    // Graph mein abhi na lage commits (filter ke andar wale).
                    c.extend(self.delta_candidates(vc, indexed_ts, query, k, set.as_ref())?);
                    // Is transaction ke apne (uncommitted) upserts jo filter maante hain.
                    for op in &self.pending {
                        if op.index_id == vc.index_id
                            && op.vector.is_some()
                            && set.as_ref().is_none_or(|s| s.contains(op.pk.as_slice()))
                        {
                            c.push(op.pk.clone());
                        }
                    }
                    c
                }
            };
            cand.sort();
            cand.dedup();
            // Candidates aur unke scores (sort isi buffer par hota hai).
            for pk in &cand {
                work.charge(key_bytes(pk))?;
            }
            // Verify + exact distance, snapshot se.
            let mut scored: Vec<(f32, Vec<u8>)> = Vec::with_capacity(cand.len());
            for pk in cand {
                let mut key = prefix.clone();
                key.extend_from_slice(&pk);
                if let Some(bytes) = self.txn.get(&key)? {
                    let v = decode_vector(&bytes, usize::from(vc.dim))?;
                    scored.push((distance(vc.metric, query, &v), pk));
                }
            }
            // 2-hop raasta toot kar kuch matching rows chhod sakta hai: ginti kam ho to sab par exact.
            let short = scored.len() < k.min(matched.unwrap_or(0));
            if strategy == HybridStrategy::Acorn && short {
                strategy = HybridStrategy::PreFilter;
                continue;
            }
            if scored.len() >= k || !wider {
                break scored;
            }
            want = want.saturating_mul(2);
        };
        scored.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        scored.truncate(k);
        let mut hits = Vec::with_capacity(scored.len());
        for (d, pk) in scored {
            let pk = decode_key(&pk)?;
            if let Some(row) = ModelStore::get_row(&self.txn, schema, &pk)? {
                work.charge(Datum::row_mem_bytes(&row))?;
                hits.push(HybridHit { row, distance: d });
            }
        }
        Ok(HybridResult {
            hits,
            strategy,
            matched,
        })
    }

    /// Filter ko matching rows ki list banaye bina: graph se query ke paas wali rows, aur `test` har ek ki **snapshot
    /// wali row** par. Bade hisse wale filter par isi list ka banna sabse mehnga kaam hota hai.
    ///
    /// `None` = is raaste se pakka jawab nahi (matching rows query se door, ya andaaze se bahut kam): tab
    /// [`Self::hybrid_search_bounded`] chalao. `Some` ho to `k` nateeje, ya jitni matching rows hain sab.
    #[allow(clippy::too_many_arguments)]
    pub fn checked_search<E: From<ModelError>>(
        &self,
        schema: &TableSchema,
        column: &str,
        query: &[f32],
        k: usize,
        opts: &CheckedOptions,
        test: impl Fn(&[Datum]) -> std::result::Result<bool, E>,
        work: &mut WorkMem,
    ) -> std::result::Result<Option<HybridResult>, E> {
        let vc = vector_col(schema, column, query)?;
        let strategy = if opts.partition.is_some() {
            HybridStrategy::Partition
        } else {
            HybridStrategy::PostFilter
        };
        let mut hits: Vec<(f32, Vec<u8>, Vec<Datum>)> = Vec::new();
        if k > 0 {
            let slot = self.db.index(vc)?;
            let beam = (k as f64 * POST_MARGIN / opts.share.clamp(1e-9, 1.0)) as usize;
            let part = opts.partition.as_ref().map(partition_value);
            // Lock ke andar sirf graph: rows ka padhna aur test baahar.
            let found = self.db.with_graph(&slot, |g| {
                let h = &g.hnsw;
                let (live, group) = match &part {
                    None => (h.len(), None),
                    Some(_) if !h.is_grouped() => return Ok(None), // purani settings wala graph
                    Some(p) => match g.parts.get(p) {
                        Some(&group) => (h.group_len(group), Some(group)),
                        None => (0, Some(0)), // is value ka koi vector graph mein nahi
                    },
                };
                let beam = beam.max(opts.ef).max(k);
                // Beam se chhota group (ya table): sab le lo, tab nateeja poora aur exact hai.
                let all = live <= beam;
                let ids: Vec<u64> = match group {
                    _ if live == 0 => Vec::new(),
                    Some(group) if all => h.group_ids(group),
                    None if all => g.rev.keys().copied().collect(),
                    Some(group) => ids(h.search_group(query, beam, beam, group)?),
                    None => ids(h.search(query, beam, beam, None)?),
                };
                // Graph ka kram exact ho to `k` milte hi ruk sakte hain; codes ho to rerank ke liye aur.
                let enough = g.candidates(k, beam);
                let pks: Vec<Vec<u8>> = ids.iter().filter_map(|n| g.rev.get(n).cloned()).collect();
                Ok(Some((pks, g.indexed_ts, all, enough)))
            })?;
            let Some((pks, indexed_ts, all, enough)) = found else {
                return Ok(None);
            };
            for pk in &pks {
                work.charge(key_bytes(pk)).map_err(ModelError::from)?;
            }
            let mut seen: HashSet<Vec<u8>> = HashSet::new();
            // `sorted` source se `limit` matching rows tak.
            let mut take = |source: Vec<Vec<u8>>, limit: usize| -> std::result::Result<(), E> {
                let mut passed = 0;
                for pk in source {
                    if passed >= limit {
                        break;
                    }
                    if seen.contains(&pk) {
                        continue;
                    }
                    let key = decode_key(&pk)?;
                    if let Some(row) = ModelStore::get_row(&self.txn, schema, &key)? {
                        // Vector `Null` (badal chuka) ho to nateeje mein nahi.
                        if let Some(Datum::Vector(v)) = row.get(vc.col) {
                            let d = distance(vc.metric, query, v);
                            if test(&row)? {
                                work.charge(key_bytes(&pk) + Datum::row_mem_bytes(&row))
                                    .map_err(ModelError::from)?;
                                passed += 1;
                                hits.push((d, pk.clone(), row));
                            }
                        }
                    }
                    seen.insert(pk);
                }
                Ok(())
            };
            // Pehle apne uncommitted writes, phir graph mein na lage commits (paas wale pehle), phir graph.
            let own = self.pending.iter();
            let own = own.filter(|op| op.index_id == vc.index_id && op.vector.is_some());
            take(own.map(|op| op.pk.clone()).collect(), usize::MAX)?;
            let delta = self.delta_scored(vc, indexed_ts, query, None)?;
            take(delta.into_iter().map(|(_, pk)| pk).collect(), k)?;
            take(pks, if all { usize::MAX } else { enough })?;
            if hits.len() < k && !all {
                return Ok(None);
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        hits.truncate(k);
        Ok(Some(HybridResult {
            hits: hits
                .into_iter()
                .map(|(distance, _, row)| HybridHit { row, distance })
                .collect(),
            strategy,
            matched: None,
        }))
    }
}

fn ids(found: Vec<(u64, f32)>) -> Vec<u64> {
    found.into_iter().map(|(id, _)| id).collect()
}
