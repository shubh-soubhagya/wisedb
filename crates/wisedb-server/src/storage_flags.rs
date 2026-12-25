//! Storage engine ke command-line flags -> [`DbOptions`].
//!
//! Alag module: parsing bina server chalaye test ho sake.

use wisedb_storage::DbOptions;

/// Usage line mein jodne ke liye.
pub const STORAGE_USAGE: &str = "[--max-wal-age-secs 300] [--max-wal-bytes 67108864] [--compaction-threads 1] [--l0-compaction-trigger 4] [--l0-slowdown-trigger 12] [--l0-stop-trigger 20] [--compaction-rate-mb 0] [--max-manifest-mb 4] [--async-sync-ms 10] [--max-levels 7] [--l1-bytes 67108864] [--level-multiplier 10] [--twcs-window 86400]";

// `--naam value` ka number; flag na ho to `None`, value na ho ya number na ho to error.
fn number(args: &[String], name: &str) -> Result<Option<u64>, String> {
    let Some(at) = args.iter().position(|a| a == name) else {
        return Ok(None);
    };
    args.get(at + 1)
        .and_then(|v| v.parse().ok())
        .map(Some)
        .ok_or_else(|| format!("{name}: poora number chahiye"))
}

/// `base` par storage flags laagu karta hai aur poori settings check karta hai.
///
/// 0 ka matlab: `--max-wal-age-secs`, `--max-wal-bytes`, `--compaction-rate-mb`, `--max-manifest-mb` mein "band".
pub fn storage_options(args: &[String], base: DbOptions) -> Result<DbOptions, String> {
    let mut options = base;
    // MB wale flags bytes mein; overflow par sabse bada (panic nahi).
    let mib = |mb: u64| mb.saturating_mul(1024 * 1024);
    let as_count = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
    if let Some(v) = number(args, "--max-wal-age-secs")? {
        options.max_wal_age_secs = v;
    }
    if let Some(v) = number(args, "--max-wal-bytes")? {
        options.max_wal_bytes = v;
    }
    if let Some(v) = number(args, "--compaction-threads")? {
        options.compaction_threads = as_count(v);
    }
    if let Some(v) = number(args, "--l0-compaction-trigger")? {
        options.l0_compaction_trigger = as_count(v);
    }
    if let Some(v) = number(args, "--l0-slowdown-trigger")? {
        options.l0_slowdown_trigger = as_count(v);
    }
    if let Some(v) = number(args, "--l0-stop-trigger")? {
        options.l0_stop_trigger = as_count(v);
    }
    if let Some(v) = number(args, "--compaction-rate-mb")? {
        options.compaction_rate_bytes = mib(v);
    }
    if let Some(v) = number(args, "--max-manifest-mb")? {
        options.max_manifest_bytes = mib(v);
    }
    if let Some(v) = number(args, "--async-sync-ms")? {
        options.async_sync_ms = v;
    }
    if let Some(v) = number(args, "--max-levels")? {
        options.max_levels = as_count(v);
    }
    if let Some(v) = number(args, "--l1-bytes")? {
        options.l1_bytes = v;
    }
    if let Some(v) = number(args, "--level-multiplier")? {
        options.level_multiplier = v;
    }
    if let Some(v) = number(args, "--twcs-window")? {
        options.twcs_window_secs = v;
    }
    options.validate().map_err(|e| e.to_string())?;
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<DbOptions, String> {
        let args: Vec<String> = line.split_whitespace().map(String::from).collect();
        storage_options(&args, DbOptions::default())
    }

    // Har flag sahi field mein jaaye; bina flags ke default.
    #[test]
    fn every_flag_maps_to_its_option() {
        assert_eq!(parse("--data x"), Ok(DbOptions::default()));
        let o = parse(
            "--max-wal-age-secs 7 --max-wal-bytes 8000 --compaction-threads 3 --l0-compaction-trigger 5 \
             --l0-slowdown-trigger 9 --l0-stop-trigger 11 --compaction-rate-mb 2 --max-manifest-mb 6 \
             --async-sync-ms 25 --max-levels 4 --l1-bytes 9000 --level-multiplier 3 --twcs-window 60",
        );
        assert_eq!(
            o,
            Ok(DbOptions {
                max_wal_age_secs: 7,
                max_wal_bytes: 8000,
                compaction_threads: 3,
                l0_compaction_trigger: 5,
                l0_slowdown_trigger: 9,
                l0_stop_trigger: 11,
                compaction_rate_bytes: 2 * 1024 * 1024,
                max_manifest_bytes: 6 * 1024 * 1024,
                async_sync_ms: 25,
                max_levels: 4,
                l1_bytes: 9000,
                level_multiplier: 3,
                twcs_window_secs: 60,
                ..DbOptions::default()
            })
        );
    }

    // Galat value chupchaap default nahi banti.
    #[test]
    fn bad_values_are_errors() {
        for line in [
            "--max-wal-age-secs",
            "--max-wal-bytes bahut",
            "--compaction-threads 0",
            "--l0-stop-trigger 2",
            "--max-levels 1",
            "--level-multiplier 1",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
    }
}
