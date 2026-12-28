//! WiseDB data models: ek hi engine ke upar relational, wide-column aur document data.
//!
//! Day 15: order-preserving **key encoding** ([`encoding`]), saare models ka **key scheme** ([`keys`]), **schema**
//! types ([`schema`]) aur transaction ke andar **catalog** ([`catalog`]). Row/cell/document operations Day 16 mein.

pub mod ann;
mod ann_file;
mod ann_search;
pub mod auto_index;
pub mod catalog;
mod checkpoint;
pub mod datum;
pub mod encoding;
mod engine;
pub mod error;
mod family;
pub mod hnsw;
mod hnsw_store;
pub mod hybrid;
mod indexer;
pub mod inverted;
pub mod ivf;
pub mod json_path;
pub mod keys;
pub mod merge;
pub mod quant;
pub mod range;
mod rowlock;
pub mod schema;
pub mod simd;
pub mod stats;
pub mod store;
pub mod vamana;
pub mod vector;

pub use ann::{ConflictRow, ModelCommitHandle, ModelDb, ModelTxn};
pub use auto_index::{ann_name, auto_ann_settings};
pub use catalog::Catalog;
pub use checkpoint::meta_storage_key;
pub use datum::Datum;
pub use encoding::{
    decode_datum, decode_key, encode_datum, encode_key, encode_key_datum, SortOrder,
};
pub use error::{ModelError, Result};
pub use family::TableFamilySpec;
pub use hnsw::{FlatIndex, Hnsw, HnswOptions, HnswParams, Reorder, SearchStats};
pub use hybrid::{
    prefilter_threshold, prefilter_threshold_ivf, CheckedOptions, Filter, FilterEstimate,
    HybridHit, HybridOptions, HybridResult, HybridStrategy, LIST_KEY_US, SCAN_ROW_US,
};
pub use indexer::{AnnStats, DEFAULT_MAX_DELTA};
pub use inverted::{InvertedIndex, Probe};
pub use ivf::{default_nlist, Ivf, IvfMetrics, IvfParams, DEFAULT_NPROBE};
pub use json_path::{JsonPath, PathSeg, MAX_JSON_DEPTH};
pub use merge::{MergeKind, RowMerge};
pub use range::{Bound, KeyRange};
pub use rowlock::row_lock_key;
pub use schema::{
    ColType, ColumnDef, ConflictMode, DataModel, HnswSettings, IndexDef, IvfSettings, Metric,
    Quantization, TableSchema, VectorColDef,
};
pub use stats::{stat_value, ColumnStats, TableStats, TermStats};
pub use store::{Keyed, ModelStore, Spare, VectorHit, WideRow};
pub use vamana::{
    prefilter_threshold_disk, DiskAnnMetrics, DiskBuilder, DiskIndex, DiskOptions, DiskSearch,
    DiskStats, DiskTarget, Vamana, VamanaParams, DEFAULT_SEARCH_LIST,
};
/// Commit / table ka durability level (Day 40).
pub use wisedb_storage::Durability;
/// Table ki compaction strategy aur column family ke numbers (Day 49-50).
pub use wisedb_storage::{CompactionStrategy, FamilyStats};
