//! `Executor`: `Op` ko chalata hai. Har statement ek transaction mein chalta hai: session mein `Begin` se khuli ho
//! to wahi, warna auto-commit (nayi transaction, statement, commit).
//!
//! Planner `plan.rs` mein hai: pk / index prefix + range, aur ORDER BY index se ya sort se. Poora `Expr` hamesha
//! candidates par dobara lagta hai, to planner sirf "kitni rows padhni" tay karta hai, "kaun si sahi hain" nahi.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::Value;
use wisedb_lang::{Expr, IndexKind, KeySpec, Op, OrderKey, PathAssign, Projection, ReadCheck};
use wisedb_model::{
    ann_name, auto_ann_settings, default_nlist, prefilter_threshold, prefilter_threshold_disk,
    prefilter_threshold_ivf, CheckedOptions, ColType, ColumnDef, ConflictMode, DataModel, Datum,
    Filter, FilterEstimate, HnswSettings, HybridOptions, HybridResult, HybridStrategy, IndexDef,
    IvfSettings, JsonPath, MergeKind, Metric, ModelDb, ModelTxn, PathSeg, Spare, TableSchema,
    VectorColDef, DEFAULT_NPROBE, LIST_KEY_US, MAX_JSON_DEPTH, SCAN_ROW_US,
};
use wisedb_storage::{Component, MemoryAccountant, MemoryUsage, Reservation, Ts, WorkMem};

use crate::applier::{Applier, LocalApplier, PendingCommit};
use crate::cost;
use crate::error::{ExecError, Result};
use crate::eval::{columns as expr_columns, compare, eval, json_to_datum, RowView};
use crate::plan::{column_bounds, conjuncts, sorted, Plan};
use crate::session::{ExecLimits, QueryResult, Session};

/// Jab index par `ef` nahi diya: search ka default beam.
const DEFAULT_EF: usize = 64;

// DDL ka recall target; `fixed` = saath mein haath se di gayi search ki gehraai.
fn recall_target(recall: Option<usize>, fixed: Option<&str>) -> Result<Option<u8>> {
    match (recall, fixed) {
        (None, _) => Ok(None),
        (Some(1..=100), Some(fixed)) => Err(ExecError::BadValue(format!(
            "recall target aur {fixed} ek saath nahi"
        ))),
        (Some(p @ 1..=100), None) => Ok(Some(p as u8)),
        (Some(p), _) => Err(ExecError::BadValue(format!(
            "recall target 1..=100 percent, {p} mila"
        ))),
    }
}

/// Ops chalane wala. Stateless: sab halat `Session` aur database mein hai, to ek executor kai sessions ke liye chalta hai.
pub struct Executor {
    db: Arc<ModelDb>,
    applier: Box<dyn Applier>,
    /// Naye vector column ka metric (`CreateTable` mein metric likhne ka tareeka abhi nahi).
    default_metric: Metric,
    /// Scan source se ab tak kitni rows nikli (filter/limit se PEHLE). Lazy pipeline ka saboot: `limit 10` par ~10.
    rows_scanned: std::sync::atomic::AtomicU64,
    /// Memory ka bahi-khata (default: budget 0 = koi seema nahi).
    memory: Arc<MemoryAccountant>,
    /// Block cache ki asli capacity: dabav mein ghatate hain, hatne par isi tak wapas.
    cache_capacity: usize,
}

impl Drop for Executor {
    // Background auto-analyze database ko pakde rehta hai: executor ke saath wo bhi khatam ho.
    fn drop(&mut self) {
        self.db.wait_auto_analyze();
    }
}

// Ek script ke pipelined commits (dekho `execute_script`).
struct Pipeline {
    // Statement ka number aur uska abhi tak na-durable commit.
    commits: Vec<(usize, PendingCommit)>,
    // Aakhri commit ts: agla transaction yahan tak ka data dekhta hai.
    last: Ts,
    // Abhi chal raha statement.
    statement: usize,
    // Row locks ne jin commits ka fsync taala (decision 0055): jawab dene se pehle yahan tak durable hona zaroori.
    barrier: Arc<AtomicU64>,
    // Pehla statement jisne aisi (abhi na-durable ho sakti) value padhi.
    unstable_from: Option<usize>,
}

/// Pipeline ke upar wale ko row se kya chahiye. Baaki columns poore table scan mein decode nahi hote (`Null` aate hain).
#[derive(Clone, Default)]
pub(crate) struct Need<'a> {
    /// Padhe jaane wale columns ke naam (`None` = saare). Filter aur sort ke columns `pipeline` khud jodta hai.
    pub(crate) columns: Option<&'a [&'a str]>,
    /// Resume key chahiye (cursor)?
    pub(crate) key: bool,
    /// Kaam ho chuki rows ke buffer yahan wapas aate hain.
    pub(crate) spare: Spare,
}

impl<'a> Need<'a> {
    /// Sirf ye columns, bina resume key.
    pub(crate) fn columns(columns: &'a [&'a str]) -> Self {
        Self {
            columns: Some(columns),
            key: false,
            spare: Spare::default(),
        }
    }
}

/// Projection kin columns ko padhta hai (`None` = saare).
pub(crate) fn projected(p: &Projection) -> Option<Vec<&str>> {
    match p {
        Projection::All => None,
        Projection::Columns(cols) => Some(cols.iter().map(String::as_str).collect()),
        Projection::Paths(items) => Some(items.iter().map(|c| c.path.root()).collect()),
    }
}

/// Lazy rows ka stream: `(resume_key, row)`.
pub(crate) type Rows<'a> = Box<dyn Iterator<Item = Result<(Vec<u8>, Vec<Datum>)>> + 'a>;

impl Executor {
    /// `db` par executor, seedha (local) commit ke saath, vector metric Cosine.
    pub fn new(db: Arc<ModelDb>) -> Self {
        Self::with_applier(db, Box::new(LocalApplier))
    }

    /// Apne `Applier` ke saath (jaise Raft).
    pub fn with_applier(db: Arc<ModelDb>, applier: Box<dyn Applier>) -> Self {
        let cache_capacity = db.manager().engine().inner().block_cache_capacity();
        Self {
            memory: Arc::new(MemoryAccountant::new(0)),
            cache_capacity,
            db,
            applier,
            default_metric: Metric::Cosine,
            rows_scanned: std::sync::atomic::AtomicU64::new(0),
        }
    }

    // Key-only ginti bhi "padhi hui rows" mein.
    pub(crate) fn note_scanned(&self, n: usize) {
        self.rows_scanned
            .fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
    }

