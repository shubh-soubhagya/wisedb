# 0011: Config aur metrics

1. **`DbOptions` par seedha serde.** Alag config struct nahi: ek hi jagah fields, ek hi default. `Copy` bana raha.
2. **`deny_unknown_fields`.** Typo turant pakdi jaaye. Kimat: naya field jodne par purani config file kaam karti rahegi (default), par purane binary par nayi file reject hogi. Theek hai.
3. **Validation `open_with_options` mein bhi**, sirf TOML loader mein nahi.
4. **`StorageError::InvalidConfig`** naya variant (public enum mein variant jodna).
5. **Metrics khud ke atomics, koi metrics crate nahi.** Dependency kam; baad mein exporter (Prometheus) upar se lag sakta hai.
6. **Bloom counters sirf `Db` ke tables par** (`with_metrics`), bina `Db` ke khole SsTable par nahi.
7. **Logs library mein sirf `tracing` events**, subscriber nahi (library ko global state set nahi karni chahiye). `tracing-subscriber` sirf dev-dependency (logging test ke liye).
8. **Hot path par asar:** `get` mein 2 `Relaxed` atomics; bench se regression nahi dikhi.

## Seemayein
- Counters process-lifetime ke hain, restart par 0.
- Latency histograms nahi.
