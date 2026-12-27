//! Day 43: `ExecuteStream` (chunks, backpressure, disconnect) aur cursors (`OpenCursor/FetchMore/CloseCursor`), asli TCP par.
//! Koi fixed sleep nahi: condition tak poll, timeout ke saath.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Channel;
use wisedb_exec::Executor;
use wisedb_lang::Language;
use wisedb_model::ModelDb;
use wisedb_server::pb::wise_db_client::WiseDbClient;
use wisedb_server::pb::{
    CloseCursorRequest, Consistency, CursorResponse, ErrorCode, ExecuteRequest, FetchMoreRequest,
    OpenCursorRequest, OpenSessionRequest, ResultChunk,
};
use wisedb_server::{
    serve, ServeConfig, ServiceConfig, SessionLimits, StreamConfig, WiseDbService,
};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Srv {
    _dir: TempDir,
    addr: String,
    c: WiseDbClient<Channel>,
    exec: Arc<Executor>,
    gate: Arc<wisedb_server::Gate>,
}

async fn start(cfg: ServiceConfig) -> Srv {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path().join("db")).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    let svc = WiseDbService::with_config(lang, Executor::new(ModelDb::new(mgr)), cfg);
    let (gate, exec) = (svc.gate(), svc.executor());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(
        svc,
        TcpListenerStream::new(listener),
        ServeConfig {
            token: None,
            tls: None,
            drain: Duration::from_secs(5),
            peer: None,
        },
        std::future::pending(),
    ));
    Srv {
        _dir: dir,
        addr: addr.clone(),
        c: WiseDbClient::new(small_window_channel(addr).await),
        exec,
        gate,
    }
}

// Client ki receive window chhoti aur tay (adaptive band). Wajah: isi process wale test mein badi window (64 KiB+) par
// server ka scan rukne se pehle bahut aage (kai MB - 40 MB) nikal jaata hai, to 20k rows ki table par "ruka" dikhta hi
// nahi. Ye aage nikalna poori tarah samjha nahi gaya. Alag processes mein naapne par (200 MB nateeja, client padhna band)
// server ki memory flat rahi (+15 MB tak): dekho docs/decisions/0029.
async fn small_window_channel(addr: String) -> Channel {
    window_channel(addr, 16 * 1024).await
}

// Tay (adaptive band) receive window wala channel.
async fn window_channel(addr: String, window: u32) -> Channel {
    tonic::transport::Endpoint::from_shared(addr)
        .unwrap()
        .initial_stream_window_size(window)
        .initial_connection_window_size(window)
        .http2_adaptive_window(false)
        .connect()
        .await
        .unwrap()
}
fn stream_cfg(chunk_rows: usize, buffer: usize) -> ServiceConfig {
    ServiceConfig {
        stream: StreamConfig {
            chunk_rows,
            buffer_chunks: buffer,
            ..StreamConfig::default()
        },
        ..ServiceConfig::default()
    }
}

async fn open(c: &mut WiseDbClient<Channel>) -> String {
    c.open_session(OpenSessionRequest {})
        .await
        .unwrap()
        .into_inner()
        .session_id
}