    /// Scan sources se ab tak nikli rows (filter/limit se pehle). Monitoring aur lazy-pipeline tests ke liye.
    pub fn rows_scanned(&self) -> u64 {
        self.rows_scanned.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Global memory accountant (budget ke saath) lagao.
    pub fn with_memory(mut self, memory: Arc<MemoryAccountant>) -> Self {
        self.memory = memory;
        self
    }

    /// Memory accountant ka handle (cluster mode ke txn buffers yahin gine jaate hain).
    pub fn memory(&self) -> Arc<MemoryAccountant> {
        Arc::clone(&self.memory)
    }

    /// Har hisse ki abhi ki RAM. Cache/memtable/index/HNSW ke numbers yahin taaza hote hain.
    pub fn memory_usage(&self) -> MemoryUsage {
        let storage = self.db.manager().engine().inner().memory_usage();
        self.memory.set(Component::BlockCache, storage.block_cache);
        self.memory.set(Component::Memtables, storage.memtables);
        self.memory.set(Component::TableMeta, storage.table_meta);
        self.memory.set(Component::Hnsw, self.db.ann_memory_bytes());
        self.memory.usage()
    }

    /// Budget ke paas hain? Pehle block cache ko `budget` ke 80% mein samane jitna ghatao (dabav hate to wapas badhta
    /// hai); phir bhi 90% ya upar ho to `Some(wajah)`: server naye requests mana kare.
    pub fn memory_pressure(&self) -> Option<String> {
        let budget = self.memory.budget();
        if budget == 0 {
            return None;
        }
        let usage = self.memory_usage();
        let soft = budget / 10 * 8;
        let others = usage.total() - usage.get(Component::BlockCache);
        let storage = self.db.manager().engine().inner();
        // Cache ko sirf utni jagah jo baaki sab ke baad soft seema tak bachti hai.
        let target = soft.saturating_sub(others).min(self.cache_capacity);
        if target != storage.block_cache_capacity() {
            storage.set_block_cache_capacity(target);
        }
        let total = self.memory_usage().total();
        (total >= budget / 10 * 9)
            .then(|| format!("memory budget ke paas: {total} / {budget} bytes"))
    }

    // Ek statement ka `work_mem` tracker (global ginti mein bhi).
    pub(crate) fn work_mem(&self, limit: Option<usize>) -> WorkMem {
        WorkMem::new(
            limit,
            Some(Reservation::new(
                Arc::clone(&self.memory),
                Component::QueryBuffers,
            )),
        )
    }

    // Stats statement ka nateeja: har hissa ek row, phir total aur budget.
    fn memory_rows(&self) -> QueryResult {
        let usage = self.memory_usage();
        let row = |name: &str, n: usize| {
            vec![
                Datum::Text(name.to_string()),
                Datum::Int(i64::try_from(n).unwrap_or(i64::MAX)),
            ]
        };
        let mut rows: Vec<Vec<Datum>> = Component::ALL
            .iter()
            .map(|&c| row(c.name(), usage.get(c)))
            .collect();
        rows.push(row("total", usage.total()));
        rows.push(row("budget", usage.budget));
        QueryResult::Rows {
            cols: vec!["component".into(), "bytes".into()],
            rows,
        }
    }

    // Conflict report: (table, key, conflicts). `key` Null = table ka kul.
    fn conflict_rows(&self) -> Result<QueryResult> {
        let rows = self
            .db
            .conflict_report()?
            .into_iter()
            .map(|r| {
                vec![
                    Datum::Text(r.table),
                    r.key.map_or(Datum::Null, Datum::Text),
                    Datum::Int(i64::try_from(r.conflicts).unwrap_or(i64::MAX)),
                ]
            })
            .collect();
        Ok(QueryResult::Rows {
            cols: vec!["table".into(), "key".into(), "conflicts".into()],
            rows,
        })
    }

    /// Naye vector columns ka metric badlo.
    pub fn with_default_metric(mut self, metric: Metric) -> Self {
        self.default_metric = metric;
        self
    }

    /// `op` chalao. Transaction ke niyam:
    /// - `Begin`/`Commit`/`Rollback`/`SetConsistency`: session par asar.
    /// - baaki: session ki transaction mein, ya (na ho to) auto-commit. Khuli transaction mein statement fail ho to
    ///   transaction khuli rehti hai (uska adha likha hissa bhi); `Rollback` karna user ka kaam hai.
    pub fn execute(&self, session: &mut Session, op: Op) -> Result<QueryResult> {
        self.execute_in(session, op, None)
    }

    /// `ops` ko order mein chalao (har ek `execute` jaisa), par commits **pipeline** karo: har commit ka fsync alag se
    /// rukne ke bajaye aakhir mein sabka ek saath `wait`, isliye ek client ke N txns N se bahut kam fsync mein aate hain.
    /// Script ke andar har transaction pichhle commits ko dekhta hai (read-your-writes).
    ///
    /// Lautata hai: pehle fail hue statement se PEHLE ke statements ke nateeje, aur wo error (`None` = sab safal). Jab ye
    /// lautta hai tab tak diye gaye har nateeje ka commit durable ho chuka hai.
    pub fn execute_script(
        &self,
        session: &mut Session,
        ops: Vec<Op>,
    ) -> (Vec<QueryResult>, Option<ExecError>) {
        let mut pipeline = Pipeline {
            commits: Vec::new(),
            // Ts(0) = abhi koi pipelined commit nahi.
            last: Ts(0),
            statement: 0,
            barrier: Arc::new(AtomicU64::new(0)),
            unstable_from: None,
        };
        let mut results = Vec::with_capacity(ops.len());
        let mut failed = None;
        for (n, op) in ops.into_iter().enumerate() {
            pipeline.statement = n;
            let outcome = self.execute_in(session, op, Some(&mut pipeline));
            if pipeline.barrier.load(Ordering::SeqCst) > 0 {
                pipeline.unstable_from.get_or_insert(n);
            }
            match outcome {
                Ok(r) => results.push(r),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        // Error ke baad bhi: pehle ke commits ho chuke hain, unka intezaar zaroori. Pehla wait-fail baaki error se upar
        // (wo statement pehle aata hai), aur uske nateeje se aage kuch nahi lautate.
        let mut broken = None;
        for (n, commit) in pipeline.commits {
            if let Err(e) = commit.wait() {
                broken = Some((n, e));
                break;
            }
        }
        // Lock ke waqt jo fsync taala tha wo yahan poora: iske bina koi padhi hui value client tak nahi jaati, chahe
        // script rollback / error / khuli transaction par khatam hui ho.
        let need = Ts(pipeline.barrier.load(Ordering::SeqCst));
        let barrier_failed = self.db.manager().wait_durable_ts(need).err();
        if let (Some(e), Some(from)) = (barrier_failed, pipeline.unstable_from) {
            // Khuli txn ke pins na-durable values hain: use bhi girao.
            session.abort_transaction();
            if broken.as_ref().is_none_or(|(n, _)| from < *n) {
                broken = Some((from, e.into()));
            }
        }
        // Script ke baad khuli reh gayi txn: agle (akele) statements aam tareeke se rukein.
        if let Some(txn) = session.txn.as_mut() {
            txn.defer_lock_durability(None);
        }
        if let Some((n, e)) = broken {
            results.truncate(n);
            return (results, Some(e));
        }
        (results, failed)
    }

    // Pipeline ho to commit_async + handle yaad rakho; warna seedha commit.
    fn commit(&self, txn: ModelTxn, pipeline: Option<&mut Pipeline>) -> Result<()> {
        match pipeline {
            None => {
                self.applier.commit(txn)?;
            }
            Some(p) => {
                let commit = self.applier.commit_async(txn)?;
                p.last = p.last.max(commit.ts());
                p.commits.push((p.statement, commit));
            }
        }
        // 10% badal chuka ho to stats background mein (query path nahi rukta)
        self.db.maybe_auto_analyze();
        Ok(())
    }

    // Naya transaction: pipeline mein pichhle commits dikhne chahiye.
    fn begin(&self, pipeline: Option<&mut Pipeline>) -> ModelTxn {
        match pipeline {
            Some(p) if p.last > Ts(0) => self.db.begin_after(p.last),
            _ => self.db.begin(),
        }
    }

    fn execute_in(
        &self,
        session: &mut Session,
        op: Op,
        mut pipeline: Option<&mut Pipeline>,
    ) -> Result<QueryResult> {
        match op {
            Op::Begin => {
                if session.txn.is_some() {
                    return Err(ExecError::TransactionOpen);
                }
                session.txn = Some(self.begin(pipeline));
                session.txn_started = Some(std::time::Instant::now());
                session.txn_mem = None;
                Ok(QueryResult::Ok)
            }
            Op::Commit => {
                let mut txn = session.txn.take().ok_or(ExecError::NoTransaction)?;
                // Commit ke waqt jo level laagu hai wahi (statement ke beech badla ho to aakhri).
                txn.set_durability(session.requested_durability());
                // Write set commit ke poora hone tak RAM mein hai: reservation uske baad chhodo.
                let held = session.txn_mem.take();
                self.commit(txn, pipeline)?;
                drop(held);
                Ok(QueryResult::Ok)
            }
            Op::Rollback => {
                session
                    .txn
                    .take()
                    .ok_or(ExecError::NoTransaction)?
                    .rollback();
                session.txn_mem = None;
                Ok(QueryResult::Ok)
            }
            Op::SetConsistency(level) => {
                session.consistency = Some(level);
                Ok(QueryResult::Ok)
            }
            Op::SetDurability(level) => {
                session.durability = Some(level);
                Ok(QueryResult::Ok)
            }
            op => {
                // Server ki per-request seemayein (deadline: scan beech mein rukta hai; max_rows: bada nateeja error).
                let limits = session.limits;
                // Stats: kisi txn/snapshot ki zaroorat nahi.
                if matches!(op, Op::ShowMemory) {
                    return Ok(self.memory_rows());
                }
                if matches!(op, Op::ShowConflicts) {
                    let out = self.conflict_rows()?;
                    check_rows(&out, limits.max_rows)?;
                    return Ok(out);
                }
                if let Some(txn) = session.txn.as_mut() {
                    if let Some(p) = &pipeline {
                        txn.defer_lock_durability(Some(Arc::clone(&p.barrier)));
                    }
                    let mut work = self.work_mem(limits.work_mem);
                    txn.set_deadline(limits.deadline);
                    txn.set_max_write_bytes(limits.max_txn_bytes);
                    let out = self.run(txn, op, &mut work);
                    let bytes = txn.write_bytes();
                    // Write set seema paar: adhoora statement commit na ho sake, poori txn rollback. Deadlock victim /
                    // lock timeout bhi: locks chhootne chahiye.
                    if matches!(&out, Err(e) if e.is_lock_abort() || matches!(e, ExecError::TxnTooLarge { .. }))
                    {
                        session.abort_transaction();
                        return out;
                    }
                    session
                        .txn_mem
                        .get_or_insert_with(|| {
                            Reservation::new(Arc::clone(&self.memory), Component::TxnBuffers)
                        })
                        .resize(bytes);
                    let out = out?;
                    check_rows(&out, limits.max_rows)?;
                    return Ok(out);
                }
                // Lock sirf transaction tak jeeta hai: auto-commit mein wo turant chhoot jaata.
                if matches!(op, Op::LockRows { .. }) {
                    return Err(ExecError::NoTransaction);
                }
                // Day 42: kahin row lock ho to op ki copy rakho: locked row par ruk kar conflict hua to statement dobara.
                let locks = self.db.manager().has_row_locks();
                let mut op = Some(op);
                // Pichhli koshishon mein jin locked keys par atke the: ab pehle hi lock karo (padhai abhi ki hogi).
                let mut prelock: BTreeSet<Vec<u8>> = BTreeSet::new();
                loop {
                    // Auto-commit: error par txn drop = rollback.
                    let mut txn = self.begin(pipeline.as_deref_mut());
                    if let Some(p) = &pipeline {
                        txn.defer_lock_durability(Some(Arc::clone(&p.barrier)));
                    }
                    txn.set_deadline(limits.deadline);
                    txn.set_max_write_bytes(limits.max_txn_bytes);
                    for key in &prelock {
                        txn.lock_key(key)?;
                    }
                    let next = if locks { op.clone() } else { op.take() };
                    let Some(next) = next else {
                        return Err(ExecError::Unsupported(
                            "statement dobara nahi chal sakta".into(),
                        ));
                    };
                    let mut work = self.work_mem(limits.work_mem);
                    let out = self.run(&mut txn, next, &mut work)?;
                    txn.set_durability(session.requested_durability());
                    // Commit se PEHLE: bade nateeje wala statement kuch likhta bhi nahi.
                    check_rows(&out, limits.max_rows)?;
                    let mut held =
                        Reservation::new(Arc::clone(&self.memory), Component::TxnBuffers);
                    held.grow(txn.write_bytes());
                    match self.commit(txn, pipeline.as_deref_mut()) {
                        Ok(()) => return Ok(out),
                        Err(e) => match e.locked_key() {
                            // Har dohrav mein nayi key: loop khatam hota hi hai.
                            Some(key) if op.is_some() && prelock.insert(key.to_vec()) => {}
                            _ => return Err(e),
                        },
                    }
                }
            }
        }
    }

    /// Neeche ka database (snapshot dump/restore, Raft ke liye).
    pub fn db(&self) -> &Arc<ModelDb> {
        &self.db
    }

    /// Cluster transaction ka ek read (leader par, apne snapshot mein): nateeja, aur uske [`ReadCheck`] jo commit par
    /// jaanche jaayenge. Sirf `Fetch`, `Aggregate`, `GetKv`: ANN search har node ke apne graph se chalti hai, to uska
    /// nateeja replicas par dobara jaanchne layak nahi. `max_bytes` = hash hone wale data ki seema.
    pub fn read_checked(
        &self,
        limits: ExecLimits,
        op: Op,
        max_bytes: usize,
    ) -> Result<(QueryResult, Vec<ReadCheck>, usize)> {
        if !matches!(op, Op::Fetch { .. } | Op::Aggregate(_) | Op::GetKv { .. }) {
            return Err(ExecError::Unsupported(
                "cluster transaction mein sirf fetch, aggregate aur kv get padh sakte hain".into(),
            ));
        }
        let mut txn = self.db.begin();
        txn.set_deadline(limits.deadline);
        let mut work = self.work_mem(limits.work_mem);
        let out = self.run(&mut txn, op, &mut work)?;
        check_rows(&out, limits.max_rows)?;
        let mut checks = Vec::new();
        let mut used = 0usize;
        // Read set pehle nikalo: `digest` khud bhi padhta hai.
        for (start, end) in txn.read_set() {
            let (digest, bytes) =
                txn.digest(&start, end.as_deref(), max_bytes.saturating_sub(used))?;
            used += bytes + start.len() + end.as_ref().map_or(0, Vec::len);
            checks.push(ReadCheck { start, end, digest });
        }
        Ok((out, checks, used))
    }

    /// Kya `checks` ka data abhi bhi wahi hai? Badla ho to [`ExecError::StaleRead`]. Read-only cluster transaction ka
    /// commit (likhne ko kuch nahi, to Raft log ki zaroorat nahi) isse ek hi snapshot par sab jaanchta hai.
    pub fn validate_reads(&self, checks: &[ReadCheck]) -> Result<()> {
        verify_reads(&self.db.begin(), checks)
    }

    /// `ops` ko **ek hi transaction** mein chalao: sab hon ya kuch nahi. `meta` keys usi commit mein likhi jaati hain
    /// (Raft ka "ye entry apply ho gayi" marker data ke saath atomic rahe, warna crash par double-apply ho sakta hai).
    /// Control ops (`Begin` wagairah) yahan nahi chalte. Koi op fail ho to transaction drop = kuch nahi likha.
    pub fn execute_atomic(
        &self,
        ops: Vec<Op>,
        meta: &[(Vec<u8>, Vec<u8>)],
    ) -> Result<Vec<QueryResult>> {
        self.run_atomic(self.db.begin(), ops, meta)
    }

    /// `execute_atomic`, par "abhi" (TTL ke liye) caller ka diya hua `now` (wall-clock seconds). Raft apply iske
    /// bina nahi chalta: har replica ki apni ghadi se expiry alag nateeja deti.
    pub fn execute_atomic_at(
        &self,
        ops: Vec<Op>,
        meta: &[(Vec<u8>, Vec<u8>)],
        now: u64,
    ) -> Result<Vec<QueryResult>> {
        self.run_atomic(self.db.begin_at_time(now), ops, meta)
    }

    // Diye gaye transaction mein saare ops + meta, phir commit.
    fn run_atomic(
        &self,
        mut txn: ModelTxn,
        ops: Vec<Op>,
        meta: &[(Vec<u8>, Vec<u8>)],
    ) -> Result<Vec<QueryResult>> {
        let mut out = Vec::with_capacity(ops.len());
        for op in ops {
            if matches!(
                op,
                Op::Begin
                    | Op::Commit
                    | Op::Rollback
                    | Op::SetConsistency(_)
                    | Op::SetDurability(_)
                    | Op::AdminAddNode { .. }
                    | Op::AdminRemoveNode { .. }
                    | Op::AdminStatus
                    // Row lock ka matlab khuli interactive transaction; replicated batch mein nahi.
                    | Op::LockRows { .. }
            ) {
                return Err(ExecError::Unsupported(
                    "atomic batch mein control op nahi chalta".into(),
                ));
            }
            // Raft apply / embedded batch: koi node-local seema nahi (har node par nateeja ek jaisa hona chahiye).
            out.push(self.run(&mut txn, op, &mut WorkMem::unlimited())?);
        }
        for (k, v) in meta {
            txn.meta_put(k, v)?;
        }
        self.applier.commit(txn)?;
        self.db.maybe_auto_analyze();
        Ok(out)
    }

    /// Sirf `meta` keys likho (jab entry ka asar nahi hua, par apply hui maani jaaye).
    pub fn write_meta(&self, meta: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        let mut txn = self.db.begin();
        for (k, v) in meta {
            txn.meta_put(k, v)?;
        }
        self.applier.commit(txn)?;
        Ok(())
    }

    // `table`, par doosre module (stream) ke liye bhi.
    pub(crate) fn table_of(&self, txn: &ModelTxn, name: &str) -> Result<TableSchema> {
        self.table(txn, name)
    }

    fn table(&self, txn: &ModelTxn, name: &str) -> Result<TableSchema> {
        txn.get_table(name)?
            .ok_or_else(|| ExecError::NoSuchTable(name.to_string()))
    }

    fn run(&self, txn: &mut ModelTxn, op: Op, work: &mut WorkMem) -> Result<QueryResult> {
        // Auto-analyze ki ginti (Day 56). Rollback hua to thodi zyada ginti: bas ek analyze jaldi.
        let written = match &op {
            Op::Insert { table, .. }
            | Op::Remove { table, .. }
            | Op::Modify { table, .. }
            | Op::Merge { table, .. }
            | Op::Update { table, .. } => Some(table.clone()),
            _ => None,
        };
        let out = self.apply(txn, op, work)?;
        if let (Some(table), QueryResult::Affected(n)) = (written, &out) {
            self.db.note_changes(&table, *n);
        }
        Ok(out)
    }

    fn apply(&self, txn: &mut ModelTxn, op: Op, work: &mut WorkMem) -> Result<QueryResult> {
        match op {
            Op::CreateTable {
                name,
                model,
                cols,
                keys,
                durability,
                compaction,
                default_ttl,
            } => {
                let mut schema = self.build_schema(name, model, cols, &keys)?;
                schema.durability = durability;
                // Table ka default TTL (Day 51); insert apna TTL de to wo jeetta hai.
                schema.default_ttl_secs = default_ttl;
                txn.create_table_with(schema, compaction)?;
                Ok(QueryResult::Ok)
            }
            Op::Analyze { table } => {
                let schema = self.table(txn, &table)?;
                txn.analyze(&schema)?;
                Ok(QueryResult::Ok)
            }
            Op::Explain(inner) => self.explain(txn, *inner, work),
            Op::Aggregate(q) => {
                let out = self.aggregate(txn, &q, work)?;
                Ok(QueryResult::Rows {
                    cols: out.cols,
                    rows: out.rows,
                })
            }
            Op::DropTable { name } => {
                if txn.get_table(&name)?.is_none() {
                    return Err(ExecError::NoSuchTable(name));
                }
                txn.drop_table(&name)?;
                Ok(QueryResult::Ok)
            }
            Op::CreateIndex { table, col, kind } => {
                match kind {
                    // Index ka naam = column ka naam.
                    IndexKind::Secondary => {
                        let schema = self.table(txn, &table)?;
                        let vector = schema
                            .vector_cols
                            .iter()
                            .find(|v| schema.columns[v.col].name == col);
                        match vector {
                            // Day 66: vector column par bina type ke index = khud chuno.
                            Some(v) => {
                                let rows = txn.count_rows(&schema)? as u64;
                                let usage = self.memory_usage();
                                let free = (usage.budget > 0)
                                    .then(|| usage.budget.saturating_sub(usage.total()) as u64);
                                let settings = auto_ann_settings(rows, usize::from(v.dim), free);
                                txn.enable_ann(&table, &col, settings)?;
                            }
                            None => {
                                txn.create_index(&table, &col, &col)?;
                            }
                        }
                    }
                    // Composite / desc / unique: naam columns (aur disha) se banta hai, jaise "unique:a,b-".
                    IndexKind::Ordered {
                        first_desc,
                        more,
                        unique,
                    } => {
                        self.table(txn, &table)?;
                        let mut cols = vec![(col.as_str(), first_desc)];
                        cols.extend(more.iter().map(|k| (k.col.as_str(), k.desc)));
                        let parts: Vec<String> = cols
                            .iter()
                            .map(|(c, desc)| format!("{c}{}", if *desc { "-" } else { "" }))
                            .collect();
                        let prefix = if unique { "unique:" } else { "" };
                        let name = format!("{prefix}{}", parts.join(","));
                        txn.create_index_with(&table, &name, &cols, unique)?;
                    }
                    IndexKind::Hnsw {
                        m,
                        ef,
                        recall,
                        quantization,
                        partition,
                    } => {
                        let schema = self.table(txn, &table)?;
                        let partition = match partition {
                            None => None,
                            Some(name) => {
                                let at = schema.columns.iter().position(|c| c.name == name);
                                Some(at.ok_or_else(|| ExecError::NoSuchColumn {
                                    table: table.clone(),
                                    column: name,
                                })?)
                            }
                        };
                        let settings = HnswSettings {
                            m,
                            ef,
                            recall: recall_target(recall, ef.map(|_| "ef"))?,
                            quantization,
                            partition,
                            ..HnswSettings::default()
                        };
                        txn.enable_ann(&table, &col, settings)?;
                    }
                    IndexKind::DiskAnn { m, ef } => {
                        self.table(txn, &table)?;
                        let settings = HnswSettings {
                            m,
                            ef,
                            disk_ann: true,
                            ..HnswSettings::default()
                        };
                        txn.enable_ann(&table, &col, settings)?;
                    }
                    IndexKind::Ivf {
                        nlist,
                        nprobe,
                        recall,
                    } => {
                        self.table(txn, &table)?;
                        let settings = HnswSettings {
                            recall: recall_target(recall, nprobe.map(|_| "nprobe"))?,
                            ivf: Some(IvfSettings { nlist, nprobe }),
                            ..HnswSettings::default()
                        };
                        txn.enable_ann(&table, &col, settings)?;
                    }
                    IndexKind::Inverted { path } => {
                        let schema = self.table(txn, &table)?;
                        create_inverted(txn, &schema, path)?;
                    }
                }
                Ok(QueryResult::Ok)
            }
            Op::Insert {
                table,
                cols,
                rows,
                ttl,
            } => {
                let schema = self.table(txn, &table)?;
                self.insert(txn, &schema, &cols, rows, ttl)
            }
            Op::Fetch {
                table,
                cols,
                filter,
                limit,
                order,
            } => {
                let schema = self.table(txn, &table)?;
                let query = (filter.as_ref(), order.as_slice(), limit);
                let used = projected(&cols);
                let rows = self.select_columns(txn, &schema, query, used.as_deref(), work)?;
                let names = out_columns(&schema);
                let (cols, rows) = project(&schema, &names, rows, &cols)?;
                Ok(QueryResult::Rows { cols, rows })
            }
            Op::Remove { table, filter } => {
                let schema = self.table(txn, &table)?;
                let rows = self.select(txn, &schema, Some(&filter), &[], None, work)?;
                for row in &rows {
                    self.delete(txn, &schema, row)?;
                }
                Ok(QueryResult::Affected(rows.len()))
            }
            Op::Modify { table, set, filter } => {
                let schema = self.table(txn, &table)?;
                self.modify(txn, &schema, &set, &filter, work)
            }
            Op::Nearest {
                table,
                col,
                query,
                k,
                filter,
            } => {
                let schema = self.table(txn, &table)?;
                let (out, _) =
                    self.nearest(txn, &schema, &col, &query, k, filter.as_ref(), work)?;
                Ok(out)
            }
            Op::PutKv { key, value } => {
                txn.kv_put(&key, &value)?;
                Ok(QueryResult::Ok)
            }
            Op::GetKv { key } => Ok(QueryResult::Value(txn.kv_get(&key)?)),
            // Atomic batch ke andar bhi chal sakta hai (sirf padhta hai).
            Op::ShowMemory => Ok(self.memory_rows()),
            Op::ShowConflicts => self.conflict_rows(),
            Op::CheckReads { checks } => {
                verify_reads(txn, &checks)?;
                Ok(QueryResult::Ok)
            }
            Op::LockRows {
                table,
                cols,
                filter,
                limit,
            } => {
                let schema = self.table(txn, &table)?;
                let rows = self.lock_rows(txn, &schema, filter.as_ref(), limit, work)?;
                let names = out_columns(&schema);
                let (cols, rows) = project(&schema, &names, rows, &cols)?;
                Ok(QueryResult::Rows { cols, rows })
            }
            Op::Merge { table, set, filter } => {
                let schema = self.table(txn, &table)?;
                self.merge(txn, &schema, &set, &filter, work)
            }
            Op::Update { table, set, filter } => {
                let schema = self.table(txn, &table)?;
                self.update(txn, &schema, &set, &filter, work)
            }
            Op::SetConflictMode { table, mode } => {
                self.table(txn, &table)?;
                txn.set_conflict_mode(&table, mode)?;
                Ok(QueryResult::Ok)
            }
            // Ye sab `execute` mein pehle hi sambhal liye jaate hain.
            Op::Begin
            | Op::Commit
            | Op::Rollback
            | Op::SetConsistency(_)
            | Op::SetDurability(_) => Err(ExecError::Unsupported("control op run() mein".into())),
            // Admin ops cluster server (Raft node) ka kaam hain; akela executor unhe nahi chala sakta.
            Op::AdminAddNode { .. } | Op::AdminRemoveNode { .. } | Op::AdminStatus => Err(
                ExecError::Unsupported("admin command sirf cluster mode mein chalta hai".into()),
            ),
        }
    }

    // ---- CreateTable
    fn build_schema(
        &self,
        name: String,
        model: DataModel,
        cols: Vec<ColumnDef>,
        keys: &KeySpec,
    ) -> Result<TableSchema> {
        let idx = |names: &[String]| -> Result<Vec<usize>> {
            names
                .iter()
                .map(|n| {
                    cols.iter().position(|c| &c.name == n).ok_or_else(|| {
                        ExecError::BadValue(format!("key column `{n}` columns mein nahi"))
                    })
                })
                .collect()
        };
        let (primary_key, partition_key, clustering_key) = match model {
            DataModel::Relational => (idx(&keys.primary)?, vec![], vec![]),
            DataModel::WideColumn => (vec![], idx(&keys.partition)?, idx(&keys.clustering)?),
            DataModel::Document => (vec![], vec![], vec![]),
        };
        // Vector columns relational table par hi (model validate wahi tay karta hai).
        let vector_cols = cols
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c.ty {
                ColType::Vector { dim } => Some(VectorColDef {
                    col: i,
                    dim,
                    metric: self.default_metric,
                    index_id: 0,
                    hnsw: None,
                }),
                _ => None,
            })
            .collect();
        let clustering_desc = vec![false; clustering_key.len()];
        Ok(TableSchema {
            id: 0,
            name,
            model,
            columns: cols,
            primary_key,
            partition_key,
            clustering_key,
            vector_cols,
            indexes: vec![],
            inverted: vec![],
            clustering_desc,
            // Caller (`CreateTable`) bharta hai.
            durability: None,
            conflict_mode: ConflictMode::default(),
            default_ttl_secs: None,
        })
    }

    // ---- Insert
    fn insert(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        cols: &[String],
        rows: Vec<Vec<Datum>>,
        ttl: Option<u64>,
    ) -> Result<QueryResult> {
        let n = rows.len();
        if schema.model == DataModel::Document {
            return self.insert_docs(txn, schema, cols, rows, ttl);
        }
        let idx = column_indices(schema, cols)?;
        for row in rows {
            if row.len() != cols.len() {
                return Err(ExecError::BadValue(format!(
                    "{} column diye, row mein {} value",
                    cols.len(),
                    row.len()
                )));
            }
            // Schema ke order mein poori row; jo diya nahi wo Null (nullable check model karta hai).
            let mut full = vec![Datum::Null; schema.columns.len()];
            for (&i, v) in idx.iter().zip(row) {
                full[i] = coerce(&schema.columns[i], v)?;
            }
            match schema.model {
                DataModel::Relational => txn.insert_row_with_ttl(schema, full, ttl)?,
                _ => {
                    let part = pick(&full, &schema.partition_key);
                    let clust = pick(&full, &schema.clustering_key);
                    let cells: Vec<(&str, Datum)> = (0..full.len())
                        // Sirf diye hue cells (wide-column mein Null cell nahi hota: na diya = hai hi nahi).
                        .filter(|i| {
                            idx.contains(i)
                                && !schema.partition_key.contains(i)
                                && !schema.clustering_key.contains(i)
                        })
                        .map(|i| (schema.columns[i].name.as_str(), full[i].clone()))
                        .collect();
                    // Key columns diye hi hone chahiye (Null key bekaar).
                    for &k in schema.partition_key.iter().chain(&schema.clustering_key) {
                        if !idx.contains(&k) {
                            return Err(ExecError::BadValue(format!(
                                "key column `{}` dena zaroori hai",
                                schema.columns[k].name
                            )));
                        }
                    }
                    txn.put_cells_with_ttl(schema, &part, &clust, &cells, ttl)?;
                }
            }
        }
        Ok(QueryResult::Affected(n))
    }

    // Document: (id, doc) do columns. `doc` Text mein JSON ya seedha Json.
    fn insert_docs(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        cols: &[String],
        rows: Vec<Vec<Datum>>,
        ttl: Option<u64>,
    ) -> Result<QueryResult> {
        let pos = |name: &str| cols.iter().position(|c| c == name);
        let (Some(ip), Some(dp), 2) = (pos("id"), pos("doc"), cols.len()) else {
            return Err(ExecError::BadValue(
                "document insert mein columns `id` aur `doc` hone chahiye".into(),
            ));
        };
        let n = rows.len();
        for row in rows {
            if row.len() != 2 {
                return Err(ExecError::BadValue("row mein 2 values chahiye".into()));
            }
            let doc = match &row[dp] {
                Datum::Json(v) => v.clone(),
                Datum::Text(s) => serde_json::from_str(s)
                    .map_err(|e| ExecError::BadValue(format!("doc JSON nahi hai: {e}")))?,
                other => {
                    return Err(ExecError::BadValue(format!(
                        "doc Text/Json hona chahiye, {} mila",
                        other.type_name()
                    )))
                }
            };
            txn.put_doc_with_ttl(schema, &row[ip], &doc, ttl)?;
        }
        Ok(QueryResult::Affected(n))
    }

    // ---- row chunna (relational / wide / document). Rows hamesha `out_columns` ke order mein.
    //
    // Teen hisse: (1) `plan_select` (plan.rs) = kaunsa source (kuch padhe bina), (2) `pipeline` = lazy iterator
    // `source -> filter` (-> sort), (3) `select` = us par `limit` laga kar collect. `limit` iterator ka `take` hai,
    // isliye index order mile to limit poori hote hi source aage nahi padha jaata.

    // Plan ka source, lazy. `after` = pichhli row ki resume key (cursor): us ke BAAD se. Item = (resume_key, row).
    // Ek-row wale sources (pk/doc id) ki resume key khaali hai; `after` diya ho to wo pehle hi de chuke, to khaali.
    pub(crate) fn open_source<'a>(
        &self,
        txn: &'a ModelTxn,
        schema: &'a TableSchema,
        plan: &Plan,
        after: Option<&[u8]>,
        // (kaunse columns, resume key?): sirf poore table scan par lagta hai, baaki sources poori row dete hain.
        (wanted, key, spare): (Option<Vec<bool>>, bool, Spare),
    ) -> Result<Rows<'a>> {
        let single = |row: Option<Vec<Datum>>| -> Rows<'a> {
            if after.is_some() {
                return Box::new(std::iter::empty());
            }
            Box::new(row.into_iter().map(|r| Ok((Vec::new(), r))))
        };
        Ok(match plan {
            Plan::Pk(pk) => single(txn.get_row(schema, pk)?),
            Plan::PkRange(range) => Box::new(
                txn.scan_pk_range_iter(schema, range, after)?
                    .map(|i| i.map_err(ExecError::from)),
            ),
            Plan::Index { index, range } => Box::new(
                txn.scan_index_range_iter(schema, index, range, after)?
                    .map(|i| i.map_err(ExecError::from)),
            ),
            Plan::Inverted(probe) => {
                // index sirf pks deta hai; row yahan se, aur poora filter `pipeline` mein dobara.
                let pks = txn.scan_inverted_iter(schema, probe, after)?;
                let document = schema.model == DataModel::Document;
                Box::new(pks.filter_map(move |item| {
                    let row = item.and_then(|(key, pk)| {
                        let row = match (document, pk.first()) {
                            (true, Some(id)) => txn
                                .get_doc(schema, id)?
                                .map(|d| vec![id.clone(), Datum::Json(d)]),
                            _ => txn.get_row(schema, &pk)?,
                        };
                        Ok(row.map(|row| (key, row)))
                    });
                    // locked key jiski row ab nahi rahi: chhod do
                    row.map_err(ExecError::from).transpose()
                }))
            }
            // sort ko filter ke BAAD chalna hai: `pipeline` sambhalta hai
            Plan::Sorted { .. } => {
                return Err(ExecError::Unsupported("sort source nahi hai".into()))
            }
            Plan::Full => Box::new(
                txn.scan_rows_projected(schema, after, wanted, key, spare)?
                    .map(|i| i.map_err(ExecError::from)),
            ),
            Plan::Partition(part) => {
                let ncols = schema.columns.len();
                // Closure plan se bahar zinda rehti hai: partition ki apni copy.
                let part_owned = part.clone();
                Box::new(txn.scan_partition_iter(schema, part, after)?.map(move |i| {
                    let (k, wr) = i?;
                    // WideRow ko `columns` ke order ki row mein badlo (partition + clustering + cells).
                    let mut row = vec![Datum::Null; ncols];
                    for (&c, v) in schema.partition_key.iter().zip(&part_owned) {
                        row[c] = v.clone();
                    }
                    for (&c, v) in schema.clustering_key.iter().zip(wr.clustering) {
                        row[c] = v;
                    }
                    for (name, v) in wr.cells {
                        if let Some(c) = schema.columns.iter().position(|c| c.name == name) {
                            row[c] = v;
                        }
                    }
                    Ok((k, row))
                }))
            }
            Plan::DocId(id) => single(
                txn.get_doc(schema, id)?
                    .map(|d| vec![id.clone(), Datum::Json(d)]),
            ),
            Plan::DocFull => Box::new(txn.scan_docs_iter(schema, after)?.map(|i| {
                let (k, (id, d)) = i?;
                Ok((k, vec![id, Datum::Json(d)]))
            })),
        })
    }

    // `source -> filter` ka lazy pipeline (`Plan::Sorted` par uske upar sort, jo `page` rows tak rakhta hai). Source se jitni rows nikli, `rows_scanned` mein ginti jaati hain (limit ke
    // baad scan ruka ya nahi, test isse dekhte hain).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pipeline<'a>(
        &'a self,
        txn: &'a ModelTxn,
        schema: &'a TableSchema,
        plan: &Plan,
        filter: Option<&'a Expr>,
        after: Option<&[u8]>,
        page: Option<usize>,
        need: Need<'_>,
        work: &mut WorkMem,
    ) -> Result<Rows<'a>> {
        if let Plan::Sorted { source, keys } = plan {
            // sort ko apne columns aur pk (barabari par order) bhi chahiye
            let columns: Option<Vec<&str>> = need.columns.map(|c| {
                let pk = schema.primary_key.iter().map(|&i| &*schema.columns[i].name);
                let order = keys.iter().map(|k| k.col.as_str());
                c.iter().copied().chain(order).chain(pk).collect()
            });
            let need = Need {
                columns: columns.as_deref(),
                key: false,
                spare: Spare::default(),
            };
            // andar ka scan poora (resume key sort key par lagti hai, source par nahi)
            let inner = self.pipeline(txn, schema, source, filter, None, None, need, work)?;
            return sorted(inner, schema, keys, after, page, work);
        }
        let wanted = need.columns.map(|columns| {
            let mut used = Vec::new();
            if let Some(f) = filter {
                expr_columns(f, &mut used);
            }
            let read = |name: &str| columns.contains(&name) || used.iter().any(|u| u == name);
            schema.columns.iter().map(|c| read(&c.name)).collect()
        });
        let source = self.open_source(
            txn,
            schema,
            plan,
            after,
            (wanted, need.key, need.spare.clone()),
        )?;
        let counter = &self.rows_scanned;
        let counted = source.inspect(move |item| {
            if item.is_ok() {
                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        });
        let Some(f) = filter else {
            return Ok(Box::new(counted));
        };
        // Document mein anjaan field "match nahi" hai, baaki models mein galat column pehle hi pakda ja chuka.
        let strict = schema.model != DataModel::Document;
        Ok(Box::new(counted.filter_map(move |item| match item {
            Err(e) => Some(Err(e)),
            Ok((key, row)) => {
                let keep = eval(f, &RowRef { schema, row: &row }, strict);
                match keep {
                    Ok(true) => Some(Ok((key, row))),
                    Ok(false) => {
                        // giri hui row ka buffer agli row ke liye
                        need.spare.set(row);
                        None
                    }
                    Err(e) => Some(Err(e)),
                }
            }
        })))
    }

    // Poori rows ek Vec mein (Remove/Modify jaise kaam ke liye: unhe poora set chahiye, aur ve txn badalte hain).
    fn select(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        filter: Option<&Expr>,
        order: &[OrderKey],
        limit: Option<usize>,
        work: &mut WorkMem,
    ) -> Result<Vec<Vec<Datum>>> {
        self.select_columns(txn, schema, (filter, order, limit), None, work)
    }

    // `select`, par sirf `columns` padhe jaate hain (`None` = saare); baaki columns `Null` ho sakte hain.
    fn select_columns(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        (filter, order, limit): (Option<&Expr>, &[OrderKey], Option<usize>),
        columns: Option<&[&str]>,
        work: &mut WorkMem,
    ) -> Result<Vec<Vec<Datum>>> {
        let need = columns.map_or(Need::default(), Need::columns);
        let plan = self.plan_select(schema, filter, order, limit)?;
        // sort wale plan ki rows buffer bharte waqt hi gin li jaati hain
        let presorted = matches!(plan, Plan::Sorted { .. });
        let rows = self.pipeline(txn, schema, &plan, filter, None, limit, need, work)?;
        // `take` limit par iterator ko aage nahi badhne deta.
        let rows: Box<dyn Iterator<Item = _>> = match limit {
            Some(l) => Box::new(rows.take(l)),
            None => rows,
        };
        // Har row buffer mein judne se PEHLE ginti: seema paar hote hi scan ruk jaata hai.
        rows.map(|r| {
            let (_, row) = r?;
            if !presorted {
                work.charge(Datum::row_mem_bytes(&row))?;
            }
            Ok(row)
        })
        .collect()
    }

    // Day 42: pehle snapshot se candidates, phir key order mein lock (ek statement ke andar ulta order nahi), phir lock ke
    // waqt ki row par filter dobara. Jo row ab nahi rahi / match nahi karti wo nateeje mein nahi (lock phir bhi rehta hai).
    // Jo row snapshot ke baad match karne lagi wo nahi milti.
    fn lock_rows(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        filter: Option<&Expr>,
        limit: Option<usize>,
        work: &mut WorkMem,
    ) -> Result<Vec<Vec<Datum>>> {
        let key_cols: &[usize] = match schema.model {
            DataModel::Relational => &schema.primary_key,
            // Document row = (id, doc).
            DataModel::Document => &[0],
            DataModel::WideColumn => {
                return Err(ExecError::Unsupported(
                    "row lock wide-column table par abhi nahi".into(),
                ))
            }
        };
        let mut targets = Vec::new();
        for row in self.select(txn, schema, filter, &[], limit, work)? {
            let pk = pick(&row, key_cols);
            targets.push((wisedb_model::row_lock_key(schema, &pk)?, pk));
        }
        targets.sort_by(|a, b| a.0.cmp(&b.0));
        let strict = schema.model != DataModel::Document;
        let mut out = Vec::with_capacity(targets.len());
        for (_, pk) in targets {
            let row = match schema.model {
                DataModel::Relational => txn.lock_row(schema, &pk)?,
                _ => txn
                    .lock_doc(schema, &pk[0])?
                    .map(|d| vec![pk[0].clone(), Datum::Json(d)]),
            };
            let Some(row) = row else { continue };
            let keep = match filter {
                Some(f) => eval(f, &RowRef { schema, row: &row }, strict)?,
                None => true,
            };
            if keep {
                out.push(row);
            }
        }
        Ok(out)
    }

    fn delete(&self, txn: &mut ModelTxn, schema: &TableSchema, row: &[Datum]) -> Result<()> {
        match schema.model {
            DataModel::Relational => {
                txn.delete_row(schema, &pick(row, &schema.primary_key))?;
            }
            DataModel::WideColumn => {
                txn.delete_wide_row(
                    schema,
                    &pick(row, &schema.partition_key),
                    &pick(row, &schema.clustering_key),
                )?;
            }
            DataModel::Document => {
                txn.delete_doc(schema, &row[0])?;
            }
        }
        Ok(())
    }

    fn modify(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        set: &[(String, Datum)],
        filter: &Expr,
        work: &mut WorkMem,
    ) -> Result<QueryResult> {
        // Document mein top-level field badalna bhi partial update hi hai.
        if schema.model == DataModel::Document {
            let set: Vec<PathAssign> = set
                .iter()
                .map(|(name, v)| PathAssign {
                    path: JsonPath::key(name.clone()),
                    merge: None,
                    value: v.clone(),
                })
                .collect();
            return self.update(txn, schema, &set, filter, work);
        }
        let mut changes = Vec::new();
        for (name, v) in set {
            let i = schema
                .columns
                .iter()
                .position(|c| &c.name == name)
                .ok_or_else(|| ExecError::NoSuchColumn {
                    table: schema.name.clone(),
                    column: name.clone(),
                })?;
            let is_key = schema.primary_key.contains(&i)
                || schema.partition_key.contains(&i)
                || schema.clustering_key.contains(&i);
            if is_key {
                return Err(ExecError::BadValue(format!(
                    "key column `{name}` badla nahi ja sakta"
                )));
            }
            changes.push((i, coerce(&schema.columns[i], v.clone())?));
        }
        let rows = self.select(txn, schema, Some(filter), &[], None, work)?;
        let n = rows.len();
        for mut row in rows {
            for (i, v) in &changes {
                row[*i] = v.clone();
            }
            if schema.model == DataModel::Relational {
                txn.upsert_row(schema, row)?;
            } else {
                let cells: Vec<(&str, Datum)> = changes
                    .iter()
                    .map(|(i, _)| (schema.columns[*i].name.as_str(), row[*i].clone()))
                    .collect();
                txn.put_cells(
                    schema,
                    &pick(&row, &schema.partition_key),
                    &pick(&row, &schema.clustering_key),
                    &cells,
                )?;
            }
        }
        Ok(QueryResult::Affected(n))
    }

    // ---- Merge (Day 41). Sirf merge wale assignments + relational table = blind merge (row likhe bina padhe maane
    // jaati hai). Warna (seedha set saath mein, ya wide-column) aam read-modify-write: nateeja wahi, bas conflict check ke
    // saath.
    fn merge(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        set: &[(String, Option<MergeKind>, Datum)],
        filter: &Expr,
        work: &mut WorkMem,
    ) -> Result<QueryResult> {
        // Document: JSON bytes par blind merge operator nahi hai, to read-modify-write (conflict check ke saath).
        if schema.model == DataModel::Document {
            let set: Vec<PathAssign> = set
                .iter()
                .map(|(name, merge, v)| PathAssign {
                    path: JsonPath::key(name.clone()),
                    merge: *merge,
                    value: v.clone(),
                })
                .collect();
            return self.update(txn, schema, &set, filter, work);
        }
        let mut changes = Vec::new();
        for (name, kind, v) in set {
            let i = schema
                .columns
                .iter()
                .position(|c| &c.name == name)
                .ok_or_else(|| ExecError::NoSuchColumn {
                    table: schema.name.clone(),
                    column: name.clone(),
                })?;
            let column = &schema.columns[i];
            let is_key = schema.primary_key.contains(&i)
                || schema.partition_key.contains(&i)
                || schema.clustering_key.contains(&i);
            if is_key {
                return Err(ExecError::BadValue(format!(
                    "key column `{name}` badla nahi ja sakta"
                )));
            }
            // Set-append ki value array ka ek element hai: column (Json) ke type mein mat badlo.
            let value = match kind {
                Some(MergeKind::SetAppend) => v.clone(),
                _ => coerce(column, v.clone())?,
            };
            if let Some(kind) = kind {
                wisedb_model::merge::check_merge(schema, i, *kind, &value)?;
            }
            changes.push((i, *kind, value));
        }
        let merges: Vec<(usize, MergeKind, Datum)> = changes
            .iter()
            .filter_map(|(i, kind, v)| kind.map(|k| (*i, k, v.clone())))
            .collect();
        let blind = schema.model == DataModel::Relational && merges.len() == changes.len();
        // Filter sirf key columns dekhta ho to row ki value par koi faisla nirbhar nahi: ye read conflict set mein
        // nahi. Warna (jaise `stock > 0`) normal read, taaki baasi value par faisla commit na ho.
        let keys_only = {
            let mut used = Vec::new();
            crate::eval::columns(filter, &mut used);
            used.iter().all(|c| {
                schema
                    .primary_key
                    .iter()
                    .any(|&i| &schema.columns[i].name == c)
            })
        };
        if blind && keys_only {
            txn.set_read_tracking(false);
        }
        let rows = self.select(txn, schema, Some(filter), &[], None, work);
        txn.set_read_tracking(true);
        let rows = rows?;
        let n = rows.len();
        // Set-append sirf array (ya null) par: abhi dikh rahi value se write time par saaf error.
        for row in &rows {
            for (i, kind, _) in &merges {
                let array_or_null = matches!(&row[*i], Datum::Null | Datum::Json(Value::Array(_)));
                if *kind == MergeKind::SetAppend && !array_or_null {
                    return Err(ExecError::BadValue(format!(
                        "`{}` JSON array nahi hai",
                        schema.columns[*i].name
                    )));
                }
            }
        }
        for mut row in rows {
            if blind {
                txn.merge_row(schema, &pick(&row, &schema.primary_key), &merges)?;
                continue;
            }
            for (i, kind, v) in &changes {
                row[*i] = match kind {
                    Some(kind) => wisedb_model::merge::merge_datum(&row[*i], *kind, v),
                    None => v.clone(),
                };
            }
            if schema.model == DataModel::Relational {
                txn.upsert_row(schema, row)?;
            } else {
                let cells: Vec<(&str, Datum)> = changes
                    .iter()
                    .map(|(i, ..)| (schema.columns[*i].name.as_str(), row[*i].clone()))
                    .collect();
                txn.put_cells(
                    schema,
                    &pick(&row, &schema.partition_key),
                    &pick(&row, &schema.clustering_key),
                    &cells,
                )?;
            }
        }
        Ok(QueryResult::Affected(n))
    }

    // ---- Partial update (Day 54). Read-modify-write ek hi transaction mein: row padhi (conflict set / row lock ke saath),
    // JSON badla, poori row likhi. Do txns ek hi row ke alag paths badlein to ek ko Conflict milta hai, koi update
    // chupchap nahi khota. Pehle saari nayi rows banti hain, phir likhti hain: beech ki row par error ho to is statement
    // ka kuch nahi likha jaata.
    fn update(
        &self,
        txn: &mut ModelTxn,
        schema: &TableSchema,
        set: &[PathAssign],
        filter: &Expr,
        work: &mut WorkMem,
    ) -> Result<QueryResult> {
        let targets = targets(schema, set)?;
        let rows = self.select(txn, schema, Some(filter), &[], None, work)?;
        let n = rows.len();
        let mut new_rows = Vec::with_capacity(n);
        for mut row in rows {
            for t in &targets {
                t.apply(&mut row)?;
            }
            for t in &targets {
                if let Datum::Json(v) = &row[t.col] {
                    if wisedb_model::json_path::json_depth(v) > MAX_JSON_DEPTH {
                        return Err(ExecError::BadValue(format!(
                            "JSON bahut gehra (adhiktam {MAX_JSON_DEPTH} level)"
                        )));
                    }
                }
            }
            new_rows.push(row);
        }
        for row in new_rows {
            match schema.model {
                DataModel::Relational => txn.upsert_row(schema, row)?,
                DataModel::WideColumn => {
                    let cells: Vec<(&str, Datum)> = targets
                        .iter()
                        .map(|t| (schema.columns[t.col].name.as_str(), row[t.col].clone()))
                        .collect();
                    txn.put_cells(
                        schema,
                        &pick(&row, &schema.partition_key),
                        &pick(&row, &schema.clustering_key),
                        &cells,
                    )?;
                }
                // Document row = (id, doc).
                DataModel::Document => match &row[1] {
                    Datum::Json(doc) => txn.put_doc(schema, &row[0], doc)?,
                    _ => return Err(ExecError::BadValue("document JSON nahi hai".into())),
                },
            }
        }
        Ok(QueryResult::Affected(n))
    }

    // ---- Nearest: ANN (agar index bana) ya exact; filter ho to hybrid.
    #[allow(clippy::too_many_arguments)]
    fn nearest(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        col: &str,
        query: &[f32],
        k: usize,
        filter: Option<&Expr>,
        work: &mut WorkMem,
        // doosri value: filter tha to asal mein chali hybrid strategy
    ) -> Result<(QueryResult, Option<HybridStrategy>)> {
        if schema.model != DataModel::Relational {
            return Err(ExecError::Unsupported(
                "nearest sirf relational table ke vector column par".into(),
            ));
        }
        let ci = schema
            .columns
            .iter()
            .position(|c| c.name == col)
            .ok_or_else(|| ExecError::NoSuchColumn {
                table: schema.name.clone(),
                column: col.to_string(),
            })?;
        let vc = schema
            .vector_cols
            .iter()
            .find(|v| v.col == ci)
            .ok_or_else(|| ExecError::BadValue(format!("`{col}` vector column nahi")))?;
        // Recall target ho to index ka auto-tuned `ef` (IVF: `nprobe`), warna DDL wala / default.
        let ef = match vc.hnsw {
            Some(h) if h.recall.is_some() => txn.tuned_ef(schema, col, k)?,
            Some(h) => h.ivf.map_or(h.ef, |ivf| ivf.nprobe),
            None => None,
        }
        .unwrap_or(match vc.ivf() {
            Some(_) => DEFAULT_NPROBE,
            None => DEFAULT_EF,
        });
        let cols = schema.columns.iter().map(|c| c.name.clone()).collect();
        let mut used = None;
        let rows: Vec<(Vec<Datum>, f32)> = match filter {
            None if vc.hnsw.is_some() => {
                let mut out = Vec::new();
                for h in txn.vector_search_ann(schema, col, query, k, ef)? {
                    if let Some(r) = txn.get_row(schema, &h.pk)? {
                        work.charge(Datum::row_mem_bytes(&r))?;
                        out.push((r, h.distance));
                    }
                }
                out
            }
            None => {
                let mut out = Vec::new();
                for h in txn.vector_search(schema, col, query, k)? {
                    if let Some(r) = txn.get_row(schema, &h.pk)? {
                        work.charge(Datum::row_mem_bytes(&r))?;
                        out.push((r, h.distance));
                    }
                }
                out
            }
            Some(f) => {
                let found = self.nearest_where(txn, schema, vc, query, k, ef, f, work)?;
                used = Some(found.strategy);
                found
                    .hits
                    .into_iter()
                    .map(|h| (h.row, h.distance))
                    .collect()
            }
        };
        Ok((QueryResult::Scored { cols, rows }, used))
    }

    // Filter wali nearest search (Day 63). Stats se sabse sasta raasta; `checked_search` pakka jawab na de paaye (rows
    // query se door, ya stats purane) to matching rows ki list wala raasta, jo hamesha chalta hai.
    #[allow(clippy::too_many_arguments)]
    fn nearest_where(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        vc: &VectorColDef,
        query: &[f32],
        k: usize,
        ef: usize,
        f: &Expr,
        work: &mut WorkMem,
    ) -> Result<HybridResult> {
        let col = &schema.columns[vc.col].name;
        let in_graph = self.db.ann_len(vc.index_id).map(|n| n as u64);
        // Khaali table par bane stats se kuch pata nahi chalta.
        let stats = self.db.table_stats(schema).filter(|s| s.rows > 0);
        // IVF index ki lists (DDL se, warna rows se).
        let lists = |ivf: IvfSettings, rows: u64| ivf.nlist.unwrap_or(default_nlist(rows as usize));
        if let Some(hnsw) = vc.hnsw {
            // Anjaan column jaisi galti yahin pakdi jaati hai, chahe koi row padhi jaaye ya nahi.
            let source = self.plan_select(schema, Some(f), &[], None)?;
            let mut conj = Vec::new();
            conjuncts(f, &mut conj);
            let value = vc.partition().and_then(|c| {
                let value = column_bounds(schema.columns.get(c)?, &conj).eq?;
                Some((c, value))
            });
            let (strategy, share) = match &stats {
                Some(s) => {
                    let share = (cost::estimate_rows(schema, s, Some(f)) / s.rows as f64).min(1.0);
                    let partition = value.as_ref().map(|(c, v)| cost::eq_fraction(s, *c, v));
                    let rows = s.rows.max(in_graph.unwrap_or(0)) as f64;
                    let list_us = match indexed_eq(schema, f) {
                        Some(_) => LIST_KEY_US * rows * share,
                        None => {
                            let part = cost::scan_share(schema, s, &source, share);
                            SCAN_ROW_US * rows * part
                        }
                    };
                    let known = FilterEstimate {
                        rows,
                        share,
                        partition,
                        list_us,
                    };
                    let chosen = match hnsw.ivf {
                        Some(ivf) => known.choose_ivf(k, ef, lists(ivf, rows as u64)),
                        None => known.choose(k, ef, hnsw.quantization),
                    };
                    match (chosen, partition) {
                        (HybridStrategy::Partition, Some(p)) => {
                            (HybridStrategy::Partition, (share / p).min(1.0))
                        }
                        (strategy, _) => (strategy, share),
                    }
                }
                // Stats nahi: partition ka apna graph phir bhi achha daanv hai, baaki list se.
                None if value.is_some() => {
                    let alone = matches!(f, Expr::Cmp { .. });
                    let share = if alone { 1.0 } else { cost::DEFAULT_EQ };
                    (HybridStrategy::Partition, share)
                }
                None => (HybridStrategy::Auto, 0.0),
            };
            if strategy != HybridStrategy::Auto {
                let opts = CheckedOptions {
                    ef,
                    share,
                    partition: value
                        .filter(|_| strategy == HybridStrategy::Partition)
                        .map(|(_, v)| v),
                };
                let test = |row: &[Datum]| eval(f, &RowRef { schema, row }, true);
                if let Some(found) = txn.checked_search(schema, col, query, k, &opts, test, work)? {
                    return Ok(found);
                }
            }
        }
        let plan = self.plan_filter(txn, schema, f, work)?;
        let opts = HybridOptions {
            ef,
            // Index na ho to exact (matching rows par), warna Auto.
            strategy: if vc.hnsw.is_some() {
                HybridStrategy::Auto
            } else {
                HybridStrategy::PreFilter
            },
            prefilter_threshold: match in_graph.or(stats.map(|s| s.rows)) {
                Some(rows) => match vc.ivf() {
                    Some(ivf) => prefilter_threshold_ivf(rows, k, ef, lists(ivf, rows)),
                    None if vc.is_disk_ann() => prefilter_threshold_disk(rows, k, ef),
                    None => prefilter_threshold(rows, ef),
                },
                None => HybridOptions::default().prefilter_threshold,
            },
        };
        Ok(txn.hybrid_search_bounded(schema, col, query, k, &plan, &opts, work)?)
    }

    // ---- EXPLAIN (Day 56): statement chalao (sirf read), plan, andaazan rows (stats hon to) aur asli rows batao.
    fn explain(&self, txn: &ModelTxn, op: Op, work: &mut WorkMem) -> Result<QueryResult> {
        // Day 66: nearest kis vector index se chala.
        let mut index = Datum::Null;
        let (plan, estimate, actual) = match op {
            Op::Fetch {
                table,
                filter,
                limit,
                order,
                ..
            } => {
                let schema = self.table(txn, &table)?;
                let plan = self.plan_select(&schema, filter.as_ref(), &order, limit)?;
                let estimate = self.db.table_stats(&schema).map(|s| {
                    let mut rows = crate::cost::estimate_rows(&schema, &s, filter.as_ref());
                    if plan.is_point() {
                        rows = rows.min(1.0);
                    }
                    rows.min(limit.map_or(f64::MAX, |l| l as f64))
                });
                let rows = self.select(txn, &schema, filter.as_ref(), &order, limit, work)?;
                // Day 57: sort + limit = sirf n rows ka buffer.
                (plan.describe_limited(limit), estimate, rows.len())
            }
            Op::Nearest {
                table,
                col,
                query,
                k,
                filter,
            } => {
                let schema = self.table(txn, &table)?;
                let estimate = self.db.table_stats(&schema).map(|s| {
                    crate::cost::estimate_rows(&schema, &s, filter.as_ref()).min(k as f64)
                });
                let (out, used) =
                    self.nearest(txn, &schema, &col, &query, k, filter.as_ref(), work)?;
                let plan = match (used, filter.as_ref()) {
                    // In dono mein filter seedha nazdeeki rows par lagta hai, koi scan nahi.
                    (
                        Some(s @ (HybridStrategy::PostFilter | HybridStrategy::Partition)),
                        Some(_),
                    ) => format!("Nearest[{s:?}] filter=RowCheck"),
                    (Some(strategy), Some(f)) => {
                        let source = self.plan_select(&schema, Some(f), &[], None)?;
                        format!("Nearest[{strategy:?}] filter={}", source.describe())
                    }
                    _ => "Nearest".into(),
                };
                let vc = schema
                    .vector_cols
                    .iter()
                    .find(|v| schema.columns[v.col].name == col);
                if let Some(vc) = vc {
                    let mut text = ann_name(vc.hnsw.as_ref()).to_string();
                    if let Some(h) = vc.hnsw {
                        // Recall target ho to wahi andaazan recall hai; bina target ke dawa nahi karte.
                        if let Some(r) = h.recall {
                            text.push_str(&format!(" target_recall={r}%"));
                        }
                        match h.ivf {
                            Some(ivf) => text.push_str(&format!(
                                " nprobe={}",
                                ivf.nprobe.unwrap_or(DEFAULT_NPROBE)
                            )),
                            None => text.push_str(&format!(" ef={}", h.ef.unwrap_or(DEFAULT_EF))),
                        }
                    }
                    index = Datum::Text(text);
                }
                let n = match out {
                    QueryResult::Scored { rows, .. } => rows.len(),
                    _ => 0,
                };
                (plan, estimate, n)
            }
            Op::Aggregate(q) => {
                let out = self.aggregate(txn, &q, work)?;
                (out.plan, out.estimate, out.rows.len())
            }
            _ => {
                return Err(ExecError::Unsupported(
                    "explain sirf read statement (fetch / nearest) ka".into(),
                ))
            }
        };
        let int = |n: usize| Datum::Int(i64::try_from(n).unwrap_or(i64::MAX));
        Ok(QueryResult::Rows {
            cols: vec![
                "plan".into(),
                "estimated_rows".into(),
                "actual_rows".into(),
                "index".into(),
            ],
            rows: vec![vec![
                Datum::Text(plan),
                estimate.map_or(Datum::Null, |e| int(e.round() as usize)),
                int(actual),
                index,
            ]],
        })
    }

    // Expr -> model ka `Filter`: ek indexed `==` seedha index se, baaki sab ke liye matching pks scan se.
    fn plan_filter(
        &self,
        txn: &ModelTxn,
        schema: &TableSchema,
        f: &Expr,
        work: &mut WorkMem,
    ) -> Result<Filter> {
        if let Some((ix, value)) = indexed_eq(schema, f) {
            return Ok(Filter::IndexEq {
                index: ix.name.clone(),
                value: coerce(&schema.columns[ix.col], value.clone())?,
            });
        }
        let rows = self.select(txn, schema, Some(f), &[], None, work)?;
        Ok(Filter::PkIn(
            rows.iter().map(|r| pick(r, &schema.primary_key)).collect(),
        ))
    }
}

