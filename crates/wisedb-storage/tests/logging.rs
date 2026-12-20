//! Logs ka test: `tracing` events sach mein nikalte hain (flush, compaction, open).
//!
//! Alag integration test (alag process) kyunki global subscriber process mein sirf ek baar lagta hai, aur flusher
//! thread ke events thread-local subscriber se nahi dikhte.

use std::io::Write;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use tracing_subscriber::fmt::MakeWriter;
use wisedb_storage::{Db, DbOptions, Engine, SyncMode};

// Logs ko memory mein jama karne wala writer.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[test]
fn flush_compaction_and_open_are_logged() {
    let capture = Capture::default();
    tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .init();

    let dir = tempfile::tempdir().unwrap();
    let options = DbOptions {
        sync_mode: SyncMode::OsDecides,
        ..DbOptions::default()
    };
    {
        let db = Db::open_with_options(dir.path(), options).unwrap();
        for i in 0..50u32 {
            db.put(Bytes::from(format!("k{i}")), Bytes::from_static(b"v"))
                .unwrap();
        }
        db.flush().unwrap();
        db.compact().unwrap();
    }
    let text = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("wisedb khula"), "{text}");
    assert!(text.contains("memtable SSTable mein flush hua"), "{text}");
    assert!(text.contains("compaction poora hua"), "{text}");
    assert!(text.contains("entries=50"), "{text}");
}
