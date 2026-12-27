//! Hybrid query: relational filter + vector nearest-neighbour, **ek snapshot par**.
//!
//! Raaste (kaun sa kab: [`FilterEstimate::choose`], numbers `docs/decisions/0054`):
//! - **PreFilter**: filter (index se) pehle, jo pks mile sirf unpar **exact** distance. Matching kam hon to tez aur
//!   bilkul sahi; graph banane ki zaroorat bhi nahi.
//! - **FilteredAnn**: matching zyada hon to HNSW search mein filter closure (node -> pk matching set mein hai?);
//!   `k` nateeje na milein to `ef` double karke dobara. Matching rows query se door hon to **Acorn**: sirf matching
//!   nodes par 2-hop walk.
//! - **PostFilter** / **Partition** ([`ModelTxn::checked_search`]): matching rows ki list banaye bina, graph (ya us
//!   partition ke graph) ke nazdeeki rows par seedha filter.
//!
//! Filter ka matching set is transaction ke snapshot se (apni likhi hui samet) aata hai, aur har nateeje ka vector
//! bhi wahin se verify hota hai (dekho `ann.rs`).

use std::collections::HashSet;

use wisedb_storage::WorkMem;

use crate::ann::{partition_value, vector_col, ModelTxn};
use crate::ann_search::IvfQuery;
use crate::datum::Datum;
use crate::encoding::{decode_key, encode_key};
use crate::error::{ModelError, Result};
use crate::hnsw::SearchStats;
use crate::ivf::nprobe_for_share;
use crate::keys::vector_prefix;
use crate::schema::{Quantization, TableSchema, VectorColDef};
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
    /// Matching ki ginti se `PreFilter` ya `FilteredAnn`.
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

// Planner ki kimat, microsecond mein (Day 63, `bench_ann_filter`: 1 thread, garam cache). Asal waqt machine aur vector
// ki lambai ke saath badalta hai; chunaav sirf inke aapsi anupaat se hota hai.
// Storage se ek row / vector padhna + exact distance.
const ROW_US: f64 = 30.0;
// Filter wale graph walk mein ek node.
const NODE_US: f64 = 0.6;
/// Secondary index se ek matching primary key nikaalna (µs).
pub const LIST_KEY_US: f64 = 2.0;
/// Poori table scan karke filter karna, har row (µs).
pub const SCAN_ROW_US: f64 = 5.0;

// `matched / rows` filter ke saath graph walk ka kharch. Beam ko `ef` maanne wale chahiye, to dekhe gaye nodes
// lagbhag `(ef / hissa)^0.7` se badhte hain; `rows` se zyada kabhi nahi.
fn walk_us(rows: f64, matched: f64, ef: usize) -> f64 {
    NODE_US * (60.0 * (ef as f64 * rows / matched.max(1.0)).powf(0.7)).min(rows)
}

/// Itni ya kam matching rows ho to sab par exact distance (`PreFilter`) graph walk se sasta hai. `rows` = table ki rows.
pub fn prefilter_threshold(rows: u64, ef: usize) -> usize {
    // `ROW_US * m = walk_us(m)` ka hal. `ef` se kam rows par graph ko bhi lagbhag sab dekhne padte hain.
    let rows = rows as f64;
    let bend = (NODE_US * 60.0 / ROW_US * (ef as f64 * rows).powf(0.7)).powf(1.0 / 1.7);
    (bend.min(NODE_US * rows / ROW_US) as usize).max(ef)
}

// IVF list ka ek vector: SIMD distance, vector RAM se (SIFT1M, 128d).
const LIST_VEC_US: f64 = 0.08;

// Filter ke saath IVF scan ka kharch: `share` hissa hi maanta ho to zyada lists.
fn lists_us(rows: f64, share: f64, nprobe: usize, nlist: usize) -> f64 {
    let nlist = nlist.max(1);
    LIST_VEC_US * rows * nprobe_for_share(nprobe, share).min(nlist) as f64 / nlist as f64
}

/// [`prefilter_threshold`], IVF index ke liye.
pub fn prefilter_threshold_ivf(rows: u64, k: usize, nprobe: usize, nlist: usize) -> usize {
    // `ROW_US * m = lists_us(m) + ROW_US * k` ka (lagbhag) hal, jahan lists `1 / sqrt(m / rows)` se badhti hain (sab lists tak hi).
    let one = LIST_VEC_US / ROW_US;
    let share = nprobe as f64 / nlist.max(1) as f64;
    (rows as f64 * (one * share).powf(2.0 / 3.0).min(one)) as usize + k
}

/// Filter wali search ke baare mein planner ko stats se kya pata hai.
#[derive(Clone, Copy, Debug)]
pub struct FilterEstimate {
    /// Table ki rows.
    pub rows: f64,
    /// Kitna hissa (0..=1) poora filter maanega.
    pub share: f64,
    /// Filter `partition column == value` maangta ho to us partition ka hissa (0..=1).
    pub partition: Option<f64>,
    /// Matching rows ki list banane ka kharch (µs).
    pub list_us: f64,
}