// Poora filter ek hi `indexed column == value` hai?
fn indexed_eq<'a>(schema: &'a TableSchema, f: &'a Expr) -> Option<(&'a IndexDef, &'a Datum)> {
    let Expr::Cmp {
        col,
        op: wisedb_lang::CmpOp::Eq,
        value,
    } = f
    else {
        return None;
    };
    let mut indexes = schema.indexes.iter();
    let ix = indexes.find(|ix| &schema.columns[ix.col].name == col)?;
    Some((ix, value))
}

// Likhe hue path ko (column, andar ka path) mein todo. Relational: pehla segment JSON column. Document: `doc.x` = `x`.
fn create_inverted(txn: &mut ModelTxn, schema: &TableSchema, path: Option<JsonPath>) -> Result<()> {
    let (column, inner) = if schema.model == DataModel::Document {
        let segs = match path {
            Some(p) if p.root() == "id" => {
                return Err(ExecError::BadValue(
                    "`id` par inverted index bekaar hai (wo key hai)".into(),
                ))
            }
            Some(p) if p.root() == "doc" => p.rest().to_vec(),
            Some(p) => p.segs,
            None => Vec::new(),
        };
        (None, segs)
    } else {
        let Some(p) = path else {
            return Err(ExecError::BadValue(
                "relational table par inverted index ko JSON column chahiye".into(),
            ));
        };
        // galat column / non-JSON column ke andar path yahin saaf error
        check_path(schema, &p)?;
        (Some(p.root().to_string()), p.rest().to_vec())
    };
    let inner = (!inner.is_empty()).then_some(JsonPath { segs: inner });
    txn.create_inverted_index(&schema.name, column.as_deref(), inner.as_ref())?;
    Ok(())
}

