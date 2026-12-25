//! gRPC service: session table + text -> parse -> execute, admission control, timeout.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tonic::{Request, Response, Status};
use wisedb_exec::{ExecLimits, Executor, Session};
use wisedb_lang::{Consistency, Language, Op};
use wisedb_model::Durability;
use wisedb_raft::RaftNode;

use crate::cluster::ClusterBackend;
use crate::convert::{code_of, result_to_pb};
use crate::gate::{Class, Gate, ServiceConfig};
use crate::pb::wise_db_server::WiseDb;
use crate::pb::{
    self, CloseCursorRequest, CloseCursorResponse, CursorResponse, ErrorCode, ExecuteRequest,
    ExecuteResponse, FetchMoreRequest, OpenCursorRequest, OpenSessionRequest, OpenSessionResponse,
    PrepareRequest, PrepareResponse, ResultChunk,
};
use crate::sessions::{Reapable, SessionLimits, SessionTable};
use crate::statement::{resolve, StmtInput};
use crate::stream::{cursor_fetch, cursor_open, cursor_response, Emitter};

// Local mode ka session: std Mutex ke andar exec `Session`.
impl Reapable for Mutex<Session> {
    fn enforce_txn_age(&self, max: std::time::Duration) {
        // Session abhi request ke paas ho (lock hua) to chhod do.
        if let Ok(mut s) = self.try_lock() {
            if s.txn_age().is_some_and(|a| a > max) {
                s.abort_transaction();
            }
        }
    }

    // Bhule hue cursors hatao: har cursor ek snapshot hai jo GC watermark rokta hai.
    fn reap_cursors(&self, idle: std::time::Duration, max_age: std::time::Duration) {
        if let Ok(mut s) = self.try_lock() {
            s.reap_cursors(idle, max_age);
        }
    }
}

/// tonic ka generated server wrapper (`WiseDbService` ko `tonic::transport::Server` mein lagane ke liye).
pub type WiseDbServer = pb::wise_db_server::WiseDbServer<WiseDbService>;

// Poisoned lock ka matlab: koi thread panic hua. Session ka data phir bhi theek hai, to andar ka data le lo.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// Blocking kaam ka timeout deadline se itna zyada rakhte hain: executor cooperative deadline se pehle khud
// `Timeout` error de de to wahi (code ke saath) mile; ye grace sirf un kaamon ke liye hai jo beech mein ruk nahi sakte.
const TIMEOUT_GRACE: Duration = Duration::from_secs(2);

/// Server ka state: language, executor, sessions aur admission gate.
pub struct WiseDbService {
    lang: Arc<Language>,
    exec: Arc<Executor>,
    sessions: SessionTable<Mutex<Session>>,
    /// `Some` = cluster mode: writes Raft se, reads local (dekho `cluster`).
    cluster: Option<Arc<ClusterBackend>>,
    gate: Arc<Gate>,
    cfg: ServiceConfig,
    /// `Some` = client port par admin commands (node jodo/hatao) is token ke saath (`x-admin-token` header) chalte hain.
    admin_token: Option<Arc<str>>,
}

impl WiseDbService {
    /// `lang` se text parse hoga, `exec` se chalega.
    pub fn new(lang: Language, exec: Executor) -> Self {
        Self::with_config(lang, exec, ServiceConfig::default())
    }

    /// `new`, par apni session seemaon ke saath (idle TTL, txn ki adhiktam umar).
    pub fn with_limits(lang: Language, exec: Executor, limits: SessionLimits) -> Self {
        Self::with_config(
            lang,
            exec,
            ServiceConfig {
                session: limits,
                ..ServiceConfig::default()
            },
        )
    }

