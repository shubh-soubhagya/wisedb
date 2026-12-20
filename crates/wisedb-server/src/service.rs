//! gRPC service: session table + text -> parse -> execute.

use std::sync::{Arc, Mutex, MutexGuard};

use tonic::{Request, Response, Status};
use wisedb_exec::{Executor, Session};
use wisedb_lang::{Consistency, Language, Op};
use wisedb_raft::RaftNode;

use crate::cluster::ClusterBackend;
use crate::convert::result_to_pb;
use crate::pb::wise_db_server::WiseDb;
use crate::pb::{self, ExecuteRequest, ExecuteResponse};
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

/// Server ka state: language, executor aur chalte hue sessions.
pub struct WiseDbService {
    lang: Arc<Language>,
    exec: Arc<Executor>,
    sessions: SessionTable<Mutex<Session>>,
    /// `Some` = cluster mode: writes Raft se, reads local (dekho `cluster`).
    cluster: Option<Arc<ClusterBackend>>,
}

impl WiseDbService {
    /// `lang` se text parse hoga, `exec` se chalega.
    pub fn new(lang: Language, exec: Executor) -> Self {
        Self::with_limits(lang, exec, SessionLimits::default())
    }

    /// `new`, par apni session seemaon ke saath (idle TTL, txn ki adhiktam umar).
    pub fn with_limits(lang: Language, exec: Executor, limits: SessionLimits) -> Self {
        Self {
            lang: Arc::new(lang),
            exec: Arc::new(exec),
            sessions: SessionTable::new(limits),
            cluster: None,
        }
    }

    /// Cluster mode: `lang` aur `exec` wahi jo `node` ke state machine ke hain.
    pub fn clustered(lang: Arc<Language>, exec: Arc<Executor>, node: Arc<RaftNode>) -> Self {
        Self::clustered_with_limits(lang, exec, node, SessionLimits::default())
    }

    /// `clustered`, par apni session seemaon ke saath.
    pub fn clustered_with_limits(
        lang: Arc<Language>,
        exec: Arc<Executor>,
        node: Arc<RaftNode>,
        limits: SessionLimits,
    ) -> Self {
        let backend = Arc::new(ClusterBackend::new(
            Arc::clone(&lang),
            Arc::clone(&exec),
            node,
            limits,
        ));
        Self {
            lang,
            exec,
            sessions: SessionTable::new(limits),
            cluster: Some(backend),
        }
    }

    /// Is waqt kitne named sessions khule hain (monitoring/tests).
    pub fn session_count(&self) -> usize {
        match &self.cluster {
            Some(c) => c.session_count(),
            None => self.sessions.len(),
        }
    }

    // `session_id` khaali = ek-baar ka session.
    fn session(&self, id: &str) -> Arc<Mutex<Session>> {
        if id.is_empty() {
            return Arc::new(Mutex::new(Session::new()));
        }
        self.sessions
            .get_or_create(id, || Mutex::new(Session::new()))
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
        Err(e) => {
            return ExecuteResponse {
                results: vec![],
                error: e.to_string(),
                leader_addr: String::new(),
            }
        }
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
            Err(e) => {
                return ExecuteResponse {
                    results,
                    error: e.to_string(),
                    leader_addr: String::new(),
                }
            }
        }
    }
    ExecuteResponse {
        results,
        error: String::new(),
        leader_addr: String::new(),
    }
}

#[tonic::async_trait]
impl WiseDb for WiseDbService {
    async fn execute(
        &self,
        request: Request<ExecuteRequest>,
    ) -> Result<Response<ExecuteResponse>, Status> {
        let req = request.into_inner();
        let consistency = match pb::Consistency::try_from(req.consistency) {
            Ok(pb::Consistency::Strong) => Some(Consistency::Strong),
            Ok(pb::Consistency::Eventual) => Some(Consistency::Eventual),
            Ok(pb::Consistency::Default) => None,
            Err(_) => return Err(Status::invalid_argument("anjaana consistency")),
        };
        if let Some(cluster) = &self.cluster {
            return Ok(Response::new(
                cluster
                    .run_text(&req.session_id, &req.text, consistency)
                    .await,
            ));
        }
        let session = self.session(&req.session_id);
        let (lang, exec) = (Arc::clone(&self.lang), Arc::clone(&self.exec));
        // Executor sync aur blocking (disk) hai: tokio worker ko na rokne ke liye alag thread.
        let resp = tokio::task::spawn_blocking(move || {
            let mut s = lock(&session);
            run_text(&lang, &exec, &mut s, &req.text, consistency)
        })
        .await
        .map_err(|e| Status::internal(format!("worker fail: {e}")))?;
        Ok(Response::new(resp))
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
