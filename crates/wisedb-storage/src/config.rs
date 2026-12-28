//! Config: `DbOptions` ko TOML se load karna aur check karna.
//!
//! Saari keys optional hain (na likhi ho to default). **Anjaani key error hai**: `memtable_size_limt` jaisi typo
//! chupchaap ignore hone se behtar hai ki turant pakdi jaaye. Values `validate` se check hoti hain.
//!
//! ```toml
//! memtable_size_limit = 4194304
//! max_immutables = 2
//! block_cache_bytes = 33554432
//! l0_compaction_trigger = 4
//! target_file_size = 8388608
//! max_wal_age_secs = 300           # 0 = band
//! max_wal_bytes = 67108864         # 0 = band
//! compaction_threads = 1
//! l0_slowdown_trigger = 12
//! l0_stop_trigger = 20
//! l0_slowdown_micros = 1000
//! compaction_rate_bytes = 0        # bytes/sec, 0 = koi limit nahi
//! max_manifest_bytes = 4194304     # 0 = rewrite band
//! async_sync_ms = 10               # Async writes kitni der mein fsync hon
//! async_max_late_ms = 100          # fsync itna late ho to Async writers rukein (0 = kabhi nahi)
//! commit_delay_us = 200            # Strict group commit leader fsync se pehle itna ruke (0 = band)
//! commit_siblings = 4              # ... sirf jab itne records fsync ke baaki hon
//! max_levels = 7                   # L0..L6
//! l1_bytes = 67108864              # L1 ka lakshya size
//! level_multiplier = 10            # har agla level itne guna
//! twcs_window_secs = 86400         # time-window family ka default window
//! tombstone_ratio_percent = 20     # itne % se zyada tombstone / expired wali file compact ho (0 = band)
//! tombstone_min_age_secs = 600     # ... par sirf itni purani file
//! sync_mode = "every_write"        # ya "os_decides", ya { every_n = 1000 }
//!
//! [sstable]
//! block_size = 4096
//! bloom_bits_per_key = 10
//! ```

use std::path::Path;

use crate::db::DbOptions;
use crate::error::{Result, StorageError};

fn invalid(msg: impl Into<String>) -> StorageError {
    StorageError::InvalidConfig(msg.into())
}

impl DbOptions {
    /// TOML text se options. Na likhi keys default par; anjaani key ya galat value par `InvalidConfig`.
    pub fn from_toml_str(text: &str) -> Result<Self> {
        let options: DbOptions = toml::from_str(text).map_err(|e| invalid(e.to_string()))?;
        options.validate()?;
        Ok(options)
    }

