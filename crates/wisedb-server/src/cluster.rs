//! Cluster mode: writes Raft ke zariye, reads local.
//!
//! - **Write ops** (`CreateTable`, `DropTable`, `CreateIndex`, `Insert`, `Remove`, `Modify`, `PutKv`): har ek ek
//!   `Command` (ek atomic transaction) ban kar leader ke through majority ko jaata hai.
//! - **`Begin` .. `Commit`**: beech ke writes session mein jama hote hain, `Commit` par **ek** Command (atomic). Cluster
//!   mode mein transaction ke andar read nahi (reads ko replicated state ke ek maane hue point par chalana hoga).
//! - **Reads** (`Fetch`, `Nearest`, `GetKv`), level ke hisaab se:
//!   - `STRONG` (default): sirf leader par, aur pehle `read_barrier` (majority se leadership confirm + apply) =
//!     linearizable. Follower par leader ka pata de kar mana (client wahan dobara bheje).
//!   - `EVENTUAL`: kisi bhi node ki local state, bina barrier (sasta, par purana data ho sakta hai).
//! - Follower ko write mila to `leader_addr` ke saath error (forwarding v2 mein).

use std::sync::Arc;

use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::{Consistency, Language, Op};
use wisedb_raft::{ProposeError, RaftNode};

use crate::convert::result_to_pb;
use crate::pb::ExecuteResponse;
use crate::sessions::{Reapable, SessionLimits, SessionTable};

#[derive(Default)]
struct ClusterSession {
    /// `Some` = `Begin` ho chuka, ops jama ho rahe hain.
    buffer: Option<Vec<Op>>,
    /// `Begin` kab hua (buffer ki umar).
    buffer_started: Option<std::time::Instant>,
    consistency: Option<Consistency>,
}

// Cluster mode mein buffer engine ki txn nahi pakadta (GC nahi rokta), par memory mein jama rehta hai: wahi seemayein.
impl Reapable for tokio::sync::Mutex<ClusterSession> {
    fn enforce_txn_age(&self, max: std::time::Duration) {
        if let Ok(mut s) = self.try_lock() {
            if s.buffer.is_some() && s.buffer_started.is_some_and(|t| t.elapsed() > max) {
                s.buffer = None;
                s.buffer_started = None;
            }
        }
    }
}

/// Cluster mode ka backend.
pub struct ClusterBackend {
    lang: Arc<Language>,
    exec: Arc<Executor>,
    node: Arc<RaftNode>,
    sessions: SessionTable<tokio::sync::Mutex<ClusterSession>>,
}

fn is_write(op: &Op) -> bool {
    matches!(
        op,
        Op::CreateTable { .. }
            | Op::DropTable { .. }
            | Op::CreateIndex { .. }
            | Op::Insert { .. }
            | Op::Remove { .. }
            | Op::Modify { .. }
            | Op::PutKv { .. }
    )
}

// Ek statement ka nateeja ya rukne ki wajah.
enum Stop {
    Error(String),
    Redirect { msg: String, leader: Option<String> },
}

impl ClusterBackend {
    /// `node` ke upar.
    pub fn new(
        lang: Arc<Language>,
        exec: Arc<Executor>,
        node: Arc<RaftNode>,
        limits: SessionLimits,
    ) -> Self {
        Self {
            lang,
            exec,
            node,
            sessions: SessionTable::new(limits),
        }
    }

    /// Abhi kitne named sessions hain.
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Raft node (RPC handler ke liye).
    pub fn node(&self) -> &Arc<RaftNode> {
        &self.node
    }

    fn session(&self, id: &str) -> Arc<tokio::sync::Mutex<ClusterSession>> {
        if id.is_empty() {
            return Default::default();
        }
        self.sessions.get_or_create(id, Default::default)
    }

    /// `text` ke statements chalao (service ke `run_text` jaisa contract: pehle poora parse, phir ek-ek).
    pub async fn run_text(
        &self,
        session_id: &str,
        text: &str,
        consistency: Option<Consistency>,
    ) -> ExecuteResponse {
        let ops = match self.lang.parse_script(text) {
            Ok(o) => o,
            Err(e) => {
                return ExecuteResponse {
                    error: e.to_string(),
                    ..Default::default()
                }
            }
        };
        let session = self.session(session_id);
        let mut s = session.lock().await;
        if consistency.is_some() {
            s.consistency = consistency;
        }
        let mut results = Vec::new();
        for op in ops {
            match self.run_op(&mut s, op).await {
                Ok(r) => results.extend(r.iter().map(result_to_pb)),
                Err(Stop::Error(e)) => {
                    return ExecuteResponse {
                        results,
                        error: e,
                        leader_addr: String::new(),
                    }
                }
                Err(Stop::Redirect { msg, leader }) => {
                    return ExecuteResponse {
                        results,
                        error: msg,
                        leader_addr: leader.unwrap_or_default(),
                    }
                }
            }
        }
        ExecuteResponse {
            results,
            ..Default::default()
        }
    }