impl FilterEstimate {
    /// Sabse sasta raasta: `Partition` / `PostFilter` ([`ModelTxn::checked_search`]), ya `Auto` = matching rows ki list
    /// banao aur asli ginti se [`prefilter_threshold`] par `PreFilter` / `FilteredAnn`.
    ///
    /// `kind`: codes wale graph par `k` se zyada maanne wali rows padhni padti hain (rerank).
    pub fn choose(&self, k: usize, ef: usize, kind: Quantization) -> HybridStrategy {
        let rows = self.rows.max(1.0);
        let matched = (rows * self.share).clamp(1.0, rows);
        let k = kind.candidates(k, k * POST_MARGIN as usize);
        self.cheapest(k, walk_us(rows, matched, ef), 0.0)
    }

    /// [`Self::choose`], IVF index par: `nlist` mein se `nprobe` lists dekhi jaati hain. Partition wala raasta nahi.
    pub fn choose_ivf(&self, k: usize, nprobe: usize, nlist: usize) -> HybridStrategy {
        let scan = lists_us(self.rows.max(1.0), self.share, nprobe, nlist);
        let known = Self {
            partition: None,
            ..*self
        };
        known.cheapest(k, scan, scan)
    }

    // `walk` = filter ke saath index search ka kharch; `post_walk` = bina filter wali ka (graph mein rows padhne ke aage
    // na ke barabar, IVF mein nahi).
    fn cheapest(&self, k: usize, walk: f64, post_walk: f64) -> HybridStrategy {
        let rows = self.rows.max(1.0);
        let matched = (rows * self.share).clamp(1.0, rows);
        let k = k as f64;
        // Itne maanne wale milne tak nazdeek ki rows padho; `within` rows mein se `matched` maante hain.
        let checked = |within: f64| ROW_US * (k * within / matched).min(within);
        let search = (ROW_US * matched).min(walk + ROW_US * k);
        let mut best = (HybridStrategy::Auto, self.list_us + search);
        let post = (HybridStrategy::PostFilter, post_walk + checked(rows));
        let own = self.partition.map(|p| {
            let within = (rows * p).clamp(matched, rows);
            (HybridStrategy::Partition, checked(within))
        });
        for way in own.into_iter().chain([post]) {
            if way.1 < best.1 {
                best = way;
            }
        }
        best.0
    }
}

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
        // PreFilter ke alawa sab ko index chahiye.
        let slot = match strategy {
            HybridStrategy::PreFilter => None,
            _ => Some(self.db.index(vc)?),
        };
        let ivf = match &slot {
            Some(slot) if self.is_ivf(slot)? => Some(slot),
            _ => None,
        };
        // Graph se kitne nateeje maangne hain; expired (TTL) vectors nikalne par kam padein to double.
        let mut want = k;
        let mut scored = loop {
            if let Some(slot) = ivf {
                // IVF mein ek hi raasta: lists scan, filter saath-saath.
                strategy = HybridStrategy::FilteredAnn;
                let set: Option<HashSet<&[u8]>> = matching
                    .as_ref()
                    .map(|m| m.iter().map(Vec::as_slice).collect());
                let q = IvfQuery {
                    schema,
                    vc,
                    slot,
                    query,
                    only: set.as_ref(),
                };
                break self.ivf_search(&q, k, opts.ef, work)?;
            }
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
                        let h = g.hnsw()?;
                        let live = h.len().max(1);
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
                                (_, None) => h.search(query, take, ef, None)?,
                                // Groups wale graph mein 2-hop nahi: har group mein aam raasta.
                                (HybridStrategy::Acorn, Some(_)) if !h.is_grouped() => {
                                    h.search_acorn(query, take, ef, &accept, &seeds, true, &mut st)?
                                }
                                (_, Some(set)) => {
                                    let share = set.len() as f64 / live as f64;
                                    let (found, two_hop) = h.search_filtered(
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
                            if found.len() >= want || ef >= h.len().max(1) {
                                break found;
                            }
                            ef = ef.saturating_mul(2);
                        };
                        // Poore `want` mile aur graph mein aur bhi hain: aage maanga ja sakta hai.
                        let more = found.len() >= want && want < h.len();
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
            // Graph ke alag-thalag tukde hon (bahut door ke guchhe) to walk kuch matching rows tak pahunchta hi nahi:
            // ginti kam ho to sab par exact.
            let short = scored.len() < k.min(matched.unwrap_or(0));
            if strategy != HybridStrategy::PreFilter && short {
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
        let mut hits: Vec<Checked> = Vec::new();
        if k > 0 {
            let slot = self.db.index(vc)?;
            let beam = (k as f64 * POST_MARGIN / opts.share.clamp(1e-9, 1.0)) as usize;
            if self.is_ivf(&slot)? {
                if opts.partition.is_some() {
                    return Ok(None);
                }
                let q = IvfQuery {
                    schema,
                    vc,
                    slot: &slot,
                    query,
                    only: None,
                };
                let changes = self.ivf_changes(&q)?;
                let nprobe = nprobe_for_share(opts.ef, opts.share);
                let Some(probed) = self.ivf_probe(&q, &changes, beam.max(k), nprobe)? else {
                    return Ok(None);
                };
                for (_, pk) in &probed.found {
                    work.charge(key_bytes(pk)).map_err(ModelError::from)?;
                }
                let pks = |rows: Vec<(f32, Vec<u8>)>| rows.into_iter().map(|(_, pk)| pk).collect();
                let mut apart = changes.own;
                apart.extend(probed.newer);
                let mut check = |rows, limit| {
                    self.check_rows(schema, vc, query, rows, limit, &test, work, &mut hits)
                };
                check(apart, usize::MAX)?;
                check(pks(changes.delta), k)?;
                // Index se hi `k` chahiye: baaki do ki ginti uski kami chhupa deti.
                if check(pks(probed.found), k)? < k && !probed.complete {
                    return Ok(None);
                }
                return Ok(Some(checked_result(hits, k, strategy)));
            }
            let part = opts.partition.as_ref().map(partition_value);
            // Lock ke andar sirf graph: rows ka padhna aur test baahar.
            let found = self.db.with_graph(&slot, |g| {
                let h = g.hnsw()?;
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
                Ok(Some((pks, (g.indexed_ts, g.changed_ts), all, enough)))
            })?;
            let Some((mut pks, (indexed_ts, changed_ts), all, enough)) = found else {
                return Ok(None);
            };
            for pk in &pks {
                work.charge(key_bytes(pk)).map_err(ModelError::from)?;
            }
            let mut take = |source, limit| {
                self.check_rows(schema, vc, query, source, limit, &test, work, &mut hits)
            };
            // Pehle apne uncommitted writes, phir graph mein na lage commits (paas wale pehle), phir graph.
            let own = self.pending.iter();
            let own = own.filter(|op| op.index_id == vc.index_id && op.vector.is_some());
            let own: HashSet<Vec<u8>> = own.map(|op| op.pk.clone()).collect();
            let mut delta = self.delta_scored(vc, indexed_ts, query, None)?;
            delta.retain(|(_, pk)| !own.contains(pk));
            // Inki graph wali jagah purani hai: wahan se ginein to `enough` door ja chuki rows se bhar jaata, aur asli
            // paas wali rows chhoot jaatin. Delta mein paas wali `k` pehle hi le li.
            let moved: HashSet<&[u8]> = delta.iter().map(|(_, pk)| pk.as_slice()).collect();
            pks.retain(|pk| !moved.contains(pk.as_slice()) && !own.contains(pk));
            take(own.into_iter().collect(), usize::MAX)?;
            take(delta.into_iter().map(|(_, pk)| pk).collect(), k)?;
            let from_graph = take(pks, if all { usize::MAX } else { enough })?;
            // Beam ke baahar ki rows kisi ne nahi dekhi. Isliye graph se hi `k` chahiye: delta / apni writes se bhari
            // ginti ye kami chhupa deti.
            let cut_short = !all && from_graph < k;
            // Graph is snapshot ke baad badla: yahan dikhne wali rows usme se hat chuki ho sakti hain.
            let ahead = changed_ts > self.txn.read_ts().0 && hits.len() < k;
            if cut_short || ahead {
                return Ok(None);
            }
        }
        Ok(Some(checked_result(hits, k, strategy)))
    }

    // `source` (paas wale pehle) se `limit` tak wo rows jo snapshot mein hain aur `test` paar karti hain; kitni mili.
    #[allow(clippy::too_many_arguments)]
    fn check_rows<E: From<ModelError>>(
        &self,
        schema: &TableSchema,
        vc: &VectorColDef,
        query: &[f32],
        source: Vec<Vec<u8>>,
        limit: usize,
        test: &impl Fn(&[Datum]) -> std::result::Result<bool, E>,
        work: &mut WorkMem,
        hits: &mut Vec<Checked>,
    ) -> std::result::Result<usize, E> {
        let mut passed = 0;
        for pk in source {
            if passed >= limit {
                break;
            }
            let key = decode_key(&pk)?;
            let Some(row) = ModelStore::get_row(&self.txn, schema, &key)? else {
                continue;
            };
            // Vector `Null` (badal chuka) ho to nateeje mein nahi.
            if let Some(Datum::Vector(v)) = row.get(vc.col) {
                let d = distance(vc.metric, query, v);
                if test(&row)? {
                    work.charge(key_bytes(&pk) + Datum::row_mem_bytes(&row))
                        .map_err(ModelError::from)?;
                    passed += 1;
                    hits.push((d, pk, row));
                }
            }
        }
        Ok(passed)
    }
}

// Jaanchi hui row: doori, encoded pk, row.
type Checked = (f32, Vec<u8>, Vec<Datum>);

fn checked_result(mut hits: Vec<Checked>, k: usize, strategy: HybridStrategy) -> HybridResult {
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    hits.truncate(k);
    HybridResult {
        hits: hits
            .into_iter()
            .map(|(distance, _, row)| HybridHit { row, distance })
            .collect(),
        strategy,
        matched: None,
    }
}

fn ids(found: Vec<(u64, f32)>) -> Vec<u64> {
    found.into_iter().map(|(id, _)| id).collect()
}
