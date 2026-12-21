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

use wisedb_exec::{ExecLimits, Executor, QueryResult, Session};
use wisedb_lang::{Consistency, Language, Op};
use wisedb_model::Datum;
use wisedb_raft::addr::client_of;
use wisedb_raft::{ProposeError, RaftNode};

use crate::convert::{code_of, result_to_pb};
use crate::gate::ServiceConfig;
use crate::pb::{ErrorCode, ExecuteResponse};
use crate::sessions::{Reapable, SessionTable};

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
    // Write (propose) aur read ka adhiktam waqt, aur nateeje ki adhiktam rows.
    request_timeout: std::time::Duration,
    max_rows: usize,
}

// Admin kaam (catch-up samet) ka adhiktam waqt.
const ADMIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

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
    Error(String, ErrorCode),
    Redirect { msg: String, leader: Option<String> },
}

impl ClusterBackend {
    /// `node` ke upar.
    pub fn new(
        lang: Arc<Language>,
        exec: Arc<Executor>,
        node: Arc<RaftNode>,
        cfg: &ServiceConfig,
    ) -> Self {
        Self {
            lang,
            exec,
            node,
            sessions: SessionTable::new(cfg.session),
            request_timeout: cfg.request_timeout,
            max_rows: cfg.max_result_rows,
        }
    }

    /// Naya session (server ka random id). Session isi node par rehta hai: leader badle (ya node restart ho) to
    /// client ko naya `OpenSession` karna padta hai, aur khuli transaction (jo isi node ke buffer mein thi) rollback maani jaati hai.
    pub fn open_session(&self) -> Result<String, String> {
        Ok(self.sessions.create(Default::default)?.0)
    }

    /// Session-ginti ka handle (`WiseDbService::session_counter`).
    pub fn session_counter(&self) -> Arc<dyn Fn() -> usize + Send + Sync> {
        self.sessions.counter()
    }

    /// Abhi kitne named sessions hain.
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Raft node (RPC handler ke liye).
    pub fn node(&self) -> &Arc<RaftNode> {
        &self.node
    }

    // Khaali id = ek-baar ka session; non-empty id table mein hona chahiye (client apna id nahi bana sakta).
    fn session(&self, id: &str) -> Option<Arc<tokio::sync::Mutex<ClusterSession>>> {
        if id.is_empty() {
            return Some(Default::default());
        }
        self.sessions.get(id)
    }

    /// `text` ke statements chalao (service ke `run_text` jaisa contract: pehle poora parse, phir ek-ek).
    pub async fn run_text(
        &self,
        session_id: &str,
        text: &str,
        consistency: Option<Consistency>,
        admin: bool,
    ) -> ExecuteResponse {
        let ops = match self.lang.parse_script(text) {
            Ok(o) => o,
            Err(e) => {
                return ExecuteResponse {
                    error: e.to_string(),
                    code: ErrorCode::Invalid as i32,
                    ..Default::default()
                }
            }
        };
        let Some(session) = self.session(session_id) else {
            return ExecuteResponse {
                error: "session nahi mila ya expire ho gaya".into(),
                code: ErrorCode::NotFound as i32,
                ..Default::default()
            };
        };
        let mut s = session.lock().await;
        if consistency.is_some() {
            s.consistency = consistency;
        }
        let mut results = Vec::new();
        for op in ops {
            match self.run_op(&mut s, op, admin).await {
                Ok(r) => results.extend(r.iter().map(result_to_pb)),
                Err(Stop::Error(e, code)) => {
                    return ExecuteResponse {
                        results,
                        error: e,
                        leader_addr: String::new(),
                        code: code as i32,
                    }
                }
                Err(Stop::Redirect { msg, leader }) => {
                    return ExecuteResponse {
                        results,
                        error: msg,
                        leader_addr: leader.unwrap_or_default(),
                        code: ErrorCode::NotLeader as i32,
                    }
                }
            }
        }
        ExecuteResponse {
            results,
            ..Default::default() // code = OK (0)
        }
    }

