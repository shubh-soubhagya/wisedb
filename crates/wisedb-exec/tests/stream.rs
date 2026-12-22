//! Day 43: lazy pipeline, chunked streaming aur cursors (executor level).

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{Chunk, Executor, QueryResult, Session, StreamOpts};
use wisedb_lang::{Language, Op};
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    lang: Language,
    ex: Executor,
    s: Session,
}

fn env() -> Env {
    let dir = TempDir::new().unwrap();
    let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    Env {
        _dir: dir,
        lang,
        ex: Executor::new(ModelDb::new(mgr)),
        s: Session::new(),
    }
}

impl Env {
    fn op(&self, text: &str) -> Op {
        self.lang.parse(text).unwrap()
    }
    fn ok(&mut self, text: &str) -> QueryResult {
        let op = self.op(text);
        self.ex
            .execute(&mut self.s, op)
            .unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }
    // `n` rows wali table `t ( id, v, pad )`: id = 0..n, v = id % 10, pad = lamba text.
    fn big_table(&mut self, n: usize) {
        self.ok("kw_make kw_tbl t ( id t_int, v t_int, pad t_text ) kw_key ( id )");
        let pad = "x".repeat(60);
        for start in (0..n).step_by(1000) {
            let rows: Vec<String> = (start..(start + 1000).min(n))
                .map(|i| format!("({i},{},'{pad}')", i % 10))
                .collect();
            self.ok(&format!(
                "kw_put t ( id, v, pad ) kw_rows {}",
                rows.join(",")
            ));
        }
    }
    // Ek statement stream karke saare chunks.
    fn stream(&mut self, text: &str, opts: StreamOpts) -> Vec<Chunk> {
        let op = self.op(text);
        let mut out = Vec::new();
        self.ex
            .execute_stream(&mut self.s, op, opts, &mut |c| {
                out.push(c);
                true
            })
            .unwrap();
        out
    }
    fn blocks_read(&self) -> u64 {
        let m = self.ex.db().manager().engine().inner().metrics();
        m.block_cache_hits + m.block_cache_misses
    }
}

fn rows_of(chunks: &[Chunk]) -> Vec<Vec<Datum>> {
    chunks
        .iter()
        .flat_map(|c| match c {
            Chunk::Rows { rows, .. } => rows.clone(),
            Chunk::Other(_) => vec![],
        })
        .collect()
}

#[test]
fn limit_stops_the_scan_early_instead_of_reading_the_whole_table() {
    let mut e = env();
    e.big_table(20_000);
    // Data SSTable mein ho (memtable mein nahi), taaki "blocks padhe" ka matlab ho.
    e.ex.db().manager().engine().inner().flush().unwrap();

    let b0 = e.blocks_read();
    let s0 = e.ex.rows_scanned();
    let QueryResult::Rows { rows, .. } = e.ok("kw_get id kw_from t kw_cap 10") else {
        panic!("rows chahiye");
    };
    let (blocks_limit, scanned_limit) = (e.blocks_read() - b0, e.ex.rows_scanned() - s0);
    assert_eq!(rows.len(), 10);
    assert!(
        scanned_limit <= 10,
        "limit 10 par {scanned_limit} rows padhi"
    );

    let b1 = e.blocks_read();
    let s1 = e.ex.rows_scanned();
    let QueryResult::Rows { rows, .. } = e.ok("kw_get id kw_from t") else {
        panic!("rows chahiye");
    };
    let (blocks_full, scanned_full) = (e.blocks_read() - b1, e.ex.rows_scanned() - s1);
    assert_eq!(rows.len(), 20_000);
    assert_eq!(scanned_full, 20_000);
    // Limit wale scan ne poori table ke blocks ka bahut chhota hissa chhua.
    assert!(
        blocks_limit * 20 < blocks_full,
        "limit: {blocks_limit} blocks, poora: {blocks_full} blocks"
    );
}

#[test]
fn limit_applies_after_the_filter_and_still_stops_early() {
    let mut e = env();
    e.big_table(20_000);
    // v == 3 har 10 mein se ek row: 5 matches ke liye ~50 rows padhni chahiye, 20k nahi.
    let s0 = e.ex.rows_scanned();
    let QueryResult::Rows { rows, .. } = e.ok("kw_get id kw_from t kw_when v == 3 kw_cap 5") else {
        panic!("rows chahiye");
    };
    assert_eq!(
        rows.iter().map(|r| r[0].clone()).collect::<Vec<_>>(),
        vec![
            Datum::Int(3),
            Datum::Int(13),
            Datum::Int(23),
            Datum::Int(33),
            Datum::Int(43)
        ]
    );
    let scanned = e.ex.rows_scanned() - s0;
    assert_eq!(
        scanned, 44,
        "filter ke saath 5 matches = 44 rows padhi jaani thi"
    );
}