    async fn propose(&self, ops: Vec<Op>) -> Result<Vec<QueryResult>, Stop> {
        match self.node.propose(ops).await {
            Ok(r) => match r.error {
                None => Ok(r.results),
                Some(e) => Err(Stop::Error(e)),
            },
            Err(ProposeError::NotLeader {
                leader_id,
                leader_addr,
            }) => Err(Stop::Redirect {
                msg: format!("ye node leader nahi hai (leader: {leader_id:?})"),
                leader: leader_addr,
            }),
            Err(e) => Err(Stop::Error(e.to_string())),
        }
    }

    async fn run_op(&self, s: &mut ClusterSession, op: Op) -> Result<Vec<QueryResult>, Stop> {
        let err = |m: &str| Stop::Error(m.to_string());
        match op {
            Op::Begin => {
                // Buffer isi node ki memory mein rehta hai: Commit usi leader tak pahunche, isliye shuru hi leader par.
                if !self.node.is_leader() {
                    return Err(Stop::Redirect {
                        msg: "transaction leader par shuru karo".into(),
                        leader: self.node.leader().map(|l| l.1),
                    });
                }
                if s.buffer.is_some() {
                    return Err(err("transaction pehle se khuli hai"));
                }
                s.buffer = Some(Vec::new());
                s.buffer_started = Some(std::time::Instant::now());
                Ok(vec![QueryResult::Ok])
            }
            Op::Rollback => {
                s.buffer
                    .take()
                    .ok_or_else(|| err("koi transaction khuli nahi hai"))?;
                Ok(vec![QueryResult::Ok])
            }
            Op::Commit => {
                let ops = s
                    .buffer
                    .take()
                    .ok_or_else(|| err("koi transaction khuli nahi hai"))?;
                if ops.is_empty() {
                    return Ok(vec![QueryResult::Ok]);
                }
                let mut r = self.propose(ops).await?;
                // Jama kiye gaye ops ke nateeje + Commit ka apna `Ok`.
                r.push(QueryResult::Ok);
                Ok(r)
            }
            Op::SetConsistency(c) => {
                s.consistency = Some(c);
                Ok(vec![QueryResult::Ok])
            }
            op if is_write(&op) => match s.buffer.as_mut() {
                // Transaction ke andar: abhi sirf jama; asli nateeja Commit par.
                Some(buf) => {
                    buf.push(op);
                    Ok(vec![QueryResult::Ok])
                }
                None => self.propose(vec![op]).await,
            },
            op => {
                if s.buffer.is_some() {
                    return Err(err(
                        "cluster mode mein transaction ke andar read nahi chalta (Commit ke baad padho)",
                    ));
                }
                // Level na diya ho to STRONG (surakshit default).
                if s.consistency.unwrap_or(Consistency::Strong) == Consistency::Strong {
                    // STRONG: sirf leader, aur pehle majority se leadership confirm + apply barrier (linearizable).
                    if !self.node.is_leader() {
                        return Err(Stop::Redirect {
                            msg: "STRONG read ke liye leader chahiye (ya level EVENTUAL karo)"
                                .into(),
                            leader: self.node.leader().map(|l| l.1),
                        });
                    }
                    match self.node.read_barrier().await {
                        Ok(()) => {}
                        Err(ProposeError::NotLeader {
                            leader_id,
                            leader_addr,
                        }) => {
                            return Err(Stop::Redirect {
                                msg: format!("ab ye node leader nahi raha (leader: {leader_id:?})"),
                                leader: leader_addr,
                            })
                        }
                        Err(e) => {
                            return Err(Stop::Error(format!("STRONG read nahi ho saka: {e}")))
                        }
                    }
                }
                // EVENTUAL: kisi bhi node par local read, bina barrier ke (purana data ho sakta hai).
                // Local, blocking executor: tokio worker ko rokne se bachane ke liye alag thread.
                let exec = Arc::clone(&self.exec);
                tokio::task::spawn_blocking(move || exec.execute(&mut Session::new(), op))
                    .await
                    .map_err(|e| Stop::Error(e.to_string()))?
                    .map(|r| vec![r])
                    .map_err(|e| Stop::Error(e.to_string()))
            }
        }
    }
}
