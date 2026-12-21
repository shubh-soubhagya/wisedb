//! gRPC service: session table + text -> parse -> execute, admission control, timeout.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tonic::{Request, Response, Status};
use wisedb_exec::{ExecLimits, Executor, Session};
use wisedb_lang::{Consistency, Language, Op};
use wisedb_raft::RaftNode;

use crate::cluster::ClusterBackend;
use crate::convert::{code_of, result_to_pb};
use crate::gate::{Gate, ServiceConfig};
use crate::pb::wise_db_server::WiseDb;
use crate::pb::{
    self, ErrorCode, ExecuteRequest, ExecuteResponse, OpenSessionRequest, OpenSessionResponse,
};
use crate::sessions::{Reapable, SessionLimits, SessionTable};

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
        Self {
            lang: Arc::new(lang),
            exec: Arc::new(exec),
            sessions: SessionTable::new(cfg.session),
            cluster: None,
            gate: Gate::new(cfg.max_inflight),
            cfg,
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
        Self {
            lang,
            exec,
            sessions: SessionTable::new(cfg.session),
            cluster: Some(backend),
            gate: Gate::new(cfg.max_inflight),
            cfg,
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
    text: &str,
    consistency: Option<Consistency>,
) -> ExecuteResponse {
    let ops = match lang.parse_script(text) {
        Ok(ops) => ops,
        Err(e) => return error_response(vec![], e.to_string(), ErrorCode::Invalid),
    };
    let mut results = Vec::with_capacity(ops.len() + 1);
    let mut all = Vec::with_capacity(ops.len() + 1);
    if let Some(c) = consistency {
        all.push(Op::SetConsistency(c));
    }
    all.extend(ops);
    for (n, op) in all.into_iter().enumerate() {
        let is_level = n == 0 && consistency.is_some();
        match exec.execute(session, op) {
            Ok(r) if is_level => drop(r), // request ka level: nateeje mein nahi dikhta
            Ok(r) => results.push(result_to_pb(&r)),
            Err(e) => return error_response(results, e.to_string(), code_of(e.kind())),
        }
    }
    ExecuteResponse {
        results,
        error: String::new(),
        leader_addr: String::new(),
        code: ErrorCode::Ok as i32,
    }
}

#[tonic::async_trait]
impl WiseDb for WiseDbService {
    async fn execute(
        &self,
        request: Request<ExecuteRequest>,
    ) -> Result<Response<ExecuteResponse>, Status> {
        let req = request.into_inner();
        // Gate pehle: drain mein UNAVAILABLE, bhare hue par RESOURCE_EXHAUSTED. Admission request ke poore kaam tak
        // (blocking thread khatam hone tak) zinda rehti hai.
        let admission = self.gate.admit()?;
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
        if let Some(cluster) = &self.cluster {
            let resp = cluster
                .run_text(&req.session_id, &req.text, consistency)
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
        let timeout = self.cfg.request_timeout;
        let max_rows = self.cfg.max_result_rows;
        // Executor sync aur blocking (disk) hai: tokio worker ko na rokne ke liye alag thread.
        let work = tokio::task::spawn_blocking(move || {
            // Admission isi thread ke saath chhootegi (timeout ke baad bhi kaam khatam hone tak ginti rehti hai).
            let _admission = admission;
            let mut s = lock(&session);
            s.limits = ExecLimits {
                deadline: Some(Instant::now() + timeout),
                max_rows: Some(max_rows),
            };
            let resp = run_text(&lang, &exec, &mut s, &req.text, consistency);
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

    async fn open_session(
        &self,
        _request: Request<OpenSessionRequest>,
    ) -> Result<Response<OpenSessionResponse>, Status> {
        let _admission = self.gate.admit()?;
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

    async fn raft(
        &self,
        request: Request<pb::RaftMessage>,
    ) -> Result<Response<pb::RaftMessage>, Status> {
        let Some(cluster) = &self.cluster else {
            return Err(Status::failed_precondition(
                "ye server cluster mode mein nahi",
            ));
        };
        // Fail-stop node peers ko jawab nahi deta: wo ruka hua hai, aadha-jawab dena cluster ko bhrmit karega.
        if let Some(why) = self.fatal() {
            return Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            )));
        }
        let msg = request.into_inner();
        // Raft ka mana karna `error` field mein (transport error nahi): bhejne wala use `Unreachable` maanta hai.
        let reply = match cluster.node().handle_rpc(&msg.kind, &msg.payload).await {
            Ok(payload) => pb::RaftMessage {
                kind: String::new(),
                payload,
                error: String::new(),
            },
            Err(error) => pb::RaftMessage {
                kind: String::new(),
                payload: Vec::new(),
                error,
            },
        };
        Ok(Response::new(reply))
    }
}
