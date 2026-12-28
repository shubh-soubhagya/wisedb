//! fsync microbenchmark (Phase P, Kaam A): `cargo run --release -p wisedb-bench --bin bench_fsync`.
//! WisedB ke bina sirf disk: ek file par record likho + sync karo. Isse do baatein pata chalti hain: Strict 1-client
//! raftaar ki chhat (≈ 1 / fsync waqt), aur sync_data (A1) / preallocation (A2) / write-through (A4) se kya milta.
//!
//! Options: `--ops 1000  --bytes 4096  --dir <path>` (default: temp folder; jis disk ko naapna ho wahan do).

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tempfile::TempDir;

#[derive(Clone, Copy)]
enum Sync {
    All,
    Data,
    // Sirf Windows: FILE_FLAG_WRITE_THROUGH se khuli file, alag flush call nahi.
    #[cfg(windows)]
    WriteThrough,
}

// File kholo. `prealloc` par pehle poori jagah zero likh kar sync, taaki baad ke writes file ka size na badlein.
fn open(path: &Path, sync: Sync, prealloc: Option<u64>) -> io::Result<File> {
    if let Some(len) = prealloc {
        let mut f = File::create(path)?;
        let zeros = vec![0u8; 1 << 20];
        let mut left = len;
        while left > 0 {
            let n = left.min(zeros.len() as u64) as usize;
            f.write_all(&zeros[..n])?;
            left -= n as u64;
        }
        f.sync_all()?;
    }
    let mut options = OpenOptions::new();
    options.create(true).write(true);
    #[cfg(windows)]
    if matches!(sync, Sync::WriteThrough) {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_WRITE_THROUGH.
        options.custom_flags(0x8000_0000);
    }
    #[cfg(not(windows))]
    let _ = sync;
    let mut f = options.open(path)?;
    f.seek(SeekFrom::Start(0))?;
    Ok(f)
}

fn run(
    name: &str,
    path: &Path,
    sync: Sync,
    prealloc: bool,
    ops: u64,
    bytes: usize,
) -> io::Result<()> {
    let _ = std::fs::remove_file(path);
    let mut f = open(path, sync, prealloc.then_some(ops * bytes as u64))?;
    let record = vec![7u8; bytes];
    let mut took = Vec::with_capacity(ops as usize);
    let started = Instant::now();
    for _ in 0..ops {
        let t = Instant::now();
        f.write_all(&record)?;
        match sync {
            Sync::All => f.sync_all()?,
            Sync::Data => f.sync_data()?,
            #[cfg(windows)]
            Sync::WriteThrough => {}
        }
        took.push(t.elapsed().as_nanos() as u64);
    }
    let secs = started.elapsed().as_secs_f64();
    took.sort_unstable();
    let pct = |q: f64| took[((took.len() - 1) as f64 * q) as usize] as f64 / 1000.0;
    println!(
        "{name:<28} {:>7.0} ops/s  p50={:>8.1}us p99={:>8.1}us max={:>9.1}us",
        ops as f64 / secs,
        pct(0.5),
        pct(0.99),
        pct(1.0)
    );
    drop(f);
    std::fs::remove_file(path)
}

fn main() -> io::Result<()> {
    let (mut ops, mut bytes, mut dir) = (1000u64, 4096usize, None::<PathBuf>);
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().expect("option ki value");
        match name.as_str() {
            "--ops" => ops = value.parse().expect("ops"),
            "--bytes" => bytes = value.parse().expect("bytes"),
            "--dir" => dir = Some(value.into()),
            other => panic!("anjaan option {other}"),
        }
    }
    assert!(ops > 0, "ops 0 nahi");
    let temp = match &dir {
        Some(d) => TempDir::new_in(d)?,
        None => TempDir::new()?,
    };
    let path = temp.path().join("fsync.bin");
    run("append + sync_all", &path, Sync::All, false, ops, bytes)?;
    run("append + sync_data", &path, Sync::Data, false, ops, bytes)?;
    run("prealloc + sync_all", &path, Sync::All, true, ops, bytes)?;
    run("prealloc + sync_data", &path, Sync::Data, true, ops, bytes)?;
    #[cfg(windows)]
    {
        run(
            "append + write-through",
            &path,
            Sync::WriteThrough,
            false,
            ops,
            bytes,
        )?;
        run(
            "prealloc + write-through",
            &path,
            Sync::WriteThrough,
            true,
            ops,
            bytes,
        )?;
    }
    Ok(())
}