async fn run(c: &mut WiseDbClient<Channel>, session: &str, text: &str) {
    let r = c
        .execute(ExecuteRequest {
            session_id: session.into(),
            text: text.into(),
            consistency: Consistency::Default as i32,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert!(r.error.is_empty(), "`{text}`: {}", r.error);
}

// `n` rows wali table `t ( id, pad )`.
async fn big_table(c: &mut WiseDbClient<Channel>, session: &str, n: usize) {
    table(c, session, n, 20).await;
}

// `n` rows, har ek ka `pad` `pad_len` bytes. Backpressure tests mein pad bada rakhte hain, taaki poora nateeja http/2 aur
// TCP ke buffers mein na sama jaaye (warna server ka scan bina rukke poora ho jaata hai).
async fn table(c: &mut WiseDbClient<Channel>, session: &str, n: usize, pad_len: usize) {
    run(
        c,
        session,
        "kw_make kw_tbl t ( id t_int, pad t_text ) kw_key ( id );",
    )
    .await;
    let pad = "x".repeat(pad_len);
    for start in (0..n).step_by(200) {
        let rows: Vec<String> = (start..(start + 200).min(n))
            .map(|i| format!("({i},'{pad}')"))
            .collect();
        run(
            c,
            session,
            &format!("kw_put t ( id, pad ) kw_rows {};", rows.join(",")),
        )
        .await;
    }
}

async fn stream(
    c: &mut WiseDbClient<Channel>,
    session: &str,
    text: &str,
) -> tonic::Streaming<ResultChunk> {
    c.execute_stream(ExecuteRequest {
        session_id: session.into(),
        text: text.into(),
        consistency: Consistency::Default as i32,
        ..Default::default()
    })
    .await
    .unwrap()
    .into_inner()
}

// Condition tak poll (timeout par panic).
async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !cond() {
        assert!(Instant::now() < end, "timeout: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn ids(r: &CursorResponse) -> Vec<i64> {
    use wisedb_server::pb::value::Kind;
    r.result
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .map(|row| match row.values[0].kind {
            Some(Kind::Int(i)) => i,
            _ => panic!("int chahiye"),
        })
        .collect()
}

#[tokio::test]
async fn stream_delivers_every_row_in_chunks_and_marks_the_end_exactly_once() {
    let mut s = start(stream_cfg(1000, 4)).await;
    let sess = open(&mut s.c).await;
    big_table(&mut s.c, &sess, 5_000).await;
    let mut st = stream(&mut s.c, &sess, "kw_get id kw_from t;").await;
    let mut chunks = Vec::new();
    while let Some(c) = st.message().await.unwrap() {
        chunks.push(c);
    }
    assert_eq!(chunks.len(), 5, "5000 rows / 1000 = 5 chunks");
    let rows: usize = chunks
        .iter()
        .map(|c| c.result.as_ref().unwrap().rows.len())
        .sum();
    assert_eq!(rows, 5_000);
    assert_eq!(
        chunks[0].result.as_ref().unwrap().columns,
        vec!["id".to_string()]
    );
    assert!(chunks[1..]
        .iter()
        .all(|c| c.result.as_ref().unwrap().columns.is_empty()));
    assert_eq!(chunks.iter().filter(|c| c.end_of_stream).count(), 1);
    assert!(chunks.last().unwrap().end_of_stream && chunks.last().unwrap().end_of_statement);
    assert!(chunks.iter().all(|c| c.error.is_empty()));
}

#[tokio::test]
async fn multi_statement_script_streams_each_statement_in_order() {
    let mut s = start(stream_cfg(2, 4)).await;
    let sess = open(&mut s.c).await;
    let mut st = stream(
        &mut s.c,
        &sess,
        "kw_make kw_tbl t ( id t_int ) kw_key ( id ); kw_put t ( id ) kw_rows (1),(2),(3); kw_get id kw_from t;",
    )
    .await;
    let mut seen = Vec::new();
    while let Some(c) = st.message().await.unwrap() {
        seen.push((c.statement, c.end_of_statement, c.end_of_stream));
    }
    // create, insert, fetch(2 + 1 rows)
    assert_eq!(
        seen,
        vec![
            (0, true, false),
            (1, true, false),
            (2, false, false),
            (2, true, true)
        ]
    );
}

#[tokio::test]
async fn unary_execute_keeps_max_rows_but_streaming_has_no_row_cap() {
    let mut s = start(ServiceConfig {
        max_result_rows: 100,
        ..stream_cfg(500, 4)
    })
    .await;
    let sess = open(&mut s.c).await;
    big_table(&mut s.c, &sess, 3_000).await;
    let r =
        s.c.execute(ExecuteRequest {
            session_id: sess.clone(),
            text: "kw_get id kw_from t;".into(),
            consistency: 0,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r.code, ErrorCode::ResourceExhausted as i32, "{}", r.error);
    let mut st = stream(&mut s.c, &sess, "kw_get id kw_from t;").await;
    let mut n = 0;
    while let Some(c) = st.message().await.unwrap() {
        assert!(c.error.is_empty(), "{}", c.error);
        n += c.result.unwrap().rows.len();
    }
    assert_eq!(n, 3_000);
}

#[tokio::test]
async fn errors_come_as_the_last_chunk_with_a_code() {
    let mut s = start(stream_cfg(10, 4)).await;
    let sess = open(&mut s.c).await;
    big_table(&mut s.c, &sess, 20).await;
    for (text, code) in [
        ("kw_get zzz kw_from t;", ErrorCode::Invalid),
        ("kw_get id kw_from nope;", ErrorCode::NotFound),
        ("this is not a statement", ErrorCode::Invalid),
    ] {
        let mut st = stream(&mut s.c, &sess, text).await;
        let last = st.message().await.unwrap().unwrap();
        assert!(!last.error.is_empty(), "{text}");
        assert_eq!(last.code, code as i32, "{text}: {}", last.error);
        assert!(
            st.message().await.unwrap().is_none(),
            "error ke baad kuch nahi"
        );
    }
    // anjaana session stream shuru hone se pehle NOT_FOUND
    let e =
        s.c.execute_stream(ExecuteRequest {
            session_id: "nahi-hai".into(),
            text: "kw_get id kw_from t;".into(),
            consistency: 0,
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(e.code(), tonic::Code::NotFound);
}

#[tokio::test]
async fn slow_client_holds_the_server_scan_back_instead_of_buffering_everything() {
    let mut s = start(stream_cfg(100, 2)).await;
    let sess = open(&mut s.c).await;
    let total = 20_000;
    table(&mut s.c, &sess, total, 2_000).await; // ~40 MB: transport buffers se bada
    let before = s.exec.rows_scanned();
    let mut st = stream(&mut s.c, &sess, "kw_get id kw_from t;").await;
    let first = st.message().await.unwrap().unwrap();
    assert_eq!(first.result.unwrap().rows.len(), 100);
    // Client ab nahi padhta. Server ka scan tab tak badhta hai jab tak channel (2) + producer ka haath ka chunk + transport
    // ke buffers bhar na jaayein, phir rukna chahiye: rows_scanned kuch der stable ho jaata hai.
    let (mut last, mut stable) = (0u64, 0);
    let end = Instant::now() + Duration::from_secs(20);
    while stable < 15 {
        assert!(Instant::now() < end, "scan kabhi ruka nahi");
        tokio::time::sleep(Duration::from_millis(20)).await;
        let now = s.exec.rows_scanned() - before;
        stable = if now == last { stable + 1 } else { 0 };
        last = now;
    }
    // Poori 30_000 nahi: channel + http2/tcp window ke kuch chunks tak hi. (100 rows/chunk, ~40 bytes/row.)
    assert!(
        last < (total as u64) / 2,
        "client ne nahi padha phir bhi server ne {last}/{total} rows scan kar li"
    );
    // Ab client padhta hai: baaki sab rows aati hain (scan ruka hua tha, kuch khoya nahi).
    let mut n = 100;
    while let Some(c) = st.message().await.unwrap() {
        assert!(c.error.is_empty());
        n += c.result.unwrap().rows.len();
    }
    assert_eq!(n, total);
}

#[tokio::test]
async fn client_disconnect_mid_stream_stops_the_scan_and_frees_the_snapshot() {
    let mut s = start(stream_cfg(100, 2)).await;
    let sess = open(&mut s.c).await;
    let total = 20_000;
    table(&mut s.c, &sess, total, 2_000).await;
    let before = s.exec.rows_scanned();
    let mut st = stream(&mut s.c, &sess, "kw_get id kw_from t;").await;
    st.message().await.unwrap().unwrap();
    // Stream chalte waqt ek aur commit: snapshot (stream ka) peeche hai, watermark uspar ruka.
    run(&mut s.c, "", "kw_put t ( id, pad ) kw_rows (999999,'z');").await;
    let engine = Arc::clone(s.exec.db().manager().engine());
    assert!(engine.gc_watermark() < s.exec.db().manager().last_committed());
    drop(st); // client chala gaya
              // Server ka scan thread khatam: admission wapas, aur snapshot chhoot gaya (watermark commit tak aaya).
    let (gate, mgr) = (Arc::clone(&s.gate), Arc::clone(s.exec.db().manager()));
    wait_until("stream ka kaam khatam + admission wapas", || {
        gate.inflight() == 0
    })
    .await;
    // Inserts se chala background auto-analyze bhi apna snapshot pakde ho sakta hai (dheemi machine par 20 s se lamba):
    // wo is test ka hissa nahi, pehle use khatam hone do.
    s.exec.db().wait_auto_analyze();
    wait_until("watermark aage badha (snapshot chhoot gaya)", || {
        // Watermark naye txn par hi sarakta hai: ek chhota read chalao.
        let _ = mgr.begin();
        engine.gc_watermark() == mgr.last_committed()
    })
    .await;
    let scanned = s.exec.rows_scanned() - before;
    assert!(
        scanned < total as u64 / 2,
        "disconnect ke baad bhi {scanned} rows scan hui"
    );
}

#[tokio::test]
async fn client_that_stops_reading_is_dropped_after_the_idle_timeout_and_sees_a_truncated_stream() {
    let mut cfg = stream_cfg(50, 1);
    cfg.stream.idle = Duration::from_millis(200);
    let mut s = start(cfg).await;
    let sess = open(&mut s.c).await;
    table(&mut s.c, &sess, 20_000, 2_000).await;
    let mut st = stream(&mut s.c, &sess, "kw_get id kw_from t;").await;
    st.message().await.unwrap().unwrap();
    // Padhna band, par connection khula: producer idle timeout par chhod deta hai (admission wapas).
    let gate = Arc::clone(&s.gate);
    wait_until("idle client chhoda gaya", || gate.inflight() == 0).await;
    // Ab padho: kuch chunks (channel mein bache) milte hain, par `end_of_stream` kabhi nahi: stream kata hua hai.
    let mut finished = false;
    let mut errored = false;
    while let Ok(Some(c)) = st.message().await {
        finished |= c.end_of_stream;
        errored |= !c.error.is_empty();
    }
    assert!(
        !finished && !errored,
        "kata hua stream (na end, na error) dikhna chahiye"
    );
}

#[tokio::test]
async fn stream_deadline_ends_it_with_a_timeout_error_chunk() {
    let mut cfg = stream_cfg(10, 1);
    cfg.stream.timeout = Duration::from_millis(300);
    let mut s = start(cfg).await;
    let sess = open(&mut s.c).await;
    table(&mut s.c, &sess, 20_000, 2_000).await;
    // Stream 64 KiB window par padho: 16 KiB par 20 KB ke chunks chhote DATA frames mein toot-te hain aur h2 client
    // apni hi "too_many_data_frames" suraksha se connection kaat deta hai (flaky: 60 mein 14 baar).
    let mut reader = WiseDbClient::new(window_channel(s.addr.clone(), 64 * 1024).await);
    let mut st = stream(&mut reader, &sess, "kw_get id kw_from t;").await;
    st.message().await.unwrap().unwrap();
    // Deadline guzarne do (client dheema): scan agle chunk par `Timeout` dega.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut last = None;
    while let Some(c) = st.message().await.unwrap() {
        last = Some(c);
    }
    let last = last.unwrap();
    assert_eq!(last.code, ErrorCode::Timeout as i32, "{}", last.error);
    assert!(!last.end_of_stream);
}

// Nanhe chunks (ek-ek row) aur client jo thodi der padhta nahi: h2 client chhote frames ginkar connection kaat deta tha
// ("too_many_data_frames"). Ab har row aani chahiye.
#[tokio::test]
async fn a_slow_reader_of_tiny_chunks_keeps_its_connection() {
    let mut s = start(stream_cfg(1, 1)).await;
    let sess = open(&mut s.c).await;
    big_table(&mut s.c, &sess, 3_000).await;
    let mut reader = WiseDbClient::new(window_channel(s.addr.clone(), 64 * 1024).await);
    let before = s.exec.rows_scanned();
    let mut st = stream(&mut reader, &sess, "kw_get id kw_from t;").await;
    // Client padhe bina ruka hai, server window bharne tak bhejta hai: ~180 bina padhe nanhe frames par connection katta tha.
    let exec = Arc::clone(&s.exec);
    wait_until("window bhar gayi", || exec.rows_scanned() - before >= 230).await;
    let (mut rows, mut ended) = (0, false);
    while let Some(c) = st.message().await.unwrap() {
        rows += c.result.map_or(0, |r| r.rows.len());
        ended |= c.end_of_stream;
    }
    assert_eq!((rows, ended), (3_000, true));
}

#[tokio::test]
async fn cursor_pages_through_a_snapshot_and_closes_itself_when_done() {
    let mut s = start(stream_cfg(100, 4)).await;
    let sess = open(&mut s.c).await;
    big_table(&mut s.c, &sess, 1_000).await;
    let open_resp =
        s.c.open_cursor(OpenCursorRequest {
            session_id: sess.clone(),
            text: "kw_get id kw_from t;".into(),
            consistency: 0,
            first_rows: 10,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert!(open_resp.error.is_empty(), "{}", open_resp.error);
    assert_eq!(ids(&open_resp), (0..10).collect::<Vec<_>>());
    let id = open_resp.cursor_id;
    // Cursor khulne ke baad likhaai: uske snapshot mein nahi.
    run(&mut s.c, &sess, "kw_put t ( id, pad ) kw_rows (5000,'z');").await;
    run(&mut s.c, &sess, "kw_del kw_from t kw_when id == 500;").await;
    let mut all = ids(&open_resp);
    loop {
        let r =
            s.c.fetch_more(FetchMoreRequest {
                session_id: sess.clone(),
                cursor_id: id,
                rows: 300,
            })
            .await
            .unwrap()
            .into_inner();
        assert!(r.error.is_empty(), "{}", r.error);
        assert!(ids(&r).len() <= 300);
        all.extend(ids(&r));
        if r.done {
            break;
        }
    }
    assert_eq!(
        all,
        (0..1_000).collect::<Vec<_>>(),
        "snapshot ke baad ka kuch nahi dikhna chahiye"
    );
    // done par cursor khud band: ab NOT_FOUND.
    let r =
        s.c.fetch_more(FetchMoreRequest {
            session_id: sess,
            cursor_id: id,
            rows: 1,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r.code, ErrorCode::NotFound as i32);
}

#[tokio::test]
async fn cursor_rules_named_session_one_statement_limit_and_close() {
    let mut cfg = stream_cfg(100, 4);
    cfg.stream.max_cursors = 2;
    let mut s = start(cfg).await;
    let sess = open(&mut s.c).await;
    big_table(&mut s.c, &sess, 50).await;
    let open_req = |session: &str, text: &str| OpenCursorRequest {
        session_id: session.into(),
        text: text.into(),
        consistency: 0,
        first_rows: 0,
        ..Default::default()
    };
    // bina session
    let r =
        s.c.open_cursor(open_req("", "kw_get id kw_from t;"))
            .await
            .unwrap()
            .into_inner();
    assert_eq!(r.code, ErrorCode::Invalid as i32);
    // do statement / fetch ke alawa
    let r =
        s.c.open_cursor(open_req(&sess, "kw_get id kw_from t; kw_get id kw_from t;"))
            .await
            .unwrap()
            .into_inner();
    assert_eq!(r.code, ErrorCode::Invalid as i32, "{}", r.error);
    let r =
        s.c.open_cursor(open_req(&sess, "kw_put t ( id, pad ) kw_rows (900,'z');"))
            .await
            .unwrap()
            .into_inner();
    assert_ne!(
        r.code,
        ErrorCode::Ok as i32,
        "fetch ke alawa statement par cursor nahi khulna chahiye"
    );
    assert!(!r.error.is_empty());
    // limit 2
    let a =
        s.c.open_cursor(open_req(&sess, "kw_get id kw_from t;"))
            .await
            .unwrap()
            .into_inner();
    let b =
        s.c.open_cursor(open_req(&sess, "kw_get id kw_from t;"))
            .await
            .unwrap()
            .into_inner();
    assert!(a.error.is_empty() && b.error.is_empty());
    assert_ne!(a.cursor_id, b.cursor_id);
    let c =
        s.c.open_cursor(open_req(&sess, "kw_get id kw_from t;"))
            .await
            .unwrap()
            .into_inner();
    assert_eq!(c.code, ErrorCode::ResourceExhausted as i32, "{}", c.error);
    // close: jagah banti hai
    let closed =
        s.c.close_cursor(CloseCursorRequest {
            session_id: sess.clone(),
            cursor_id: a.cursor_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(closed.closed);
    let again =
        s.c.close_cursor(CloseCursorRequest {
            session_id: sess.clone(),
            cursor_id: a.cursor_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!again.closed);
    let d =
        s.c.open_cursor(open_req(&sess, "kw_get id kw_from t;"))
            .await
            .unwrap()
            .into_inner();
    assert!(d.error.is_empty(), "{}", d.error);
    // doosre session ka cursor id is session mein nahi chalta
    let other = open(&mut s.c).await;
    let r =
        s.c.fetch_more(FetchMoreRequest {
            session_id: other,
            cursor_id: b.cursor_id,
            rows: 1,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r.code, ErrorCode::NotFound as i32);
}

#[tokio::test]
async fn idle_cursor_expires_and_releases_the_gc_watermark() {
    let mut cfg = stream_cfg(100, 4);
    cfg.session = SessionLimits {
        cursor_idle_ttl: Duration::from_millis(200),
        ..SessionLimits::default()
    };
    let mut s = start(cfg).await;
    let sess = open(&mut s.c).await;
    big_table(&mut s.c, &sess, 100).await;
    let o =
        s.c.open_cursor(OpenCursorRequest {
            session_id: sess.clone(),
            text: "kw_get id kw_from t;".into(),
            consistency: 0,
            first_rows: 5,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert!(o.error.is_empty(), "{}", o.error);
    let engine = Arc::clone(s.exec.db().manager().engine());
    let mgr = Arc::clone(s.exec.db().manager());
    run(&mut s.c, &sess, "kw_put t ( id, pad ) kw_rows (7000,'z');").await;
    assert!(
        engine.gc_watermark() < mgr.last_committed(),
        "cursor ne watermark roka hona chahiye"
    );
    // Cursor ko chhuay BINA intezaar (har FetchMore use "use" karta hai): sirf reaper hi snapshot chhod sakta hai, aur
    // wahi watermark ko aage badhne deta hai.
    wait_until("reaper ne cursor hataya aur watermark aage badha", || {
        let _ = mgr.begin(); // watermark naye txn par hi sarakta hai
        engine.gc_watermark() == mgr.last_committed()
    })
    .await;
    let r =
        s.c.fetch_more(FetchMoreRequest {
            session_id: sess,
            cursor_id: o.cursor_id,
            rows: 1,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r.code, ErrorCode::NotFound as i32, "{}", r.error);
}
