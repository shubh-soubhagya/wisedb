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

use crate::ann::{vector_col, ModelTxn};
use crate::datum::Datum;
use crate::encoding::{decode_key, encode_key};
use crate::error::Result;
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
    /// Filter closure ke saath HNSW.
    FilteredAnn,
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
        let strategy = match (opts.strategy, &matching) {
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
                    let (mut c, indexed_ts, more) = self.db.with_graph(&slot, |g| {
                        let mut ef = opts.ef.max(want);
                        let found = loop {
                            let accept = |node: u64| match &set {
                                None => true,
                                Some(set) => g
                                    .rev
                                    .get(&node)
                                    .is_some_and(|pk| set.contains(pk.as_slice())),
                            };
                            let found = g.hnsw.search(
                                query,
                                g.candidates(want, ef), // quantized: zyada candidates, neeche asli vectors se rerank
                                ef,
                                if set.is_some() { Some(&accept) } else { None },
                            )?;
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
                        Ok((c, g.indexed_ts, more))
                    })?;
                    wider = more;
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
}