    async fn propose(&self, ops: Vec<Op>) -> Result<Vec<QueryResult>, Stop> {
        // Timeout par write ka nateeja ANJAAN hai: proposal log mein ja chuka ho sakta hai aur baad mein commit ho sakta hai.
        // Client ko saaf batate hain (TIMEOUT), taaki wo "fail hua" na maane; idempotent na ho to pehle padh kar dekhe.
        let proposed =
            match tokio::time::timeout(self.request_timeout, self.node.propose(ops)).await {
                Ok(p) => p,
                Err(_) => {
                    return Err(Stop::Error(
                        "write ka waqt nikal gaya: nateeja anjaan hai (commit ho sakta hai)".into(),
                        ErrorCode::Timeout,
                    ))
                }
            };
        match proposed {
            Ok(r) => match r.error {
                None => Ok(r.results),
                // Command ki apni galti (har node par wahi): kism node ne bhej di (`CommandResult.kind`).
                Some(e) => Err(Stop::Error(e, r.kind.map_or(ErrorCode::Internal, code_of))),
            },
            Err(ProposeError::NotLeader {
                leader_id,
                leader_addr,
            }) => Err(Stop::Redirect {
                msg: format!("ye node leader nahi hai (leader: {leader_id:?})"),
                leader: leader_addr.map(|a| client_of(&a).to_string()),
            }),
            // Raft ne mana kiya (quorum nahi, shutdown, ...): baad mein / dusre node par try karo.
            Err(e) => Err(Stop::Error(e.to_string(), ErrorCode::Unavailable)),
        }
    }

    // Cluster admin command (client port par): admin token zaroori, membership badlaav sirf leader par aur ek waqt par ek.
    async fn admin_op(&self, op: Op, admin: bool) -> Result<Vec<QueryResult>, Stop> {
        if !admin {
            return Err(Stop::Error(
                "admin command ke liye admin token chahiye (server --admin-token-file, client x-admin-token)".into(),
                ErrorCode::PermissionDenied,
            ));
        }
        if matches!(op, Op::AdminStatus) {
            return Ok(vec![self.status_rows()]);
        }
        // Membership badlaav leader par: follower par leader ka client address lautao (CLI wahan dobara bhejta hai).
        if !self.node.is_leader() {
            return Err(Stop::Redirect {
                msg: "admin command leader par chalta hai".into(),
                leader: self.node.leader().map(|l| client_of(&l.1).to_string()),
            });
        }
        // `peer#client` dono chahiye: bina client address ke redirect kaam nahi karega (kaam shuru karne se pehle jaanch).
        if let Op::AdminAddNode { addr, .. } = &op {
            match addr.split_once('#') {
                Some((p, c)) if !p.is_empty() && !c.is_empty() => {}
                _ => {
                    return Err(Stop::Error(
                        "addr `peer_addr#client_addr` hona chahiye (dono scheme ke saath)".into(),
                        ErrorCode::Invalid,
                    ))
                }
            }
        }
        // Remove ki jaanch kaam shuru karne se pehle: anjaana node NOT_FOUND, aakhri voter INVALID.
        if let Op::AdminRemoveNode { id } = &op {
            let voters = self.node.voters();
            if !voters.contains(id) {
                return Err(Stop::Error(
                    format!("node {id} cluster ka voter nahi hai"),
                    ErrorCode::NotFound,
                ));
            }
            if voters.len() == 1 {
                return Err(Stop::Error(
                    "aakhri voter nahi hataya ja sakta".into(),
                    ErrorCode::Invalid,
                ));
            }
        }
        let node = &self.node;
        let work = async move {
            match op {
                Op::AdminAddNode { id, addr } => {
                    // 1. learner jodo (catch-up tak ruko), 2. catch-up ke baad voter banao (incremental add).
                    node.add_learner(id, addr).await?;
                    node.add_voters(std::collections::BTreeSet::from([id]))
                        .await
                }
                Op::AdminRemoveNode { id } => node.remove_node(id).await,
                _ => Ok(()),
            }
        };
        // Catch-up bada snapshot ho to lamba chalta hai: request_timeout se alag, lamba admin waqt.
        match tokio::time::timeout(ADMIN_TIMEOUT, work).await {
            Err(_) => Err(Stop::Error(
                "admin kaam ka waqt nikal gaya: nateeja anjaan, `status` se dekho".into(),
                ErrorCode::Timeout,
            )),
            Ok(Ok(())) => Ok(vec![QueryResult::Ok]),
            Ok(Err(ProposeError::NotLeader {
                leader_id,
                leader_addr,
            })) => Err(Stop::Redirect {
                msg: format!("ab ye node leader nahi raha (leader: {leader_id:?})"),
                leader: leader_addr.map(|a| client_of(&a).to_string()),
            }),
            Ok(Err(e)) => Err(Stop::Error(e.to_string(), ErrorCode::Unavailable)),
        }
    }

