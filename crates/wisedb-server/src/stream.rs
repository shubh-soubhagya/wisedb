//! Streaming (`ExecuteStream`) aur cursors ke server-side helpers.
//!
//! **Backpressure:** chunks ek *bounded* `mpsc` channel se jaate hain (`buffer_chunks`, default 4). Producer (blocking
//! thread jo executor ka scan chalata hai) `send_timeout` par ruk jaata hai jab channel bhara ho, yaani client dheema ho
//! to scan aage nahi bhaagta: memory mein hamesha ~`(buffer_chunks + 1) x chunk` se zyada rows nahi hoti.
//! - Client stream band kare (receiver drop) -> `send` fail -> executor ka sink `false` -> scan aur snapshot turant chhoot.
//! - Chhote chunks [`padded`] hote hain: HTTP/2 client bina padhe pade nanhe frames ginta hai aur had par connection kaat deta hai.
//! - Client zinda par padh nahi raha -> `stream_idle` baad producer chhod deta hai (stream kata hua dikhta hai: `end_of_stream` nahi).

use std::time::Duration;

use prost::Message;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tonic::Status;
use wisedb_exec::Chunk;
use wisedb_model::Datum;

use crate::convert::{datum_to_pb, result_to_pb};
use crate::pb::{self, ErrorCode, ResultChunk};

/// Streaming aur cursors ki seemayein.
#[derive(Clone, Copy, Debug)]
pub struct StreamConfig {
    /// Ek chunk mein adhiktam rows.
    pub chunk_rows: usize,
    /// Ek chunk ka lagbhag adhiktam size (bytes).
    pub chunk_bytes: usize,
    /// Channel mein ek saath kitne chunks (backpressure ki seema).
    pub buffer_chunks: usize,
    /// Poore stream ka adhiktam waqt (scan ki deadline).
    pub timeout: Duration,
    /// Client itni der tak chunk na le to stream chhod do.
    pub idle: Duration,
    /// Ek session mein adhiktam khule cursors.
    pub max_cursors: usize,
    /// `FetchMore` mein ek baar mein adhiktam rows.
    pub max_fetch_rows: usize,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            chunk_rows: 1000,
            chunk_bytes: 1 << 20,
            buffer_chunks: 4,
            timeout: Duration::from_secs(600),
            idle: Duration::from_secs(30),
            max_cursors: 8,
            max_fetch_rows: 100_000,
        }
    }
}

// Isse chhote DATA frame ko h2 client "overhead" ginta hai (uska `DEFAULT_DATA_FRAME_OVERHEAD_THRESHOLD`).
const MIN_CHUNK_BYTES: usize = 256;

/// Chunk 256 bytes se chhota ho to utne tak bharti jodo.
///
/// h2 client har bina padhe `DATA` frame par `256 - len` ka kharcha jodta hai, aur window ke aadhe par "too_many_data_frames"
/// keh kar poora connection band kar deta hai: 64 KiB window par ~180 nanhe chunks kaafi hain. Client bas thoda dheema ho
/// (ya scan tez) to bina bharti ke sahi stream bhi toot jaata.
pub fn padded(mut chunk: ResultChunk) -> ResultChunk {
    let len = chunk.encoded_len();
    if len < MIN_CHUNK_BYTES {
        chunk.padding = vec![0; MIN_CHUNK_BYTES - len];
    }
    chunk
}

/// Channel ka bhejne wala hissa.
pub type ChunkTx = mpsc::Sender<Result<ResultChunk, Status>>;

/// Rows ko wire `ResultSet` mein (column naam `cols` agar diye hon).
pub fn rows_to_pb(cols: Vec<String>, rows: &[Vec<Datum>]) -> pb::ResultSet {
    pb::ResultSet {
        kind: pb::result_set::Kind::Rows as i32,
        columns: cols,
        rows: rows
            .iter()
            .map(|r| pb::Row {
                values: r.iter().map(datum_to_pb).collect(),
                distance: None,
            })
            .collect(),
        ..Default::default()
    }
}

/// Blocking thread se chunks bhejne wala. Har bhej `idle` ke timeout ke saath (dheema client ko hamesha nahi jhelte).
pub struct Emitter {
    handle: Handle,
    tx: ChunkTx,
    idle: Duration,
    total: usize,
}

impl Emitter {
    /// `total` = script ke kul statements (aakhri chunk par `end_of_stream` lagane ke liye). Tokio runtime ke andar se banao.
    pub fn new(tx: ChunkTx, idle: Duration, total: usize) -> Self {
        Self {
            handle: Handle::current(),
            tx,
            idle,
            total,
        }
    }

    // Ek chunk bhejo. `false` = receiver gaya ya padh nahi raha (ab scan rokna hai).
    fn send(&self, chunk: ResultChunk) -> bool {
        self.handle
            .block_on(self.tx.send_timeout(Ok(padded(chunk)), self.idle))
            .is_ok()
    }

    /// `statement` number ke executor chunk ko wire par. `false` = rukna hai.
    pub fn chunk(&self, statement: usize, c: &Chunk) -> bool {
        let (result, end) = match c {
            Chunk::Rows { cols, rows, last } => {
                (rows_to_pb(cols.clone().unwrap_or_default(), rows), *last)
            }
            Chunk::Other(r) => (result_to_pb(r), true),
        };
        self.send(ResultChunk {
            statement: statement as u32,
            result: Some(result),
            end_of_statement: end,
            end_of_stream: end && statement + 1 == self.total,
            ..Default::default()
        })
    }

    /// Khaali script: ek khaali chunk jo stream ko "poora" maarkta hai.
    pub fn finish_empty(&self) {
        self.send(ResultChunk {
            end_of_stream: true,
            ..Default::default()
        });
    }

