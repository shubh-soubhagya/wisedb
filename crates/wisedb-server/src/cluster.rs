//! Cluster mode: writes Raft ke zariye, reads local.
//!
//! - **Write ops** (`CreateTable`, `DropTable`, `CreateIndex`, `Insert`, `Remove`, `Modify`, `PutKv`): har ek ek
//!   `Command` (ek atomic transaction) ban kar leader ke through majority ko jaata hai.
//! - **`Begin` .. `Commit`**: beech ke writes session mein jama hote hain, `Commit` par **ek** Command (atomic).
//!   Transaction ke andar read (writes se pehle) leader par STRONG chalta hai aur uski padhi keys ke hash command ke
//!   saath jaate hain: apply par kuch badla ho to poori command `CONFLICT` (decision 0057). Row locks nahi.
//! - **Reads** (`Fetch`, `Nearest`, `GetKv`), level ke hisaab se:
//!   - `STRONG` (default): sirf leader par, aur pehle `read_barrier` (majority se leadership confirm + apply) =
//!     linearizable. Follower par leader ka pata de kar mana (client wahan dobara bheje).
//!   - `EVENTUAL`: kisi bhi node ki local state, bina barrier (sasta, par purana data ho sakta hai).
//! - Follower ko write mila to `leader_addr` ke saath error (forwarding v2 mein).

use std::collections::HashSet;
use std::sync::Arc;

use wisedb_exec::{ExecLimits, Executor, QueryResult, Session};
use wisedb_lang::{Consistency, Language, Op, Prepared, PreparedCache, ReadCheck};
use wisedb_model::{Datum, PathSeg};
use wisedb_raft::addr::client_of;
use wisedb_raft::{ProposeError, RaftNode};
use wisedb_storage::{Component, Reservation};

use crate::convert::{code_of, result_to_pb};
use crate::gate::ServiceConfig;
use crate::pb::{CursorResponse, ErrorCode, ExecuteResponse, ResultChunk};
use crate::sessions::{Reapable, SessionTable};
use crate::statement::{resolve, StmtInput};
use crate::stream::{
    cursor_fetch, cursor_open, cursor_response, padded, ChunkTx, Emitter, StreamConfig,
};

#[derive(Default)]
struct ClusterSession {
    /// `Some` = `Begin` ho chuka, ops jama ho rahe hain.
    buffer: Option<Vec<Op>>,
    // Is transaction ke reads ke check (decision 0057): commit par jaanche jaate hain.
    checks: HashSet<ReadCheck>,
    /// `Begin` kab hua (buffer ki umar).
    buffer_started: Option<std::time::Instant>,
    // Buffer ke ops ke bytes (andaaza) aur unki memory ginti (Day 44).
    buffer_bytes: usize,
    buffer_mem: Option<Reservation>,
    consistency: Option<Consistency>,
    // Khule cursors: executor ka `Session` sirf cursor table ki tarah (uski apni txn use nahi hoti; cluster mein reads ke liye
    // session-txn nahi). Cursor snapshot isi node ke local state par hai.
    cursor_session: Session,
    // Prepared statements (Day 37).
    prepared: PreparedCache,
}

impl ClusterSession {
    // Transaction khatam: buffer, read checks aur unki memory ginti chhodo.
    fn end_txn(&mut self) -> (Option<Vec<Op>>, Vec<ReadCheck>, Option<Reservation>) {
        let ops = self.buffer.take();
        let checks = self.checks.drain().collect();
        self.buffer_bytes = 0;
        self.buffer_started = None;
        (ops, checks, self.buffer_mem.take())
    }
}

// Cluster mode mein buffer engine ki txn nahi pakadta (GC nahi rokta), par memory mein jama rehta hai: wahi seemayein.
impl Reapable for tokio::sync::Mutex<ClusterSession> {
    fn enforce_txn_age(&self, max: std::time::Duration) {
        if let Ok(mut s) = self.try_lock() {
            if s.buffer.is_some() && s.buffer_started.is_some_and(|t| t.elapsed() > max) {
                drop(s.end_txn());
            }
        }
    }