// Nateeje mein rows `max` se zyada ho to `TooManyRows` (chupchap kaatna nahi: client ko adhura nateeja sahi na lage).
fn check_rows(out: &QueryResult, max: Option<usize>) -> Result<()> {
    let n = match out {
        QueryResult::Rows { rows, .. } => rows.len(),
        QueryResult::Scored { rows, .. } => rows.len(),
        QueryResult::Ok | QueryResult::Affected(_) | QueryResult::Value(_) => return Ok(()),
    };
    match max {
        Some(m) if n > m => Err(ExecError::TooManyRows(n, m)),
        _ => Ok(()),
    }
}

// Result ke column naam.
pub(crate) fn out_columns(schema: &TableSchema) -> Vec<String> {
    match schema.model {
        DataModel::Document => vec!["id".into(), "doc".into()],
        _ => schema.columns.iter().map(|c| c.name.clone()).collect(),
    }
}

fn pick(row: &[Datum], idx: &[usize]) -> Vec<Datum> {
    idx.iter().map(|&i| row[i].clone()).collect()
}

// Naamon ko column indices mein; anjaan ya dohra naam error.
fn column_indices(schema: &TableSchema, names: &[String]) -> Result<Vec<usize>> {
    let mut out: Vec<usize> = Vec::new();
    for n in names {
        let i = schema
            .columns
            .iter()
            .position(|c| &c.name == n)
            .ok_or_else(|| ExecError::NoSuchColumn {
                table: schema.name.clone(),
                column: n.clone(),
            })?;
        if out.contains(&i) {
            return Err(ExecError::BadValue(format!("column `{n}` do baar")));
        }
        out.push(i);
    }
    Ok(out)
}