#[test]
fn stream_chunks_by_rows_and_by_bytes_and_marks_the_last() {
    let mut e = env();
    e.big_table(2_500);
    let chunks = e.stream(
        "kw_get kw_all kw_from t",
        StreamOpts {
            chunk_rows: 1000,
            chunk_bytes: usize::MAX,
        },
    );
    let sizes: Vec<usize> = chunks
        .iter()
        .map(|c| match c {
            Chunk::Rows { rows, .. } => rows.len(),
            Chunk::Other(_) => panic!("rows chunk chahiye"),
        })
        .collect();
    assert_eq!(sizes, vec![1000, 1000, 500]);
    // columns sirf pehle chunk mein, `last` sirf aakhri par.
    let flags: Vec<(bool, bool)> = chunks
        .iter()
        .map(|c| match c {
            Chunk::Rows { cols, last, .. } => (cols.is_some(), *last),
            Chunk::Other(_) => unreachable!(),
        })
        .collect();
    assert_eq!(flags, vec![(true, false), (false, false), (false, true)]);
    // Bytes seema: har row ~100 bytes (8*3 + 60 + ...), 10 KiB par ~100 rows ka chunk.
    let chunks = e.stream(
        "kw_get kw_all kw_from t",
        StreamOpts {
            chunk_rows: 1_000_000,
            chunk_bytes: 10 * 1024,
        },
    );
    assert!(
        chunks.len() > 20,
        "bytes seema par bahut chunks chahiye: {}",
        chunks.len()
    );
    for c in &chunks {
        if let Chunk::Rows {
            rows, last: false, ..
        } = c
        {
            assert!(rows.len() < 200, "{} rows ek chunk mein", rows.len());
        }
    }
    assert_eq!(rows_of(&chunks).len(), 2_500);
}

#[test]
fn empty_result_still_sends_columns_and_the_last_marker() {
    let mut e = env();
    e.big_table(10);
    let chunks = e.stream("kw_get id kw_from t kw_when v == 99", StreamOpts::default());
    assert_eq!(
        chunks,
        vec![Chunk::Rows {
            cols: Some(vec!["id".into()]),
            rows: vec![],
            last: true
        }]
    );
}

