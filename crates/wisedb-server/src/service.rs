//! gRPC service: session table + text -> parse -> execute.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use tonic::{Request, Response, Status};
use wisedb_exec::{Executor, Session};
use wisedb_lang::{Consistency, Language, Op};

use crate::convert::result_to_pb;
use crate::pb::wise_db_server::WiseDb;
use crate::pb::{self, ExecuteRequest, ExecuteResponse};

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
    sessions: Mutex<HashMap<String, Arc<Mutex<Session>>>>,
}

impl WiseDbService {
    /// `lang` se text parse hoga, `exec` se chalega.
    pub fn new(lang: Language, exec: Executor) -> Self {
        Self {
            lang: Arc::new(lang),
            exec: Arc::new(exec),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Is waqt kitne named sessions khule hain (monitoring/tests).
    pub fn session_count(&self) -> usize {
        lock(&self.sessions).len()
    }

    // `session_id` khaali = ek-baar ka session.
    fn session(&self, id: &str) -> Arc<Mutex<Session>> {
        if id.is_empty() {
            return Arc::new(Mutex::new(Session::new()));
        }
        Arc::clone(
            lock(&self.sessions)
                .entry(id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(Session::new()))),
        )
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
                }
            }
        }
    }
    ExecuteResponse {
        results,
        error: String::new(),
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
}