    /// TOML file se options (dekho [`DbOptions::from_toml_str`]).
    pub fn from_toml_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .map_err(|e| invalid(format!("{} padh nahi paaye: {e}", path.display())))?;
        Self::from_toml_str(&text)
    }

    /// Values ki seema check karta hai. `Db::open_with_options` bhi isse chalata hai.
    pub fn validate(&self) -> Result<()> {
        if self.memtable_size_limit == 0 {
            return Err(invalid("memtable_size_limit 0 nahi ho sakta"));
        }
        if self.max_immutables == 0 {
            return Err(invalid("max_immutables kam se kam 1 hona chahiye"));
        }
        if self.l0_compaction_trigger == 0 {
            return Err(invalid("l0_compaction_trigger kam se kam 1 hona chahiye"));
        }
        if self.target_file_size == 0 {
            return Err(invalid("target_file_size 0 nahi ho sakta"));
        }
        // Thread na ho to compaction kabhi na chale aur writes stop trigger par hamesha ke liye atak jaayein.
        if !(1..=64).contains(&self.compaction_threads) {
            return Err(invalid("compaction_threads 1 se 64 ke beech hona chahiye"));
        }
        if self.l0_slowdown_trigger == 0 {
            return Err(invalid("l0_slowdown_trigger kam se kam 1 hona chahiye"));
        }
        if self.l0_stop_trigger < self.l0_slowdown_trigger {
            return Err(invalid(
                "l0_stop_trigger l0_slowdown_trigger se chhota nahi ho sakta",
            ));
        }
        // L0 ke neeche kam se kam L1 chahiye.
        if !(2..=16).contains(&self.max_levels) {
            return Err(invalid("max_levels 2 se 16 ke beech hona chahiye"));
        }
        if self.twcs_window_secs == 0 {
            return Err(invalid("twcs_window_secs 0 nahi ho sakta"));
        }
        if self.tombstone_ratio_percent > 100 {
            return Err(invalid(
                "tombstone_ratio_percent 100 se zyada nahi ho sakta",
            ));
        }
        if self.l1_bytes == 0 {
            return Err(invalid("l1_bytes 0 nahi ho sakta"));
        }
        // 1 par levels badhti hi nahi.
        if !(2..=1000).contains(&self.level_multiplier) {
            return Err(invalid("level_multiplier 2 se 1000 ke beech hona chahiye"));
        }
        // 0 = syncer bina ruke ghoomta; ek ghante se bada = "Async" ka matlab hi nahi bachta.
        if !(1..=3_600_000).contains(&self.async_sync_ms) {
            return Err(invalid("async_sync_ms 1 se 3600000 ke beech hona chahiye"));
        }
        // 0 = backpressure band. Ek ghante se badi seema ka koi matlab nahi.
        if self.async_max_late_ms > 3_600_000 {
            return Err(invalid("async_max_late_ms 3600000 se bada nahi ho sakta"));
        }
        // Ek second se lamba commit delay = har Strict commit atka hua. 0 siblings ka koi matlab nahi.
        if self.commit_delay_us > 1_000_000 {
            return Err(invalid("commit_delay_us 1000000 se bada nahi ho sakta"));
        }
        if self.commit_siblings == 0 {
            return Err(invalid("commit_siblings kam se kam 1 hona chahiye"));
        }
        // Bahut chhota block har entry ko apna block bana deta hai; bahut bada ek lookup mein MBs padhwata hai.
        if !(64..=16 * 1024 * 1024).contains(&self.sstable.block_size) {
            return Err(invalid(
                "sstable.block_size 64 bytes se 16 MiB ke beech hona chahiye",
            ));
        }
        if self.sstable.bloom_bits_per_key > 64 {
            return Err(invalid(
                "sstable.bloom_bits_per_key 64 se zyada nahi ho sakta",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wal::SyncMode;

    // Khaali config = default.
    #[test]
    fn empty_toml_gives_defaults() {
        assert_eq!(DbOptions::from_toml_str("").unwrap(), DbOptions::default());
    }

    // Saari keys override.
    #[test]
    fn every_key_can_be_set() {
        let options = DbOptions::from_toml_str(
            r#"
            memtable_size_limit = 1000000
            max_immutables = 3
            block_cache_bytes = 0
            l0_compaction_trigger = 6
            target_file_size = 2000000
            max_wal_age_secs = 7
            max_wal_bytes = 123456
            compaction_threads = 2
            l0_slowdown_trigger = 30
            l0_stop_trigger = 40
            l0_slowdown_micros = 50
            compaction_rate_bytes = 9000
            max_manifest_bytes = 4000
            sync_mode = { every_n = 500 }
            max_levels = 5
            commit_delay_us = 200
            commit_siblings = 8
            l1_bytes = 7000000
            level_multiplier = 8
            twcs_window_secs = 3600
            tombstone_ratio_percent = 35
            tombstone_min_age_secs = 90

            [sstable]
            block_size = 8192
            bloom_bits_per_key = 12
            "#,
        )
        .unwrap();
        assert_eq!(options.memtable_size_limit, 1_000_000);
        assert_eq!(options.max_immutables, 3);
        assert_eq!((options.commit_delay_us, options.commit_siblings), (200, 8));
        assert_eq!(options.block_cache_bytes, 0);
        assert_eq!(options.l0_compaction_trigger, 6);
        assert_eq!(options.target_file_size, 2_000_000);
        assert_eq!(
            (options.max_wal_age_secs, options.max_wal_bytes),
            (7, 123_456)
        );
        assert_eq!(options.compaction_threads, 2);
        assert_eq!(
            (
                options.l0_slowdown_trigger,
                options.l0_stop_trigger,
                options.l0_slowdown_micros
            ),
            (30, 40, 50)
        );
        assert_eq!(
            (options.compaction_rate_bytes, options.max_manifest_bytes),
            (9000, 4000)
        );
        assert_eq!(options.sync_mode, SyncMode::EveryN(500));
        assert_eq!(
            (
                options.max_levels,
                options.l1_bytes,
                options.level_multiplier
            ),
            (5, 7_000_000, 8)
        );
        assert_eq!(options.twcs_window_secs, 3600);
        assert_eq!(
            (
                options.tombstone_ratio_percent,
                options.tombstone_min_age_secs
            ),
            (35, 90)
        );
        assert_eq!(options.sstable.block_size, 8192);
        assert_eq!(options.sstable.bloom_bits_per_key, 12);
    }

    // Sirf kuch keys: baaki default.
    #[test]
    fn partial_config_keeps_other_defaults() {
        let options =
            DbOptions::from_toml_str("sync_mode = \"os_decides\"\n[sstable]\nblock_size = 1024")
                .unwrap();
        assert_eq!(options.sync_mode, SyncMode::OsDecides);
        assert_eq!(options.sstable.block_size, 1024);
        assert_eq!(
            options.sstable.bloom_bits_per_key,
            DbOptions::default().sstable.bloom_bits_per_key
        );
        assert_eq!(
            options.memtable_size_limit,
            DbOptions::default().memtable_size_limit
        );
        assert_eq!(
            DbOptions::from_toml_str("sync_mode = \"every_write\"")
                .unwrap()
                .sync_mode,
            SyncMode::EveryWrite
        );
    }

    // Typo / anjaani key, galat type, galat sync_mode: sab InvalidConfig.
    #[test]
    fn bad_input_is_rejected() {
        for text in [
            "memtable_size_limt = 5",
            "[sstable]\nblock_sizee = 4096",
            "memtable_size_limit = \"bada\"",
            "memtable_size_limit = -1",
            "sync_mode = \"kabhi_kabhi\"",
            "sync_mode = { every_n = \"x\" }",
            "this is not toml",
        ] {
            assert!(
                matches!(
                    DbOptions::from_toml_str(text),
                    Err(StorageError::InvalidConfig(_))
                ),
                "{text:?}"
            );
        }
    }

    // Seema se bahar values.
    #[test]
    fn out_of_range_values_are_rejected() {
        for text in [
            "memtable_size_limit = 0",
            "max_immutables = 0",
            "l0_compaction_trigger = 0",
            "target_file_size = 0",
            "compaction_threads = 0",
            "compaction_threads = 65",
            "l0_slowdown_trigger = 0",
            "l0_stop_trigger = 5",
            "max_levels = 1",
            "max_levels = 17",
            "commit_delay_us = 1000001",
            "commit_siblings = 0",
            "l1_bytes = 0",
            "level_multiplier = 1",
            "twcs_window_secs = 0",
            "tombstone_ratio_percent = 101",
            "[sstable]\nblock_size = 8",
            "[sstable]\nblock_size = 1073741824",
            "[sstable]\nbloom_bits_per_key = 65",
        ] {
            assert!(
                matches!(
                    DbOptions::from_toml_str(text),
                    Err(StorageError::InvalidConfig(_))
                ),
                "{text:?}"
            );
        }
        // bloom 0 = band: theek.
        assert!(DbOptions::from_toml_str("[sstable]\nbloom_bits_per_key = 0").is_ok());
    }

    // File se load, aur file na ho to saaf error.
    #[test]
    fn loads_from_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wisedb.toml");
        std::fs::write(&path, "l0_compaction_trigger = 9").unwrap();
        assert_eq!(
            DbOptions::from_toml_file(&path)
                .unwrap()
                .l0_compaction_trigger,
            9
        );
        assert!(matches!(
            DbOptions::from_toml_file(dir.path().join("nahi.toml")),
            Err(StorageError::InvalidConfig(_))
        ));
    }
}