    /// Stream ka aakhri chunk: galti.
    pub fn error(&self, statement: usize, msg: String, code: ErrorCode, leader: Option<String>) {
        self.send(ResultChunk {
            statement: statement as u32,
            error: msg,
            leader_addr: leader.unwrap_or_default(),
            code: code as i32,
            ..Default::default()
        });
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Cursors: local aur cluster dono backends yahi functions chalate hain (cursor `wisedb_exec::Session` mein rehta hai).

/// Cursor call ka nateeja.
pub struct CursorOutcome {
    /// Cursor ka id (done ho gaya ho to bhi wahi, par ab band hai).
    pub cursor_id: u64,
    /// Output columns.
    pub cols: Vec<String>,
    /// Is baar ki rows.
    pub rows: Vec<Vec<Datum>>,
    /// Ab aur rows nahi (cursor khud band ho chuka).
    pub done: bool,
}

/// Galti: (text, kism).
pub type CursorError = (String, ErrorCode);

fn exec_err(e: &wisedb_exec::ExecError) -> CursorError {
    (e.to_string(), crate::convert::code_of(e.kind()))
}

// `rows` maango to utni (0 = default chunk), par server ki seema se zyada nahi.
fn page_size(rows: u32, cfg: &StreamConfig) -> usize {
    match rows {
        0 => cfg.chunk_rows,
        n => (n as usize).min(cfg.max_fetch_rows),
    }
    .max(1)
}

/// `ops` (theek ek `Fetch`) par cursor kholo, `session` mein rakho. `first_rows > 0` ho to pehla page bhi.
pub fn cursor_open(
    exec: &wisedb_exec::Executor,
    session: &mut wisedb_exec::Session,
    mut ops: Vec<wisedb_lang::Op>,
    first_rows: u32,
    cfg: &StreamConfig,
) -> Result<CursorOutcome, CursorError> {
    if ops.len() != 1 {
        return Err((
            "cursor ke liye theek ek statement chahiye".into(),
            ErrorCode::Invalid,
        ));
    }
    let op = ops.remove(0);
    let cursor = exec.open_cursor(session, op).map_err(|e| exec_err(&e))?;
    let cols = cursor.columns();
    let id = session.add_cursor(cursor, cfg.max_cursors).ok_or_else(|| {
        (
            format!(
                "is session mein {} cursor khule hain (seema)",
                cfg.max_cursors
            ),
            ErrorCode::ResourceExhausted,
        )
    })?;
    if first_rows == 0 {
        return Ok(CursorOutcome {
            cursor_id: id,
            cols,
            rows: Vec::new(),
            done: false,
        });
    }
    cursor_fetch(exec, session, id, first_rows, cfg)
}

/// Cursor se agla page. Aakhri page par cursor khud band ho jaata hai (snapshot turant chhootta hai).
pub fn cursor_fetch(
    exec: &wisedb_exec::Executor,
    session: &mut wisedb_exec::Session,
    id: u64,
    rows: u32,
    cfg: &StreamConfig,
) -> Result<CursorOutcome, CursorError> {
    let Some(cursor) = session.cursor_mut(id) else {
        return Err((
            "cursor nahi mila (band ho gaya ya expire)".into(),
            ErrorCode::NotFound,
        ));
    };
    let cols = cursor.columns();
    let (rows, done) = exec
        .fetch_more(cursor, page_size(rows, cfg))
        .map_err(|e| exec_err(&e))?;
    if done {
        session.close_cursor(id);
    }
    Ok(CursorOutcome {
        cursor_id: id,
        cols,
        rows,
        done,
    })
}

/// `CursorOutcome` / galti ko wire response mein.
pub fn cursor_response(r: Result<CursorOutcome, CursorError>) -> pb::CursorResponse {
    match r {
        Ok(o) => pb::CursorResponse {
            cursor_id: o.cursor_id,
            result: Some(rows_to_pb(o.cols, &o.rows)),
            done: o.done,
            ..Default::default()
        },
        Err((msg, code)) => pb::CursorResponse {
            error: msg,
            code: code as i32,
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `padding` field se pehle ka client: apne jaane-pehchaane fields.
    #[derive(Clone, PartialEq, prost::Message)]
    struct OldChunk {
        #[prost(uint32, tag = "1")]
        statement: u32,
        #[prost(message, optional, tag = "2")]
        result: Option<pb::ResultSet>,
        #[prost(string, tag = "4")]
        error: String,
        #[prost(bool, tag = "7")]
        end_of_stream: bool,
    }

    // Chhota chunk 256 bytes tak bharta hai, bada waisa hi rehta hai, aur purana client dono wahi padhta hai jo pehle tha.
    #[test]
    fn small_chunks_are_padded_and_old_clients_ignore_the_padding() {
        for n in [0, 1, 30, 1000] {
            let rows: Vec<_> = (0..n).map(|i| vec![Datum::Int(i)]).collect();
            let chunk = ResultChunk {
                statement: 3,
                result: Some(rows_to_pb(vec!["id".into()], &rows)),
                end_of_stream: true,
                ..Default::default()
            };
            let sent = padded(chunk.clone());
            let bytes = sent.encode_to_vec();
            assert!(bytes.len() >= MIN_CHUNK_BYTES, "{n}: {}", bytes.len());
            assert_eq!(
                sent.padding.is_empty(),
                chunk.encoded_len() >= MIN_CHUNK_BYTES
            );
            let old = OldChunk::decode(&bytes[..]).unwrap();
            assert_eq!(old, OldChunk::decode(&chunk.encode_to_vec()[..]).unwrap());
            assert_eq!((old.statement, old.end_of_stream), (3, true));
            assert_eq!(old.result, chunk.result);
        }
    }
}