    // `AdminStatus` ka nateeja: har node ek row.
    fn status_rows(&self) -> QueryResult {
        let opt = |v: Option<u64>| v.map_or(Datum::Null, |x| Datum::Int(x as i64));
        let rows = self
            .node
            .status()
            .into_iter()
            .map(|n| {
                vec![
                    Datum::Int(n.id as i64),
                    Datum::Text(n.addr),
                    Datum::Text(n.role),
                    opt(n.matched),
                    opt(n.lag),
                    opt(n.applied),
                ]
            })
            .collect();
        QueryResult::Rows {
            cols: ["id", "addr", "role", "matched", "lag", "applied"]
                .map(String::from)
                .to_vec(),
            rows,
        }
    }

    async fn run_op(
        &self,
        s: &mut ClusterSession,
        op: Op,
        admin: bool,
    ) -> Result<Vec<QueryResult>, Stop> {
        let err = |m: &str| Stop::Error(m.to_string(), ErrorCode::Invalid);
        match op {
            Op::Begin => {
                // Buffer isi node ki memory mein rehta hai: Commit usi leader tak pahunche, isliye shuru hi leader par.
                if !self.node.is_leader() {
                    return Err(Stop::Redirect {
                        msg: "transaction leader par shuru karo".into(),
                        leader: self.node.leader().map(|l| client_of(&l.1).to_string()),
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
            Op::AdminAddNode { .. } | Op::AdminRemoveNode { .. } | Op::AdminStatus => {
                if s.buffer.is_some() {
                    return Err(err("transaction ke andar admin command nahi chalta"));
                }
                self.admin_op(op, admin).await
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
                            leader: self.node.leader().map(|l| client_of(&l.1).to_string()),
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
                                leader: leader_addr.map(|a| client_of(&a).to_string()),
                            })
                        }
                        // Majority nahi mili: stale data nahi dete, client baad mein dobara try kare.
                        Err(e) => {
                            return Err(Stop::Error(
                                format!("STRONG read nahi ho saka: {e}"),
                                ErrorCode::Unavailable,
                            ))
                        }
                    }
                }
                // EVENTUAL: kisi bhi node par local read, bina barrier ke (purana data ho sakta hai).
                // Local, blocking executor: tokio worker ko rokne se bachane ke liye alag thread.
                let exec = Arc::clone(&self.exec);
                let (timeout, max_rows) = (self.request_timeout, self.max_rows);
                tokio::task::spawn_blocking(move || {
                    // Har read ki apni deadline aur row-seema (writes yahan nahi: wo Raft apply mein, deterministic).
                    let mut session = Session::new();
                    session.limits = ExecLimits {
                        deadline: Some(std::time::Instant::now() + timeout),
                        max_rows: Some(max_rows),
                    };
                    exec.execute(&mut session, op)
                })
                .await
                .map_err(|e| Stop::Error(e.to_string(), ErrorCode::Internal))?
                .map(|r| vec![r])
                .map_err(|e| Stop::Error(e.to_string(), code_of(e.kind())))
            }
        }
    }
}