// Ek update target: row ka kaun sa column, uske andar kahan, kya karna hai.
struct Target<'a> {
    col: usize,
    // Column ke andar ka path (khaali = poora column).
    inner: &'a [PathSeg],
    merge: Option<MergeKind>,
    // Poore column wali value (column ke type mein) aur JSON ke andar wali value.
    value: Datum,
    json: Value,
}

impl Target<'_> {
    fn apply(&self, row: &mut [Datum]) -> Result<()> {
        // poora column: seedha set ya Day 41 jaisa merge
        let set_append = self.merge == Some(MergeKind::SetAppend);
        if self.inner.is_empty() && !set_append {
            row[self.col] = match self.merge {
                Some(kind) => wisedb_model::merge::merge_datum(&row[self.col], kind, &self.value),
                None => self.value.clone(),
            };
            return Ok(());
        }
        let mut doc = match std::mem::replace(&mut row[self.col], Datum::Null) {
            Datum::Null => Value::Null,
            Datum::Json(v) => v,
            other => {
                return Err(ExecError::BadValue(format!(
                    "JSON chahiye tha, {} mila",
                    other.type_name()
                )))
            }
        };
        let slot = wisedb_model::json_path::slot_mut(&mut doc, self.inner)?;
        change(slot, self.merge, &self.json)?;
        row[self.col] = Datum::Json(doc);
        Ok(())
    }
}