    /// Saari seemaon ke saath (session, timeout, max rows, max in-flight).
    pub fn with_config(lang: Language, exec: Executor, cfg: ServiceConfig) -> Self {
        let exec = Arc::new(exec);
        let gate = shedding_gate(&cfg, &exec);
        Self {
            lang: Arc::new(lang),
            exec,
            sessions: SessionTable::new(cfg.session),
            cluster: None,
            gate,
            cfg,
            admin_token: None,
        }
    }

    /// Cluster mode: `lang` aur `exec` wahi jo `node` ke state machine ke hain.
    pub fn clustered(lang: Arc<Language>, exec: Arc<Executor>, node: Arc<RaftNode>) -> Self {
        Self::clustered_with_config(lang, exec, node, ServiceConfig::default())
    }

    /// `clustered`, par apni session seemaon ke saath.
    pub fn clustered_with_limits(
        lang: Arc<Language>,
        exec: Arc<Executor>,
        node: Arc<RaftNode>,
        limits: SessionLimits,
    ) -> Self {
        Self::clustered_with_config(
            lang,
            exec,
            node,
            ServiceConfig {
                session: limits,
                ..ServiceConfig::default()
            },
        )
    }

    /// `clustered`, saari seemaon ke saath.
    pub fn clustered_with_config(
        lang: Arc<Language>,
        exec: Arc<Executor>,
        node: Arc<RaftNode>,
        cfg: ServiceConfig,
    ) -> Self {
        let backend = Arc::new(ClusterBackend::new(
            Arc::clone(&lang),
            Arc::clone(&exec),
            node,
            &cfg,
        ));
        let gate = shedding_gate(&cfg, &exec);
        Self {
            lang,
            exec,
            sessions: SessionTable::new(cfg.session),
            cluster: Some(backend),
            gate,
            cfg,
            admin_token: None,
        }
    }

    /// Client port par admin commands ka token set karo (`None` = admin commands client port par band).
    pub fn with_admin_token(mut self, token: Option<Arc<str>>) -> Self {
        self.admin_token = token;
        self
    }

    // Session mein khuli transaction hai? (Lock busy ho to "nahi": sirf memory dabav ke waqt farq padta hai.)
    fn has_open_txn(&self, session_id: &str) -> bool {
        if session_id.is_empty() {
            return false;
        }
        match &self.cluster {
            Some(c) => c.has_open_txn(session_id),
            None => self
                .sessions
                .get(session_id)
                .is_some_and(|s| s.try_lock().is_ok_and(|s| s.in_transaction())),
        }
    }

    // Session ke paas row lock hai? (Lock busy = uski request abhi chal rahi hai: "nahi".) Cluster mein row lock nahi.
    fn holds_row_locks(&self, session_id: &str) -> bool {
        self.cluster.is_none()
            && !session_id.is_empty()
            && self
                .sessions
                .get(session_id)
                .is_some_and(|s| s.try_lock().is_ok_and(|s| s.holds_row_locks()))
    }

    // Execute / ExecuteStream ka darwaza: khuli txn wali session ko memory dabav se nahi rokte.
    async fn admit_statement(
        &self,
        session_id: &str,
        class: Class,
    ) -> Result<crate::gate::Admission, Status> {
        if self.holds_row_locks(session_id) {
            self.gate.admit_holder()
        } else if self.has_open_txn(session_id) {
            self.gate.admit_existing(class).await
        } else {
            self.gate.admit(class).await
        }
    }

    // Is server ki per-statement seemayein.
    fn limits(&self, deadline: Instant, max_rows: Option<usize>) -> ExecLimits {
        ExecLimits {
            deadline: Some(deadline),
            max_rows,
            work_mem: Some(self.cfg.work_mem),
            max_txn_bytes: Some(self.cfg.max_txn_bytes),
        }
    }

    /// Admission/drain gate (shutdown aur tests ke liye).
    pub fn gate(&self) -> Arc<Gate> {
        Arc::clone(&self.gate)
    }

    /// Executor (shutdown par storage flush ke liye).
    pub fn executor(&self) -> Arc<Executor> {
        Arc::clone(&self.exec)
    }