    fn reap_cursors(&self, idle: std::time::Duration, max_age: std::time::Duration) {
        if let Ok(mut s) = self.try_lock() {
            s.cursor_session.reap_cursors(idle, max_age);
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
    // Query buffers aur txn write set ki seemayein.
    work_mem: usize,
    max_txn_bytes: usize,
    // Streaming / cursor seemayein.
    stream: StreamConfig,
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
            | Op::Merge { .. }
            | Op::Update { .. }
            | Op::SetConflictMode { .. }
            // Stats har node apne data se banata hai: log se jaaye taaki sab nodes par ho.
            | Op::Analyze { .. }
            | Op::PutKv { .. }
    )
}

// Buffer/propose hone wale write op ke data ka andaaza (bytes). `Remove`/`Modify` ka asli write set apply par banta
// hai, leader ko pata nahi: unka sirf statement gina jaata hai.
fn op_bytes(op: &Op) -> usize {
    let row = |r: &[Datum]| Datum::row_mem_bytes(r);
    std::mem::size_of::<Op>()
        + match op {
            Op::Insert { rows, .. } => rows.iter().map(|r| row(r)).sum(),
            Op::PutKv { key, value } => key.len() + value.len(),
            Op::Modify { set, .. } => set.iter().map(|(n, v)| n.len() + v.mem_bytes()).sum(),
            Op::Merge { set, .. } => set.iter().map(|(n, _, v)| n.len() + v.mem_bytes()).sum(),
            Op::Update { set, .. } => set
                .iter()
                .map(|a| a.path.segs.len() * std::mem::size_of::<PathSeg>() + a.value.mem_bytes())
                .sum(),
            _ => 0,
        }
}

// Seema paar ka jawab (local mode ke `ExecError::TxnTooLarge` jaisa hi text aur code).
fn too_large(used: usize, limit: usize) -> Stop {
    let e = wisedb_exec::ExecError::TxnTooLarge { used, limit };
    Stop::Error(e.to_string(), code_of(e.kind()))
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
            work_mem: cfg.work_mem,
            max_txn_bytes: cfg.max_txn_bytes,
            stream: cfg.stream,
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

    /// Is session mein `Begin` wala buffer khula hai? (Lock busy ho to `false`.)
    pub fn has_open_txn(&self, id: &str) -> bool {
        self.sessions
            .get(id)
            .is_some_and(|s| s.try_lock().is_ok_and(|s| s.buffer.is_some()))
    }

    // Khaali id = ek-baar ka session; non-empty id table mein hona chahiye (client apna id nahi bana sakta).
    fn session(&self, id: &str) -> Option<Arc<tokio::sync::Mutex<ClusterSession>>> {
        if id.is_empty() {
            return Some(Default::default());
        }
        self.sessions.get(id)
    }

    /// Prepared statement session mein rakho (`None` = session nahi mila).
    pub async fn prepare(&self, session_id: &str, prepared: Prepared, max: usize) -> Option<u64> {
        let session = self.sessions.get(session_id)?;
        let mut s = session.lock().await;
        Some(s.prepared.insert(prepared, max))
    }

    /// Statements chalao (service ke `run_text` jaisa contract: pehle poora parse/bind, phir ek-ek).
    pub async fn run_text(
        &self,
        session_id: &str,
        input: &StmtInput,
        consistency: Option<Consistency>,
        admin: bool,
    ) -> ExecuteResponse {
        let Some(session) = self.session(session_id) else {
            return ExecuteResponse {
                error: "session nahi mila ya expire ho gaya".into(),
                code: ErrorCode::NotFound as i32,
                ..Default::default()
            };
        };
        let mut s = session.lock().await;
        let ops = match resolve(&self.lang, &mut s.prepared, input) {
            Ok(o) => o,
            Err((error, code)) => {
                return ExecuteResponse {
                    error,
                    code: code as i32,
                    ..Default::default()
                }
            }
        };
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
            // Leader badla aur entry ka haal pata nahi: redirect nahi (client dobara bhej deta), TIMEOUT jaisa "anjaan".
            Err(e @ ProposeError::Unknown(_)) => {
                Err(Stop::Error(e.to_string(), ErrorCode::Timeout))
            }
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

    // Read se pehle ka darwaza. Level na diya ho to STRONG (surakshit default): sirf leader, aur pehle majority se
    // leadership confirm + apply barrier (linearizable). EVENTUAL: kisi bhi node par local read, bina barrier (purana
    // data ho sakta hai).
    async fn read_gate(&self, level: Option<Consistency>) -> Result<(), Stop> {
        if level.unwrap_or(Consistency::Strong) != Consistency::Strong {
            return Ok(());
        }
        if !self.node.is_leader() {
            return Err(Stop::Redirect {
                msg: "STRONG read ke liye leader chahiye (ya level EVENTUAL karo)".into(),
                leader: self.node.leader().map(|l| client_of(&l.1).to_string()),
            });
        }
        match self.node.read_barrier().await {
            Ok(()) => Ok(()),
            Err(ProposeError::NotLeader {
                leader_id,
                leader_addr,
            }) => Err(Stop::Redirect {
                msg: format!("ab ye node leader nahi raha (leader: {leader_id:?})"),
                leader: leader_addr.map(|a| client_of(&a).to_string()),
            }),
            // Majority nahi mili: stale data nahi dete, client baad mein dobara try kare.
            Err(e) => Err(Stop::Error(
                format!("STRONG read nahi ho saka: {e}"),
                ErrorCode::Unavailable,
            )),
        }
    }

    // ---- streaming aur cursors

    /// `text` ke statements stream karo (service ke `execute_stream` ka cluster roop). `Fetch` lazy chunks mein
    /// (read-gate ke baad local snapshot se); baaki statements `run_op` se, nateeja ek chunk mein. Galti aaye to aakhri chunk.
    pub async fn stream_text(
        &self,
        session_id: &str,
        input: &StmtInput,
        consistency: Option<Consistency>,
        admin: bool,
        tx: ChunkTx,
    ) {
        let st = self.stream;
        let send = |c: ResultChunk| {
            let tx = tx.clone();
            async move { tx.send_timeout(Ok(padded(c)), st.idle).await.is_ok() }
        };
        let fail = |statement: usize, msg: String, code: ErrorCode, leader: Option<String>| {
            send(ResultChunk {
                statement: statement as u32,
                error: msg,
                leader_addr: leader.unwrap_or_default(),
                code: code as i32,
                ..Default::default()
            })
        };
        let Some(session) = self.session(session_id) else {
            fail(
                0,
                "session nahi mila ya expire ho gaya".into(),
                ErrorCode::NotFound,
                None,
            )
            .await;
            return;
        };
        let mut s = session.lock().await;
        let ops = match resolve(&self.lang, &mut s.prepared, input) {
            Ok(o) => o,
            Err((msg, code)) => {
                fail(0, msg, code, None).await;
                return;
            }
        };
        if consistency.is_some() {
            s.consistency = consistency;
        }
        let total = ops.len();
        if total == 0 {
            send(ResultChunk {
                end_of_stream: true,
                ..Default::default()
            })
            .await;
        }
        for (n, op) in ops.into_iter().enumerate() {
            let stop = match op {
                Op::Fetch { .. } | Op::Aggregate(_) if s.buffer.is_none() => {
                    if let Err(stop) = self.read_gate(s.consistency).await {
                        Some(stop)
                    } else {
                        let exec = Arc::clone(&self.exec);
                        let tx2 = tx.clone();
                        let opts = wisedb_exec::StreamOpts {
                            chunk_rows: st.chunk_rows,
                            chunk_bytes: st.chunk_bytes,
                        };
                        let deadline = std::time::Instant::now() + st.timeout;
                        let work_mem = self.work_mem;
                        let done = tokio::task::spawn_blocking(move || {
                            let em = Emitter::new(tx2, st.idle, total);
                            let mut session = Session::new();
                            session.limits = ExecLimits {
                                deadline: Some(deadline),
                                max_rows: None,
                                work_mem: Some(work_mem),
                                max_txn_bytes: None,
                            };
                            let mut keep = true;
                            let r = exec.execute_stream(&mut session, op, opts, &mut |c| {
                                keep = em.chunk(n, &c);
                                keep
                            });
                            (r, keep)
                        })
                        .await;
                        match done {
                            Ok((Ok(()), true)) => None,
                            // Receiver gaya / padh nahi raha: ruk jao.
                            Ok((Ok(()), false)) => return,
                            Ok((Err(e), _)) => Some(Stop::Error(e.to_string(), code_of(e.kind()))),
                            Err(e) => Some(Stop::Error(e.to_string(), ErrorCode::Internal)),
                        }
                    }
                }
                other => match self.run_op(&mut s, other, admin).await {
                    Ok(results) => {
                        let k = results.len();
                        for (i, r) in results.iter().enumerate() {
                            let ok = send(ResultChunk {
                                statement: n as u32,
                                result: Some(result_to_pb(r)),
                                end_of_statement: true,
                                end_of_stream: n + 1 == total && i + 1 == k,
                                ..Default::default()
                            })
                            .await;
                            if !ok {
                                return;
                            }
                        }
                        None
                    }
                    Err(stop) => Some(stop),
                },
            };
            if let Some(stop) = stop {
                match stop {
                    Stop::Error(m, c) => fail(n, m, c, None).await,
                    Stop::Redirect { msg, leader } => {
                        fail(n, msg, ErrorCode::NotLeader, leader).await
                    }
                };
                return;
            }
        }
    }

    // Stop ko cursor response mein.
    fn stop_to_cursor(stop: Stop) -> CursorResponse {
        match stop {
            Stop::Error(e, code) => CursorResponse {
                error: e,
                code: code as i32,
                ..Default::default()
            },
            Stop::Redirect { msg, leader } => CursorResponse {
                error: msg,
                leader_addr: leader.unwrap_or_default(),
                code: ErrorCode::NotLeader as i32,
                ..Default::default()
            },
        }
    }

    // Cursor table (`cursor_session`) par blocking kaam: table ko bahar nikal kar thread ko do, wapas rakh do.
    async fn with_cursors<R: Send + 'static>(
        &self,
        s: &mut ClusterSession,
        f: impl FnOnce(&mut Session) -> R + Send + 'static,
    ) -> Result<R, Stop> {
        let mut cs = std::mem::take(&mut s.cursor_session);
        let joined = tokio::task::spawn_blocking(move || {
            let r = f(&mut cs);
            (cs, r)
        })
        .await;
        match joined {
            Ok((cs, r)) => {
                s.cursor_session = cs;
                Ok(r)
            }
            Err(e) => Err(Stop::Error(e.to_string(), ErrorCode::Internal)),
        }
    }

    /// Cursor kholo (read-gate ke baad, isi node ke local snapshot par).
    pub async fn open_cursor(
        &self,
        session_id: &str,
        input: &StmtInput,
        consistency: Option<Consistency>,
        first_rows: u32,
    ) -> CursorResponse {
        let Some(session) = self.sessions.get(session_id) else {
            return CursorResponse {
                error: "session nahi mila ya expire ho gaya".into(),
                code: ErrorCode::NotFound as i32,
                ..Default::default()
            };
        };
        let mut s = session.lock().await;
        if consistency.is_some() {
            s.consistency = consistency;
        }
        if s.buffer.is_some() {
            return CursorResponse {
                error: "transaction ke andar cursor nahi chalta".into(),
                code: ErrorCode::Invalid as i32,
                ..Default::default()
            };
        }
        if let Err(stop) = self.read_gate(s.consistency).await {
            return Self::stop_to_cursor(stop);
        }
        let ops = match resolve(&self.lang, &mut s.prepared, input) {
            Ok(o) => o,
            Err(e) => return cursor_response(Err(e)),
        };
        let (exec, st) = (Arc::clone(&self.exec), self.stream);
        s.cursor_session.limits.work_mem = Some(self.work_mem);
        match self
            .with_cursors(&mut s, move |cs| {
                cursor_response(cursor_open(&exec, cs, ops, first_rows, &st))
            })
            .await
        {
            Ok(r) => r,
            Err(stop) => Self::stop_to_cursor(stop),
        }
    }

    /// Cursor se agla page.
    pub async fn fetch_more(&self, session_id: &str, cursor_id: u64, rows: u32) -> CursorResponse {
        let Some(session) = self.sessions.get(session_id) else {
            return CursorResponse {
                error: "session nahi mila ya expire ho gaya".into(),
                code: ErrorCode::NotFound as i32,
                ..Default::default()
            };
        };
        let mut s = session.lock().await;
        let (exec, st) = (Arc::clone(&self.exec), self.stream);
        match self
            .with_cursors(&mut s, move |cs| {
                cursor_response(cursor_fetch(&exec, cs, cursor_id, rows, &st))
            })
            .await
        {
            Ok(r) => r,
            Err(stop) => Self::stop_to_cursor(stop),
        }
    }

    /// Cursor band karo; tha to `true`.
    pub async fn close_cursor(&self, session_id: &str, cursor_id: u64) -> bool {
        match self.sessions.get(session_id) {
            Some(session) => session.lock().await.cursor_session.close_cursor(cursor_id),
            None => false,
        }
    }

    // Transaction ke buffer + read checks ki memory ginti.
    fn account(&self, s: &mut ClusterSession, used: usize) {
        s.buffer_mem
            .get_or_insert_with(|| Reservation::new(self.exec.memory(), Component::TxnBuffers))
            .resize(used);
    }

    // Executor ka blocking kaam alag thread par, error wire code ke saath.
    async fn blocking<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Executor) -> wisedb_exec::Result<R> + Send + 'static,
    ) -> Result<R, Stop> {
        let exec = Arc::clone(&self.exec);
        tokio::task::spawn_blocking(move || f(&exec))
            .await
            .map_err(|e| Stop::Error(e.to_string(), ErrorCode::Internal))?
            .map_err(|e| Stop::Error(e.to_string(), code_of(e.kind())))
    }

    // Transaction ke andar read (decision 0057): hamesha STRONG (leader + barrier), aur padhi cheez ka check jama.
    async fn txn_read(&self, s: &mut ClusterSession, op: Op) -> Result<QueryResult, Stop> {
        // Buffered writes apply se pehle kahin nahi hain: unke baad ka read purana data dikhata. Saaf mana.
        if s.buffer.as_ref().is_some_and(|b| !b.is_empty()) {
            return Err(Stop::Error(
                "cluster transaction mein saare reads writes se pehle karo (apne writes commit tak nahi dikhte)".into(),
                ErrorCode::Invalid,
            ));
        }
        self.read_gate(Some(Consistency::Strong)).await?;
        let limits = self.read_limits();
        let room = self.max_txn_bytes.saturating_sub(s.buffer_bytes);
        let (out, checks, bytes) = self
            .blocking(move |exec| exec.read_checked(limits, op, room))
            .await?;
        s.checks.extend(checks);
        s.buffer_bytes = s.buffer_bytes.saturating_add(bytes);
        self.account(s, s.buffer_bytes);
        Ok(out)
    }

    // Har read ki apni deadline aur row-seema (writes yahan nahi: wo Raft apply mein, deterministic).
    fn read_limits(&self) -> ExecLimits {
        ExecLimits {
            deadline: Some(std::time::Instant::now() + self.request_timeout),
            max_rows: Some(self.max_rows),
            work_mem: Some(self.work_mem),
            max_txn_bytes: None,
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
                s.end_txn();
                s.buffer = Some(Vec::new());
                s.buffer_started = Some(std::time::Instant::now());
                Ok(vec![QueryResult::Ok])
            }
            Op::Rollback => {
                let (ops, _, _) = s.end_txn();
                ops.ok_or_else(|| err("koi transaction khuli nahi hai"))?;
                Ok(vec![QueryResult::Ok])
            }
            Op::Commit => {
                // Propose ke poora hone tak ops RAM mein hain: ginti (`_held`) uske baad chhoote.
                let (ops, checks, _held) = s.end_txn();
                let mut ops = ops.ok_or_else(|| err("koi transaction khuli nahi hai"))?;
                if ops.is_empty() {
                    // Sirf padhne wali: log mein likhne ko kuch nahi. Barrier ke baad ek snapshot par saare reads jaancho.
                    if !checks.is_empty() {
                        self.read_gate(Some(Consistency::Strong)).await?;
                        self.blocking(move |exec| exec.validate_reads(&checks))
                            .await?;
                    }
                    return Ok(vec![QueryResult::Ok]);
                }
                let checked = !checks.is_empty();
                if checked {
                    // Writes se PEHLE, usi atomic command mein: har replica apply par wahi faisla leta hai.
                    ops.insert(0, Op::CheckReads { checks });
                }
                let mut r = self.propose(ops).await?;
                // Andar wale check ka `Ok` client ke statements mein se koi nahi.
                if checked && !r.is_empty() {
                    r.remove(0);
                }
                // Jama kiye gaye ops ke nateeje + Commit ka apna `Ok`.
                r.push(QueryResult::Ok);
                Ok(r)
            }
            Op::SetConsistency(c) => {
                s.consistency = Some(c);
                Ok(vec![QueryResult::Ok])
            }
            // Day 42: cluster transaction mein read hi nahi hota aur writes Raft apply par bante hain, to leader ka lock
            // kisi ko nahi rokta. Chupchap "lock ho gaya" kehne se behtar saaf mana.
            Op::LockRows { .. } => Err(err("row lock cluster mode mein abhi supported nahi")),
            // Cluster mein har ack Raft log fsync ke baad hi hota hai (Strict se kam nahi): maan lo, kuch badalta nahi.
            Op::SetDurability(_) => Ok(vec![QueryResult::Ok]),
            Op::AdminAddNode { .. } | Op::AdminRemoveNode { .. } | Op::AdminStatus => {
                if s.buffer.is_some() {
                    return Err(err("transaction ke andar admin command nahi chalta"));
                }
                self.admin_op(op, admin).await
            }
            // Stats isi node ke hain: read-gate (leader/barrier) ki zaroorat nahi.
            stats @ (Op::ShowMemory | Op::ShowConflicts) => self
                .exec
                .execute(&mut Session::new(), stats)
                .map(|r| vec![r])
                .map_err(|e| Stop::Error(e.to_string(), code_of(e.kind()))),
            op if is_write(&op) => {
                // Seema leader par, propose se PEHLE: Raft apply mein node-local seema lagana nodes ko alag kar deta.
                let used = op_bytes(&op)
                    + if s.buffer.is_some() {
                        s.buffer_bytes
                    } else {
                        0
                    };
                if used > self.max_txn_bytes {
                    // Poori transaction rollback.
                    s.end_txn();
                    return Err(too_large(used, self.max_txn_bytes));
                }
                match s.buffer.as_mut() {
                    // Transaction ke andar: abhi sirf jama; asli nateeja Commit par.
                    Some(buf) => {
                        buf.push(op);
                        s.buffer_bytes = used;
                        self.account(s, used);
                        Ok(vec![QueryResult::Ok])
                    }
                    None => self.propose(vec![op]).await,
                }
            }
            op if s.buffer.is_some() => self.txn_read(s, op).await.map(|r| vec![r]),
            op => {
                self.read_gate(s.consistency).await?;
                // EVENTUAL: kisi bhi node par local read, bina barrier ke (purana data ho sakta hai).
                // Local, blocking executor: tokio worker ko rokne se bachane ke liye alag thread.
                let limits = self.read_limits();
                self.blocking(move |exec| {
                    let mut session = Session::new();
                    session.limits = limits;
                    exec.execute(&mut session, op)
                })
                .await
                .map(|r| vec![r])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyze_is_replicated_and_explain_is_a_read() {
        // ANALYZE storage mein likhta hai: Raft log se hi jaana chahiye, warna sirf ek node par hota
        let analyze = Op::Analyze { table: "t".into() };
        assert!(is_write(&analyze));
        assert!(!is_write(&Op::Explain(Box::new(analyze))));
        // Day 57: aggregate sirf read hai, Raft log mein nahi jaata.
        assert!(!is_write(&Op::Aggregate(Box::new(wisedb_lang::AggQuery {
            table: "t".into(),
            items: Vec::new(),
            filter: None,
            group: Vec::new(),
            having: None,
            having_calls: Vec::new(),
            order: Vec::new(),
            limit: None,
            offset: 1,
        }))));
    }
}