// JSON ke andar ki ek jagah par set / merge. Galat type par saaf error (purana data chupchap overwrite nahi).
fn change(slot: &mut Value, merge: Option<MergeKind>, value: &Value) -> Result<()> {
    let bad = |why: &str| Err(ExecError::BadValue(why.to_string()));
    let Some(kind) = merge else {
        *slot = value.clone();
        return Ok(());
    };
    match kind {
        // array mein unique jodo; gayab / null = naya array
        MergeKind::SetAppend => match slot {
            Value::Null => *slot = Value::Array(vec![value.clone()]),
            Value::Array(items) => {
                if !items.contains(value) {
                    items.push(value.clone());
                }
            }
            _ => return bad("set-append sirf JSON array par"),
        },
        MergeKind::AddInt => {
            let Some(add) = value.as_i64() else {
                return bad("add ko poora number chahiye");
            };
            match slot {
                Value::Null => *slot = Value::from(add),
                other => match other.as_i64() {
                    Some(old) => *other = Value::from(old.saturating_add(add)),
                    None => return bad("add sirf integer field par"),
                },
            }
        }
        MergeKind::Max | MergeKind::Min => {
            if !(value.is_number() || value.is_string()) {
                return bad("max / min ko number ya string chahiye");
            }
            if slot.is_null() {
                *slot = value.clone();
                return Ok(());
            }
            let comparable =
                (slot.is_number() && value.is_number()) || (slot.is_string() && value.is_string());
            let order = comparable
                .then(|| compare(&json_to_datum(slot), &json_to_datum(value)))
                .flatten();
            let Some(order) = order else {
                return bad("max / min: field ki kism value se alag hai");
            };
            let replace = match kind {
                MergeKind::Max => order.is_lt(),
                _ => order.is_gt(),
            };
            if replace {
                *slot = value.clone();
            }
        }
    }
    Ok(())
}