#[test]
fn stream_equals_execute_for_every_data_model() {
    let mut e = env();
    e.ok("kw_make kw_wide ev ( d t_text, ts t_int, v t_float kw_maybe, tag t_text kw_maybe ) kw_part ( d ) kw_clust ( ts )");
    e.ok("kw_put ev ( d, ts, v, tag ) kw_rows ('a',3,3.5,'p'), ('a',1,1.5,'q'), ('a',2,2.5,'r'), ('b',1,9.0,'s')");
    e.ok("kw_make kw_doc posts");
    e.ok(r#"kw_put posts ( id, doc ) kw_rows (1, '{"n":5}'), (2, '{"n":9}'), (3, '{"n":1}')"#);
    for q in [
        "kw_get kw_all kw_from ev kw_when d == 'a'",
        "kw_get ts kw_from ev kw_when d == 'a' kw_and ts > 1 kw_cap 1",
        "kw_get kw_all kw_from posts",
        "kw_get id, n kw_from posts kw_when n > 2",
        "kw_get kw_all kw_from posts kw_when id == 2",
    ] {
        let QueryResult::Rows { rows, cols } = e.ok(q) else {
            panic!("rows chahiye");
        };
        let chunks = e.stream(
            q,
            StreamOpts {
                chunk_rows: 1,
                chunk_bytes: usize::MAX,
            },
        );
        assert_eq!(rows_of(&chunks), rows, "{q}");
        let Chunk::Rows { cols: c0, .. } = &chunks[0] else {
            panic!()
        };
        assert_eq!(c0.as_ref(), Some(&cols), "{q}");
    }
}

#[test]
fn non_fetch_statement_comes_as_one_other_chunk() {
    let mut e = env();
    e.big_table(3);
    let chunks = e.stream(
        "kw_put t ( id, v, pad ) kw_rows (100,1,'z')",
        StreamOpts::default(),
    );
    assert_eq!(chunks, vec![Chunk::Other(QueryResult::Affected(1))]);
}

#[test]
fn stream_stops_reading_when_the_receiver_goes_away() {
    let mut e = env();
    e.big_table(20_000);
    let s0 = e.ex.rows_scanned();
    let op = e.op("kw_get kw_all kw_from t");
    let mut got = 0;
    e.ex.execute_stream(
        &mut e.s,
        op,
        StreamOpts {
            chunk_rows: 100,
            chunk_bytes: usize::MAX,
        },
        &mut |_| {
            got += 1;
            false // client gaya
        },
    )
    .unwrap();
    assert_eq!(got, 1);
    // Pehle chunk ke baad scan ruk gaya: 100 rows (+ ek agli se zyada nahi).
    assert!(
        e.ex.rows_scanned() - s0 <= 101,
        "{} rows padhi",
        e.ex.rows_scanned() - s0
    );
}

#[test]
fn stream_errors_surface_before_any_row() {
    let mut e = env();
    e.big_table(5);
    let op = e.op("kw_get zzz kw_from t");
    let r =
        e.ex.execute_stream(&mut e.s, op, StreamOpts::default(), &mut |_| true);
    assert!(r.is_err(), "anjaana column pehle hi pakda jaana chahiye");
    let op = e.op("kw_get id kw_from t kw_when zzz == 1");
    assert!(e
        .ex
        .execute_stream(&mut e.s, op, StreamOpts::default(), &mut |_| true)
        .is_err());
    let op = e.op("kw_get id kw_from nope");
    assert!(e
        .ex
        .execute_stream(&mut e.s, op, StreamOpts::default(), &mut |_| true)
        .is_err());
}

#[test]
fn cursor_pages_equal_the_full_result_and_see_only_its_snapshot() {
    let mut e = env();
    e.big_table(1_000);
    let op = e.op("kw_get id, v kw_from t kw_when v == 3");
    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
    assert_eq!(c.columns(), vec!["id".to_string(), "v".to_string()]);
    // Cursor khulne ke BAAD ki likhaai uske snapshot mein nahi dikhni chahiye.
    e.ok("kw_put t ( id, v, pad ) kw_rows (5003,3,'new')");
    e.ok("kw_del kw_from t kw_when id == 13");
    let mut all = Vec::new();
    loop {
        let (rows, done) = e.ex.fetch_more(&mut c, 7).unwrap();
        assert!(rows.len() <= 7);
        all.extend(rows);
        if done {
            break;
        }
    }
    let ids: Vec<i64> = all
        .iter()
        .map(|r| match r[0] {
            Datum::Int(i) => i,
            _ => panic!(),
        })
        .collect();
    let expect: Vec<i64> = (0..1000).filter(|i| i % 10 == 3).collect();
    assert_eq!(
        ids, expect,
        "snapshot ke baad ki 5003 nahi, aur 13 ka delete nahi dikhna chahiye"
    );
    assert!(c.is_done());
    // Khatam cursor aur rows nahi deta.
    assert_eq!(e.ex.fetch_more(&mut c, 7).unwrap(), (vec![], true));
}

#[test]
fn cursor_respects_limit_and_works_for_pk_index_wide_and_doc_sources() {
    let mut e = env();
    e.big_table(100);
    // limit
    let op = e.op("kw_get id kw_from t kw_cap 25");
    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
    let mut n = 0;
    loop {
        let (rows, done) = e.ex.fetch_more(&mut c, 10).unwrap();
        n += rows.len();
        if done {
            break;
        }
    }
    assert_eq!(n, 25);
    // pk lookup (ek row)
    let op = e.op("kw_get id kw_from t kw_when id == 42");
    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
    assert_eq!(e.ex.fetch_more(&mut c, 1).unwrap().0.len(), 1);
    assert_eq!(e.ex.fetch_more(&mut c, 1).unwrap().0.len(), 0);
    // secondary index
    e.ok("kw_make kw_idx t . v");
    let op = e.op("kw_get id kw_from t kw_when v == 4");
    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
    let mut ids = Vec::new();
    loop {
        let (rows, done) = e.ex.fetch_more(&mut c, 3).unwrap();
        ids.extend(rows.into_iter().map(|r| r[0].clone()));
        if done {
            break;
        }
    }
    assert_eq!(ids.len(), 10);
    // wide: har row mein kai cells, page ki seema row par kate, adhi row nahi.
    e.ok("kw_make kw_wide ev ( d t_text, ts t_int, v t_float kw_maybe, tag t_text kw_maybe ) kw_part ( d ) kw_clust ( ts )");
    e.ok("kw_put ev ( d, ts, v, tag ) kw_rows ('a',1,1.5,'p'), ('a',2,2.5,'q'), ('a',3,3.5,'r'), ('a',4,4.5,'s'), ('a',5,5.5,'t')");
    let op = e.op("kw_get ts, v, tag kw_from ev kw_when d == 'a'");
    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
    let mut got = Vec::new();
    loop {
        let (rows, done) = e.ex.fetch_more(&mut c, 2).unwrap();
        assert!(rows.len() <= 2);
        got.extend(rows);
        if done {
            break;
        }
    }
    assert_eq!(got.len(), 5);
    assert_eq!(
        got[4],
        vec![Datum::Int(5), Datum::Float(5.5), Datum::Text("t".into())]
    );
    // document
    e.ok("kw_make kw_doc posts");
    e.ok(r#"kw_put posts ( id, doc ) kw_rows (1, '{"n":5}'), (2, '{"n":9}'), (3, '{"n":1}')"#);
    let op = e.op("kw_get id kw_from posts");
    let mut c = e.ex.open_cursor(&e.s, op).unwrap();
    let mut d = Vec::new();
    loop {
        let (rows, done) = e.ex.fetch_more(&mut c, 2).unwrap();
        d.extend(rows);
        if done {
            break;
        }
    }
    assert_eq!(d.len(), 3);
}

#[test]
fn cursor_holds_the_gc_watermark_until_closed_or_reaped() {
    let mut e = env();
    e.big_table(50);
    let eng = Arc::clone(e.ex.db().manager().engine());
    let op = e.op("kw_get id kw_from t");
    let c = e.ex.open_cursor(&e.s, op).unwrap();
    let pinned = c.read_ts();
    // Cursor ne snapshot pakda hai: naye commits ke baad bhi watermark uske read_ts par ruka rehna chahiye.
    for i in 0..5 {
        e.ok(&format!(
            "kw_put t ( id, v, pad ) kw_rows ({},1,'z')",
            1000 + i
        ));
    }
    assert!(e.ex.db().manager().last_committed().0 > pinned);
    let id = e.s.add_cursor(c, 8).unwrap();
    assert_eq!(e.s.cursor_count(), 1);
    assert_eq!(
        eng.gc_watermark().0,
        pinned,
        "cursor ke bina watermark aage nahi hona chahiye tha"
    );
    // Idle TTL guzri: sweep cursor hatata hai aur watermark aage badhta hai.
    std::thread::sleep(std::time::Duration::from_millis(30));
    let n = e.s.reap_cursors(
        std::time::Duration::from_millis(10),
        std::time::Duration::from_secs(60),
    );
    assert_eq!(n, 1);
    assert!(e.s.cursor_mut(id).is_none());
    // Watermark tab badalta hai jab koi naya txn begin/end ho.
    e.ok("kw_get id kw_from t kw_cap 1");
    assert!(eng.gc_watermark().0 > pinned, "watermark aage nahi badha");
    // close_cursor bhi chhodta hai.
    let op = e.op("kw_get id kw_from t");
    let c = e.ex.open_cursor(&e.s, op).unwrap();
    let id = e.s.add_cursor(c, 8).unwrap();
    assert!(e.s.close_cursor(id));
    assert!(!e.s.close_cursor(id));
}

#[test]
fn cursor_limits_per_session_and_not_inside_a_transaction() {
    let mut e = env();
    e.big_table(10);
    for _ in 0..2 {
        let op = e.op("kw_get id kw_from t");
        let c = e.ex.open_cursor(&e.s, op).unwrap();
        e.s.add_cursor(c, 2).unwrap();
    }
    let op = e.op("kw_get id kw_from t");
    let c = e.ex.open_cursor(&e.s, op).unwrap();
    assert!(
        e.s.add_cursor(c, 2).is_none(),
        "teesra cursor limit 2 par nahi chalna chahiye"
    );
    // transaction ke andar cursor nahi
    e.ok("kw_begin");
    let op = e.op("kw_get id kw_from t");
    assert!(e.ex.open_cursor(&e.s, op).is_err());
    e.ok("kw_rollback");
    // Fetch ke alawa kuch nahi
    let op = e.op("kw_put t ( id, v, pad ) kw_rows (99,1,'z')");
    assert!(e.ex.open_cursor(&e.s, op).is_err());
}

// Plan ka 1M-rows wala test: bahut bada table, `limit 10` sirf kuch blocks padhe. Debug build mein load dheema hai, isliye
// `#[ignore]`: `cargo test --release -p wisedb-exec --test stream -- --ignored --nocapture`.
#[test]
#[ignore = "1M rows: release mein chalao"]
fn one_million_rows_limit_10_reads_only_a_few_blocks() {
    let mut e = env();
    e.big_table(1_000_000);
    e.ex.db().manager().engine().inner().flush().unwrap();
    let (b0, s0) = (e.blocks_read(), e.ex.rows_scanned());
    let t = std::time::Instant::now();
    let QueryResult::Rows { rows, .. } = e.ok("kw_get id kw_from t kw_cap 10") else {
        panic!("rows chahiye");
    };
    let (took, blocks, scanned) = (t.elapsed(), e.blocks_read() - b0, e.ex.rows_scanned() - s0);
    println!("1M rows, limit 10: {blocks} blocks, {scanned} rows scanned, {took:?}");
    assert_eq!(rows.len(), 10);
    assert!(scanned <= 10, "{scanned} rows padhi");
    // 1M rows ~100 MB = ~25k blocks (4 KiB); 10 rows ke liye har SSTable se ek-do block kaafi.
    assert!(blocks <= 50, "{blocks} blocks padhe");
}