    /// Cluster mode ka Raft node (fail-stop watcher aur shutdown ke liye).
    pub fn node(&self) -> Option<Arc<RaftNode>> {
        self.cluster.as_ref().map(|c| Arc::clone(c.node()))
    }

    /// Is waqt kitne named sessions khule hain (monitoring/tests).
    pub fn session_count(&self) -> usize {
        match &self.cluster {
            Some(c) => c.session_count(),
            None => self.sessions.len(),
        }
    }

    /// Session-ginti ka handle (service ko server mein move karne ke baad bhi chalta hai).
    pub fn session_counter(&self) -> Arc<dyn Fn() -> usize + Send + Sync> {
        match &self.cluster {
            Some(c) => c.session_counter(),
            None => self.sessions.counter(),
        }
    }

    // Cluster mode mein node fail-stop ho chuka ho to wajah (EVENTUAL reads bhi nahi dene: purana data hamesha ke liye).
    fn fatal(&self) -> Option<String> {
        self.cluster.as_ref().and_then(|c| c.node().fatal_error())
    }
}

// Gate + memory dabav check (executor ke accountant se). Budget 0 ho to check hamesha `None`.
fn shedding_gate(cfg: &ServiceConfig, exec: &Arc<Executor>) -> Arc<Gate> {
    let gate = Gate::new(cfg);
    let exec = Arc::clone(exec);
    gate.set_pressure_check(Box::new(move || exec.memory_pressure()));
    gate
}

// Executor ka blocking kaam. `holder` (row lock pakde session) apne alag thread par: blocking pool ke saare threads
// usi lock ke waiters se bhare ho sakte hain.
fn run_blocking<T: Send + 'static>(
    holder: bool,
    job: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    if !holder {
        return tokio::task::spawn_blocking(job);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    // Stream ka `Emitter` runtime handle maangta hai: apne thread ko bhi usi runtime ke context mein rakho.
    let runtime = tokio::runtime::Handle::current();
    let spawned = std::thread::Builder::new()
        .name("wisedb-lock-holder".into())
        .spawn(move || {
            let _runtime = runtime.enter();
            // Receiver gaya (request timeout) to nateeja phenk do.
            let _ = tx.send(job());
        });
    tokio::spawn(async move {
        if let Err(e) = spawned {
            eprintln!("lock holder ka thread nahi bana: {e}");
        }
        match rx.await {
            Ok(value) => value,
            // Thread bana hi nahi ya panic hua: `spawn_blocking` jaisa panic, taaki `JoinError` bane.
            Err(_) => std::panic::resume_unwind(Box::new("lock holder thread fail")),
        }
    })
}

// Ek response jisme sirf galti hai.
fn error_response(results: Vec<pb::ResultSet>, msg: String, code: ErrorCode) -> ExecuteResponse {
    ExecuteResponse {
        results,
        error: msg,
        leader_addr: String::new(),
        code: code as i32,
    }
}

// Text ke saare statements chalao. Pehle fail par ruko; ab tak ke nateeje aur error lautao.
// Poora text pehle parse hota hai: syntax galti ho to kuch bhi chalta nahi (adha-script nahi).
fn run_text(
    lang: &Language,
    exec: &Executor,
    session: &mut Session,
    input: &StmtInput,
    consistency: Option<Consistency>,
) -> ExecuteResponse {
    let ops = match resolve(lang, &mut session.prepared, input) {
        Ok(ops) => ops,
        Err((msg, code)) => return error_response(vec![], msg, code),
    };
    // Request ka level session par seedha (nateeje mein nahi dikhta).
    if let Some(c) = consistency {
        if let Err(e) = exec.execute(session, Op::SetConsistency(c)) {
            return error_response(vec![], e.to_string(), code_of(e.kind()));
        }
    }
    // Ek request mein kai statements/txns: commits pipeline hote hain, jawab sab durable hone ke baad.
    let (done, failed) = exec.execute_script(session, ops);
    let results: Vec<pb::ResultSet> = done.iter().map(result_to_pb).collect();
    if let Some(e) = failed {
        return error_response(results, e.to_string(), code_of(e.kind()));
    }
    ExecuteResponse {
        results,
        error: String::new(),
        leader_addr: String::new(),
        code: ErrorCode::Ok as i32,
    }
}