// Literal / param ko JSON value mein. Text string hi rehta hai (andar parse nahi): object / array chahiye to JSON param.
fn to_json(d: &Datum) -> Result<Value> {
    Ok(match d {
        Datum::Null => Value::Null,
        Datum::Bool(b) => Value::from(*b),
        Datum::Int(i) => Value::from(*i),
        Datum::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .ok_or_else(|| ExecError::BadValue("NaN / infinity JSON mein nahi".into()))?,
        Datum::Text(s) => Value::from(s.as_str()),
        Datum::Json(j) => j.clone(),
        // `[1,2]` literal f32 vector banta hai: JSON mein chupchap float ban jaata, isliye mana
        Datum::Bytes(_) | Datum::Vector(_) => {
            return Err(ExecError::BadValue(format!(
                "JSON ke andar {} nahi (array ke liye JSON param do)",
                d.type_name()
            )))
        }
    })
}

/// Path is table par chal sakta hai? Document: koi bhi. Baaki: pehla segment column, aur andar jaana ho to JSON column.
pub(crate) fn check_path(schema: &TableSchema, path: &JsonPath) -> Result<usize> {
    if schema.model == DataModel::Document {
        return Ok(1);
    }
    let i = schema
        .columns
        .iter()
        .position(|c| c.name == path.root())
        .ok_or_else(|| ExecError::NoSuchColumn {
            table: schema.name.clone(),
            column: path.root().to_string(),
        })?;
    if !path.rest().is_empty() && schema.columns[i].ty != ColType::Json {
        return Err(ExecError::BadValue(format!(
            "`{}` JSON column nahi: uske andar path nahi ho sakta",
            path.root()
        )));
    }
    Ok(i)
}

