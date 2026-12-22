//! Server ke memory flags: size parse karna, default budget (RAM ka 50%) aur budget se storage settings.

use wisedb_storage::{DbOptions, SyncMode};

// RAM pata na chale to itni maani jaati hai.
const ASSUMED_RAM: u64 = 4 << 30;

// Memtable isse chhota nahi (bahut chhota = har kuch writes par flush).
const MIN_MEMTABLE: usize = 64 << 10;

/// `"1024"`, `"64K"`, `"64M"`, `"2G"` (1024 ke guna) ko bytes mein. 0 ya galat text = `Err`.
pub fn parse_bytes(text: &str) -> Result<usize, String> {
    let text = text.trim();
    // Aakhri akshar unit ho to alag karo.
    let (number, shift) = match text.chars().last() {
        Some('k' | 'K') => (&text[..text.len() - 1], 10),
        Some('m' | 'M') => (&text[..text.len() - 1], 20),
        Some('g' | 'G') => (&text[..text.len() - 1], 30),
        _ => (text, 0),
    };
    number
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(1 << shift))
        .ok_or_else(|| format!("`{text}`: 1 ya zyada bytes chahiye (jaise 1048576, 64M, 2G)"))
}

/// Default budget: machine ki RAM ka aadha (RAM pata na chale to 4 GiB maan kar).
pub fn default_budget() -> usize {
    let half = total_ram().unwrap_or(ASSUMED_RAM) / 2;
    usize::try_from(half).unwrap_or(usize::MAX)
}

/// Budget ke hisaab se storage settings. Defaults **seema** hain (badhate nahi): block cache `min(32 MiB, budget/4)`,
/// memtable `min(4 MiB, budget/16)` (active + 2 frozen = budget ka 3/16 tak).
pub fn storage_options(budget: usize, sync_mode: SyncMode) -> DbOptions {
    let d = DbOptions::default();
    DbOptions {
        sync_mode,
        block_cache_bytes: d.block_cache_bytes.min(budget / 4),
        memtable_size_limit: d.memtable_size_limit.min(budget / 16).max(MIN_MEMTABLE),
        ..d
    }
}

// Windows: kernel32 se poori physical RAM (bahari crate ki zaroorat nahi).
#[cfg(windows)]
fn total_ram() -> Option<u64> {
    // Win32 ka `MEMORYSTATUSEX`: field order aur size wahi hona chahiye.
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        rest: [u64; 6],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
    }
    let mut status = MemoryStatusEx {
        length: std::mem::size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        rest: [0; 6],
    };
    // SAFETY: `status` sahi layout ka, likhne layak struct hai aur `length` uska size batata hai.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.total_phys)
}

// Linux: /proc/meminfo ki `MemTotal:  N kB` line (container cgroup limit NAHI dekhte).
#[cfg(not(windows))]
fn total_ram() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    line.split_whitespace()
        .nth(1)?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_parse_with_and_without_units() {
        assert_eq!(parse_bytes("512"), Ok(512));
        assert_eq!(parse_bytes("64K"), Ok(64 << 10));
        assert_eq!(parse_bytes("3m"), Ok(3 << 20));
        assert_eq!(parse_bytes("2G"), Ok(2 << 30));
        for bad in ["", "0", "M", "-1", "1.5G", "99999999999999999999G"] {
            assert!(parse_bytes(bad).is_err(), "{bad}");
        }
    }

    // Bada budget: defaults jaise; chhota budget: cache aur memtable chhote.
    #[test]
    fn storage_settings_follow_the_budget() {
        let d = DbOptions::default();
        let big = storage_options(1 << 40, SyncMode::EveryWrite);
        assert_eq!(big.block_cache_bytes, d.block_cache_bytes);
        assert_eq!(big.memtable_size_limit, d.memtable_size_limit);
        let small = storage_options(16 << 20, SyncMode::OsDecides);
        assert_eq!(small.block_cache_bytes, 4 << 20);
        assert_eq!(small.memtable_size_limit, 1 << 20);
        assert_eq!(small.sync_mode, SyncMode::OsDecides);
        assert_eq!(
            storage_options(1, SyncMode::EveryWrite).memtable_size_limit,
            MIN_MEMTABLE
        );
    }

    // Is machine par RAM padhi ja sakti hai.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn total_ram_is_readable() {
        assert!(total_ram().is_some_and(|r| r > 256 << 20));
    }
}