// Wire consistency ko executor ke level mein (`None` = session ka apna).
fn parse_consistency(v: i32) -> Result<Option<Consistency>, Status> {
    match pb::Consistency::try_from(v) {
        Ok(pb::Consistency::Strong) => Ok(Some(Consistency::Strong)),
        Ok(pb::Consistency::Eventual) => Ok(Some(Consistency::Eventual)),
        Ok(pb::Consistency::Default) => Ok(None),
        Err(_) => Err(Status::invalid_argument("anjaana consistency")),
    }
}

// Wire durability ko level mein (`None` = request ne kuch nahi maanga).
fn parse_durability(v: i32) -> Result<Option<Durability>, Status> {
    match pb::Durability::try_from(v) {
        Ok(pb::Durability::Strict) => Ok(Some(Durability::Strict)),
        Ok(pb::Durability::Async) => Ok(Some(Durability::Async)),
        Ok(pb::Durability::Default) => Ok(None),
        Err(_) => Err(Status::invalid_argument("anjaana durability")),
    }
}

// Gate ki class request ke consistency field se (dekho `gate` module docs).
fn class_of(consistency: i32) -> Class {
    if consistency == pb::Consistency::Eventual as i32 {
        Class::Read
    } else {
        Class::Write
    }
}

// Cursor/stream ki jagah galti ka seedha jawab.
fn cursor_error(msg: &str, code: ErrorCode) -> CursorResponse {
    CursorResponse {
        error: msg.to_string(),
        code: code as i32,
        ..Default::default()
    }
}

#[tonic::async_trait]
impl WiseDb for WiseDbService {
    type ExecuteStreamStream = tokio_stream::wrappers::ReceiverStream<Result<ResultChunk, Status>>;