// Update ke assignments ko jaancho aur row ke columns par bithao (row padhne se pehle).
fn targets<'a>(schema: &TableSchema, set: &'a [PathAssign]) -> Result<Vec<Target<'a>>> {
    // ek path doosre ke andar ho (`a` aur `a.b`) to matlab order par tikta: mana
    for (i, a) in set.iter().enumerate() {
        for b in &set[i + 1..] {
            let (x, y) = (&a.path.segs, &b.path.segs);
            if x.len() != y.len() && (x.starts_with(y) || y.starts_with(x)) {
                return Err(ExecError::BadValue(format!(
                    "`{}` aur `{}` ek hi statement mein takraate hain",
                    a.path.root(),
                    b.path.root()
                )));
            }
        }
    }
    set.iter()
        .map(|a| {
            if schema.model == DataModel::Document {
                // `doc.x` = `x`. `id` key hai, aur poora `doc` insert se badalta hai.
                let inner: &[PathSeg] = match a.path.root() {
                    "id" => return Err(ExecError::BadValue("`id` badla nahi ja sakta".into())),
                    "doc" => a.path.rest(),
                    _ => &a.path.segs,
                };
                if inner.is_empty() {
                    return Err(ExecError::BadValue(
                        "poora `doc` insert se badlo; yahan andar ka field do".into(),
                    ));
                }
                return Ok(Target {
                    col: 1,
                    inner,
                    merge: a.merge,
                    value: Datum::Null,
                    json: to_json(&a.value)?,
                });
            }
            let col = check_path(schema, &a.path)?;
            let column = &schema.columns[col];
            if schema.primary_key.contains(&col)
                || schema.partition_key.contains(&col)
                || schema.clustering_key.contains(&col)
            {
                return Err(ExecError::BadValue(format!(
                    "key column `{}` badla nahi ja sakta",
                    column.name
                )));
            }
            let inner = a.path.rest();
            let set_append = a.merge == Some(MergeKind::SetAppend);
            // poore column wali value column ke type mein (set-append ka operand array ka element hai)
            let value = match inner.is_empty() && !set_append {
                true => coerce(column, a.value.clone())?,
                false => Datum::Null,
            };
            let json = match inner.is_empty() && !set_append {
                true => Value::Null,
                false => to_json(&a.value)?,
            };
            if let (true, Some(kind)) = (inner.is_empty(), a.merge) {
                let operand = if set_append { &a.value } else { &value };
                wisedb_model::merge::check_merge(schema, col, kind, operand)?;
            }
            Ok(Target {
                col,
                inner,
                merge: a.merge,
                value,
                json,
            })
        })
        .collect()
}

// Filter ke liye ek row ka view.
pub(crate) struct RowRef<'a> {
    pub(crate) schema: &'a TableSchema,
    pub(crate) row: &'a [Datum],
}

impl RowView for RowRef<'_> {
    fn column(&self, col: &str) -> Result<Option<Datum>> {
        row_get(self.schema, self.row, col)
    }
    fn path(&self, path: &JsonPath) -> Option<Cow<'_, Value>> {
        row_path(self.schema, self.row, path)
    }
}

// Row mein path ki value. JSON data borrow hota hai; scalar column ho to chhoti copy.
pub(crate) fn row_path<'a>(
    schema: &TableSchema,
    row: &'a [Datum],
    path: &JsonPath,
) -> Option<Cow<'a, Value>> {
    let (datum, segs): (&'a Datum, &[PathSeg]) = if schema.model == DataModel::Document {
        match path.root() {
            "id" => (&row[0], path.rest()),
            "doc" => (&row[1], path.rest()),
            _ => (&row[1], &path.segs),
        }
    } else {
        let i = schema.columns.iter().position(|c| c.name == path.root())?;
        (&row[i], path.rest())
    };
    match datum {
        Datum::Json(v) => wisedb_model::json_path::resolve_segs(v, segs).map(Cow::Borrowed),
        // SQL NULL column = kuch maujood nahi; scalar column ke andar bhi kuch nahi
        Datum::Null => None,
        _ if !segs.is_empty() => None,
        // bytes / vector: maujood hain (exists), par array ki tarah nahi dekhe jaate
        Datum::Bytes(_) | Datum::Vector(_) => Some(Cow::Owned(Value::Bool(true))),
        other => to_json(other).ok().map(Cow::Owned),
    }
}

// Row se column ki value. Document mein anjaan field = `None` (match nahi), baaki mein pehle hi validate ho chuka.
pub(crate) fn row_get(schema: &TableSchema, row: &[Datum], col: &str) -> Result<Option<Datum>> {
    if schema.model == DataModel::Document {
        return Ok(match (col, &row[1]) {
            ("id", _) => Some(row[0].clone()),
            ("doc", d) => Some(d.clone()),
            (c, Datum::Json(Value::Object(m))) => m.get(c).map(json_to_datum),
            _ => None,
        });
    }
    Ok(schema
        .columns
        .iter()
        .position(|c| c.name == col)
        .map(|i| row[i].clone()))
}

// Value ko column ke type mein: Int->Float, Text->Json/Bytes. Baaki jaisa hai (model `check_row` pakdega).
pub(crate) fn coerce(col: &ColumnDef, v: Datum) -> Result<Datum> {
    Ok(match (col.ty, v) {
        (ColType::Float, Datum::Int(i)) => Datum::Float(i as f64),
        (ColType::Json, Datum::Text(s)) => Datum::Json(
            serde_json::from_str(&s)
                .map_err(|e| ExecError::BadValue(format!("`{}`: JSON nahi: {e}", col.name)))?,
        ),
        (ColType::Bytes, Datum::Text(s)) => Datum::Bytes(s.into_bytes()),
        (_, Datum::Null) => Datum::Null,
        (ty, v) if ty.accepts(&v) => v,
        (_, v) => {
            return Err(ExecError::BadValue(format!(
                "`{}` ke liye {} nahi chalega",
                col.name,
                v.type_name()
            )))
        }
    })
}

// Projection lagao.
pub(crate) fn project(
    schema: &TableSchema,
    names: &[String],
    rows: Vec<Vec<Datum>>,
    p: &Projection,
) -> Result<(Vec<String>, Vec<Vec<Datum>>)> {
    match p {
        Projection::All => Ok((names.to_vec(), rows)),
        Projection::Columns(cols) => {
            // Document mein "id"/"doc" ke alawa top-level JSON field bhi maange ja sakte hain.
            let doc = schema.model == DataModel::Document;
            let mut out = Vec::with_capacity(rows.len());
            if !doc && !rows.is_empty() {
                // naam ek hi baar dhoondo, har row par nahi
                let find = |c: &String| names.iter().position(|n| n == c);
                let at = cols
                    .iter()
                    .map(|c| {
                        find(c).ok_or_else(|| ExecError::NoSuchColumn {
                            table: schema.name.clone(),
                            column: c.clone(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                // column dobara maanga ho to pehli baar move nahi kar sakte
                let again: Vec<bool> = (0..at.len())
                    .map(|i| at[i + 1..].contains(&at[i]))
                    .collect();
                for mut row in rows {
                    let take = |(&i, &again): (&usize, &bool)| match again {
                        true => row[i].clone(),
                        false => std::mem::replace(&mut row[i], Datum::Null),
                    };
                    out.push(at.iter().zip(&again).map(take).collect());
                }
                return Ok((cols.clone(), out));
            }
            // khaali table, ya document: field ka naam har document mein alag se dhoondna padta hai
            for row in &rows {
                let read = |c: &String| Ok(row_get(schema, row, c)?.unwrap_or(Datum::Null));
                out.push(cols.iter().map(read).collect::<Result<Vec<_>>>()?);
            }
            Ok((cols.clone(), out))
        }
        Projection::Paths(items) => {
            // rows na bhi hon to galat column / path pakda jaaye
            for c in items {
                check_path(schema, &c.path)?;
            }
            let out = rows
                .iter()
                .map(|row| {
                    items
                        .iter()
                        .map(|c| match c.path.as_column() {
                            // seedha column apne type mein hi (vector / bytes waise ke waise)
                            Some(name) => match names.iter().position(|n| n == name) {
                                Some(i) => Ok(row[i].clone()),
                                None => Ok(row_get(schema, row, name)?.unwrap_or(Datum::Null)),
                            },
                            // gayab path = Null
                            None => Ok(row_path(schema, row, &c.path)
                                .map_or(Datum::Null, |v| json_to_datum(&v))),
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .collect::<Result<Vec<_>>>()?;
            Ok((items.iter().map(|c| c.name.clone()).collect(), out))
        }
    }
}

// Har check ka content dobara hash karke milao (decision 0057).
fn verify_reads(txn: &ModelTxn, checks: &[ReadCheck]) -> Result<()> {
    for check in checks {
        // Seema nahi: apply mein node-local seema nodes ko alag kar deti (leader pehle hi laga chuka hai).
        let (digest, _) = txn.digest(&check.start, check.end.as_deref(), usize::MAX)?;
        if digest != check.digest {
            return Err(ExecError::StaleRead);
        }
    }
    Ok(())
}