    async fn execute(
        &self,
        request: Request<ExecuteRequest>,
    ) -> Result<Response<ExecuteResponse>, Status> {
        // Admin token request ke metadata mein hai: `into_inner` se pehle dekh lo.
        let admin = crate::auth::is_admin(request.metadata(), self.admin_token.as_deref());
        let req = request.into_inner();
        // Gate pehle: drain mein UNAVAILABLE, bhare hue par RESOURCE_EXHAUSTED. Admission request ke poore kaam tak
        // (blocking thread khatam hone tak) zinda rehti hai.
        let admission = self
            .admit_statement(&req.session_id, class_of(req.consistency))
            .await?;
        if let Some(why) = self.fatal() {
            return Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            )));
        }
        let consistency = match pb::Consistency::try_from(req.consistency) {
            Ok(pb::Consistency::Strong) => Some(Consistency::Strong),
            Ok(pb::Consistency::Eventual) => Some(Consistency::Eventual),
            Ok(pb::Consistency::Default) => None,
            Err(_) => return Err(Status::invalid_argument("anjaana consistency")),
        };
        // Galat value cluster mode mein bhi galti hai (asar wahan nahi hota).
        let durability = parse_durability(req.durability)?;
        if let Some(cluster) = &self.cluster {
            let resp = cluster
                .run_text(
                    &req.session_id,
                    &StmtInput {
                        text: req.text,
                        statement_id: req.statement_id,
                        params: req.params,
                    },
                    consistency,
                    admin,
                )
                .await;
            drop(admission);
            return Ok(Response::new(resp));
        }
        // Khaali id = ek-baar ka session. Non-empty id table mein hona chahiye: client apna id nahi bana sakta
        // (`OpenSession` se aata hai), isliye bina-bana ya expire hua id NOT_FOUND.
        let session = if req.session_id.is_empty() {
            Arc::new(Mutex::new(Session::new()))
        } else {
            self.sessions
                .get(&req.session_id)
                .ok_or_else(|| Status::not_found("session nahi mila ya expire ho gaya"))?
        };
        let (lang, exec) = (Arc::clone(&self.lang), Arc::clone(&self.exec));
        let input = StmtInput {
            text: req.text,
            statement_id: req.statement_id,
            params: req.params,
        };
        let holder = self.holds_row_locks(&req.session_id);
        let timeout = self.cfg.request_timeout;
        let max_rows = self.cfg.max_result_rows;
        let mut limits = self.limits(Instant::now(), Some(max_rows));
        // Executor sync aur blocking (disk) hai: tokio worker ko na rokne ke liye alag thread.
        let work = run_blocking(holder, move || {
            // Admission isi thread ke saath chhootegi (timeout ke baad bhi kaam khatam hone tak ginti rehti hai).
            let _admission = admission;
            let mut s = lock(&session);
            // Deadline thread shuru hone se gino (queue ka waqt isme nahi).
            limits.deadline = Some(Instant::now() + timeout);
            s.limits = limits;
            // Request ka level sirf is request ke liye.
            s.request_durability = durability;
            let resp = run_text(&lang, &exec, &mut s, &input, consistency);
            s.request_durability = None;
            s.limits = ExecLimits::default();
            resp
        });
        match tokio::time::timeout(timeout + TIMEOUT_GRACE, work).await {
            Ok(joined) => {
                let resp = joined.map_err(|e| Status::internal(format!("worker fail: {e}")))?;
                Ok(Response::new(resp))
            }
            // Kaam peeche chalta rehta hai (rukne wale hisse tak); client ko bata do. Khuli txn wali session ki txn khuli
            // rehti hai (fail hue statement jaisa): user rollback kare ya server ka txn-age timeout hataye.
            Err(_) => Err(Status::deadline_exceeded(
                "request ka waqt nikal gaya (kaam peeche poora ho sakta hai)",
            )),
        }
    }

    async fn prepare(
        &self,
        request: Request<PrepareRequest>,
    ) -> Result<Response<PrepareResponse>, Status> {
        let req = request.into_inner();
        let admission = self.gate.admit(Class::Write).await?;
        if let Some(why) = self.fatal() {
            return Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            )));
        }
        if req.session_id.is_empty() {
            return Err(Status::invalid_argument(
                "Prepare ke liye named session chahiye (OpenSession)",
            ));
        }
        let max = self.cfg.max_prepared;
        let gone = || Status::not_found("session nahi mila ya expire ho gaya");
        // Parse pehle, lock baad mein: galat text session ko nahi rokta.
        let prepared = self
            .lang
            .prepare(&req.text)
            .map_err(|e| Status::invalid_argument(e.to_string()))?;
        let param_count = u32::try_from(prepared.param_count())
            .map_err(|_| Status::invalid_argument("bahut params"))?;
        let statement_id = match &self.cluster {
            Some(c) => c
                .prepare(&req.session_id, prepared, max)
                .await
                .ok_or_else(gone)?,
            None => {
                let session = self.sessions.get(&req.session_id).ok_or_else(gone)?;
                tokio::task::spawn_blocking(move || lock(&session).prepared.insert(prepared, max))
                    .await
                    .map_err(|e| Status::internal(format!("worker fail: {e}")))?
            }
        };
        drop(admission);
        Ok(Response::new(PrepareResponse {
            statement_id,
            param_count,
        }))
    }

    async fn open_session(
        &self,
        _request: Request<OpenSessionRequest>,
    ) -> Result<Response<OpenSessionResponse>, Status> {
        let _admission = self.gate.admit(Class::Write).await?;
        if let Some(why) = self.fatal() {
            return Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            )));
        }
        // Cluster mode mein session isi node par rehta hai (leader badle to naya OpenSession).
        let session_id = match &self.cluster {
            Some(c) => c.open_session().map_err(Status::internal)?,
            None => {
                self.sessions
                    .create(|| Mutex::new(Session::new()))
                    .map_err(Status::internal)?
                    .0
            }
        };
        Ok(Response::new(OpenSessionResponse { session_id }))
    }

    async fn execute_stream(
        &self,
        request: Request<ExecuteRequest>,
    ) -> Result<Response<Self::ExecuteStreamStream>, Status> {
        let admin = crate::auth::is_admin(request.metadata(), self.admin_token.as_deref());
        let req = request.into_inner();
        // Stream poori der admission rakhta hai (drain use poora hone deta hai, max_inflight use ginta hai).
        let admission = self
            .admit_statement(&req.session_id, class_of(req.consistency))
            .await?;
        if let Some(why) = self.fatal() {
            return Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            )));
        }
        let consistency = parse_consistency(req.consistency)?;
        let durability = parse_durability(req.durability)?;
        let st = self.cfg.stream;
        // Bounded channel = backpressure (dekho `stream` module docs).
        let (tx, rx) = tokio::sync::mpsc::channel(st.buffer_chunks.max(1));
        let out = tokio_stream::wrappers::ReceiverStream::new(rx);
        if let Some(cluster) = &self.cluster {
            let cluster = Arc::clone(cluster);
            tokio::spawn(async move {
                let _admission = admission;
                cluster
                    .stream_text(
                        &req.session_id,
                        &StmtInput {
                            text: req.text,
                            statement_id: req.statement_id,
                            params: req.params,
                        },
                        consistency,
                        admin,
                        tx,
                    )
                    .await;
            });
            return Ok(Response::new(out));
        }
        let session = if req.session_id.is_empty() {
            Arc::new(Mutex::new(Session::new()))
        } else {
            self.sessions
                .get(&req.session_id)
                .ok_or_else(|| Status::not_found("session nahi mila ya expire ho gaya"))?
        };
        let (lang, exec) = (Arc::clone(&self.lang), Arc::clone(&self.exec));
        let mut limits = self.limits(Instant::now(), None);
        // Executor sync aur blocking hai: scan alag thread par, chunks channel se.
        run_blocking(self.holds_row_locks(&req.session_id), move || {
            let _admission = admission;
            let input = StmtInput {
                text: req.text,
                statement_id: req.statement_id,
                params: req.params,
            };
            let mut s = lock(&session);
            let ops = match resolve(&lang, &mut s.prepared, &input) {
                Ok(o) => o,
                Err((msg, code)) => {
                    Emitter::new(tx, st.idle, 0).error(0, msg, code, None);
                    return;
                }
            };
            let em = Emitter::new(tx, st.idle, ops.len());
            // Streaming mein max_rows nahi (bade nateeje hi iska maqsad hain); poore stream par deadline.
            limits.deadline = Some(Instant::now() + st.timeout);
            s.limits = limits;
            s.request_durability = durability;
            if let Some(c) = consistency {
                let _ = exec.execute(&mut s, Op::SetConsistency(c));
            }
            let opts = wisedb_exec::StreamOpts {
                chunk_rows: st.chunk_rows,
                chunk_bytes: st.chunk_bytes,
            };
            if ops.is_empty() {
                em.finish_empty();
            }
            for (n, op) in ops.into_iter().enumerate() {
                let mut keep = true;
                let r = exec.execute_stream(&mut s, op, opts, &mut |c| {
                    keep = em.chunk(n, &c);
                    keep
                });
                match r {
                    Err(e) => {
                        em.error(n, e.to_string(), code_of(e.kind()), None);
                        break;
                    }
                    // Receiver gaya / padh nahi raha: aage ke statements bhi nahi chalte.
                    Ok(()) if !keep => break,
                    Ok(()) => {}
                }
            }
            s.request_durability = None;
            s.limits = ExecLimits::default();
        });
        Ok(Response::new(out))
    }

    async fn open_cursor(
        &self,
        request: Request<OpenCursorRequest>,
    ) -> Result<Response<CursorResponse>, Status> {
        let req = request.into_inner();
        let admission = self.gate.admit(class_of(req.consistency)).await?;
        if let Some(why) = self.fatal() {
            return Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            )));
        }
        let consistency = parse_consistency(req.consistency)?;
        if req.session_id.is_empty() {
            return Ok(Response::new(cursor_error(
                "cursor ke liye named session chahiye (OpenSession)",
                ErrorCode::Invalid,
            )));
        }
        let input = StmtInput {
            text: req.text,
            statement_id: req.statement_id,
            params: req.params,
        };
        if let Some(cluster) = &self.cluster {
            let resp = cluster
                .open_cursor(&req.session_id, &input, consistency, req.first_rows)
                .await;
            drop(admission);
            return Ok(Response::new(resp));
        }
        let session = self
            .sessions
            .get(&req.session_id)
            .ok_or_else(|| Status::not_found("session nahi mila ya expire ho gaya"))?;
        let (lang, exec, st) = (
            Arc::clone(&self.lang),
            Arc::clone(&self.exec),
            self.cfg.stream,
        );
        let first_rows = req.first_rows;
        let work_mem = self.cfg.work_mem;
        let resp = tokio::task::spawn_blocking(move || {
            let _admission = admission;
            let mut s = lock(&session);
            // Cursor khulte waqt ye seema apne saath le leta hai.
            s.limits.work_mem = Some(work_mem);
            cursor_response(
                resolve(&lang, &mut s.prepared, &input)
                    .and_then(|ops| cursor_open(&exec, &mut s, ops, first_rows, &st)),
            )
        })
        .await
        .map_err(|e| Status::internal(format!("worker fail: {e}")))?;
        Ok(Response::new(resp))
    }

    async fn fetch_more(
        &self,
        request: Request<FetchMoreRequest>,
    ) -> Result<Response<CursorResponse>, Status> {
        let req = request.into_inner();
        let admission = self.gate.admit(Class::Read).await?;
        if let Some(why) = self.fatal() {
            return Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            )));
        }
        if let Some(cluster) = &self.cluster {
            let resp = cluster
                .fetch_more(&req.session_id, req.cursor_id, req.rows)
                .await;
            drop(admission);
            return Ok(Response::new(resp));
        }
        let session = self
            .sessions
            .get(&req.session_id)
            .ok_or_else(|| Status::not_found("session nahi mila ya expire ho gaya"))?;
        let (exec, st) = (Arc::clone(&self.exec), self.cfg.stream);
        let resp = tokio::task::spawn_blocking(move || {
            let _admission = admission;
            let mut s = lock(&session);
            cursor_response(cursor_fetch(&exec, &mut s, req.cursor_id, req.rows, &st))
        })
        .await
        .map_err(|e| Status::internal(format!("worker fail: {e}")))?;
        Ok(Response::new(resp))
    }

    async fn close_cursor(
        &self,
        request: Request<CloseCursorRequest>,
    ) -> Result<Response<CloseCursorResponse>, Status> {
        let req = request.into_inner();
        // Band karna drain mein bhi chalna chahiye (snapshot chhodna accha kaam hai), isliye gate nahi.
        let closed = if let Some(cluster) = &self.cluster {
            cluster.close_cursor(&req.session_id, req.cursor_id).await
        } else {
            match self.sessions.get(&req.session_id) {
                Some(session) => lock(&session).close_cursor(req.cursor_id),
                None => false,
            }
        };
        Ok(Response::new(CloseCursorResponse { closed }))
    }
}
