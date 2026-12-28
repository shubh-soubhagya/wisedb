//! Schema ke types: table/collection ka ढांचा. `TableSchema::validate` galat schema bante hi pakad leta hai.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::datum::Datum;
use crate::encoding::SortOrder;
use crate::error::{ModelError, Result};
use crate::inverted::{normalize, InvertedIndex};
use crate::json_path::JsonPath;
use crate::Durability;

/// Kis model ki table hai.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataModel {
    /// Rows, primary key se.
    Relational,
    /// Partition key + clustering key + cells.
    WideColumn,
    /// Schemaless JSON documents.
    Document,
}

/// Column ka type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColType {
    /// i64.
    Int,
    /// f64.
    Float,
    /// UTF-8 text.
    Text,
    /// bool.
    Bool,
    /// Raw bytes.
    Bytes,
    /// JSON.
    Json,
    /// `dim` f32 ka vector.
    Vector {
        /// Dimensions.
        dim: u16,
    },
}

impl ColType {
    /// Kya ye type key mein aa sakta hai (order-preserving encode ho sakta hai)?
    pub fn is_keyable(&self) -> bool {
        !matches!(self, ColType::Json | ColType::Vector { .. })
    }

    /// Kya `d` is type ka hai? (`Null` yahan nahi dekha jaata; nullable `check_row` mein.)
    pub fn accepts(&self, d: &Datum) -> bool {
        match (self, d) {
            (ColType::Int, Datum::Int(_))
            | (ColType::Float, Datum::Float(_))
            | (ColType::Text, Datum::Text(_))
            | (ColType::Bool, Datum::Bool(_))
            | (ColType::Bytes, Datum::Bytes(_))
            | (ColType::Json, Datum::Json(_)) => true,
            (ColType::Vector { dim }, Datum::Vector(v)) => v.len() == usize::from(*dim),
            _ => false,
        }
    }
}

/// Ek column.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDef {
    /// Naam (table mein unique).
    pub name: String,
    /// Type.
    pub ty: ColType,
    /// `Null` allowed hai?
    pub nullable: bool,
}

/// Vector similarity ka naap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Metric {
    /// Cosine similarity.
    Cosine,
    /// Euclidean (L2) distance.
    L2,
    /// Dot product.
    Dot,
}

/// Vector index mein vectors RAM mein kis roop mein rahein (Day 62). Storage mein hamesha asli f32.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quantization {
    /// Poore f32.
    #[default]
    None,
    /// Har dimension ek byte.
    Sq8,
    /// Product quantization: har kuch dimensions ka ek byte.
    Pq,
    /// Har dimension ek bit.
    Binary,
}

impl Quantization {
    /// Quantization nahi?
    pub fn is_none(&self) -> bool {
        *self == Self::None
    }

    /// Rerank: `k` nateejon ke liye, `ef` chaudi beam se, itne sabse paas ke candidates asli f32 vectors se dobara
    /// score hote hain. Kam se kam `k * RERANK_FACTOR`.
    ///
    /// - `None`: `k` hi (graph ka distance pehle se asli hai).
    /// - `Sq8`: andaaza itna sahi hai ki `4k` ke aage kuch nahi milta.
    /// - `Pq` / `Binary`: poori beam. Inka andaaza mota hai: `4k` par recall ek jagah atak jaata, chahe `ef` kitna bhi
    ///   badhao. Poori beam rerank karne se `ef` hi (haath se ya auto-tune se) recall ka control rehta hai.
    pub fn candidates(&self, k: usize, ef: usize) -> usize {
        let least = k.saturating_mul(RERANK_FACTOR);
        match self {
            Self::None => k,
            Self::Sq8 => least,
            Self::Pq | Self::Binary => least.max(ef),
        }
    }
}

/// [`Quantization::candidates`] ka kam se kam guna.
pub const RERANK_FACTOR: usize = 4;

/// IVF index ke settings (Day 64). `None` fields = default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IvfSettings {
    /// Kitni lists (`None` = `4 * sqrt(rows)`, training ke waqt).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nlist: Option<usize>,
    /// Search kitni lists dekhe (`None` = [`crate::ivf::DEFAULT_NPROBE`], ya recall target se).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nprobe: Option<usize>,
}

/// ANN index ke settings: HNSW; `ivf` ho to IVF, `disk_ann` ho to DiskANN. `None` fields = default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HnswSettings {
    /// Graph ka `M` (neighbours). DiskANN: har node ke zyada se zyada padosi (`R`).
    pub m: Option<usize>,
    /// Search ka default `ef` (beam ki chaudai).
    pub ef: Option<usize>,
    /// Day 60: recall target, percent (1..=100). Ho to `ef` graph banate waqt khud chuna jaata hai.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall: Option<u8>,
    /// Day 62: graph mein f32 vectors ki jagah compressed codes.
    #[serde(default, skip_serializing_if = "Quantization::is_none")]
    pub quantization: Quantization,
    /// Day 63: `Some(column)` = is column ki har value ke vectors ka alag graph (tenant id jaisa column).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<usize>,
    /// Day 64: `Some` = graph ki jagah IVF index. Tab `m`, `ef`, `quantization` aur `partition` nahi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ivf: Option<IvfSettings>,
    /// Day 65: graph aur vectors SSD par, RAM mein sirf PQ codes. `m` aur `ef` (search ki beam) ke alawa kuch nahi.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disk_ann: bool,
}

/// Vector column ka index-setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VectorColDef {
    /// `columns` mein is column ka index.
    pub col: usize,
    /// Dimensions (column ke `Vector { dim }` se mel khana chahiye).
    pub dim: u16,
    /// Distance metric.
    pub metric: Metric,
    /// Vector key space ka id (catalog table banate waqt bharta hai; naya schema banate waqt 0 rakho).
    #[serde(default)]
    pub index_id: u32,
    /// `Some` = is column par ANN (HNSW, IVF ya DiskANN) index bana hai; `None` = sirf exact (brute-force) search.
    #[serde(default)]
    pub hnsw: Option<HnswSettings>,
}

impl VectorColDef {
    /// ANN index ka partition column (`columns` mein jagah).
    pub fn partition(&self) -> Option<usize> {
        self.hnsw.and_then(|h| h.partition)
    }

    /// IVF index ho to uski settings.
    pub fn ivf(&self) -> Option<IvfSettings> {
        self.hnsw.and_then(|h| h.ivf)
    }

    /// DiskANN index?
    pub fn is_disk_ann(&self) -> bool {
        self.hnsw.is_some_and(|h| h.disk_ann)
    }
}

/// Relational table par secondary index (value -> primary key).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDef {
    /// Index ka naam (table mein unique).
    pub name: String,
    /// `columns` mein pehle (leading) indexed column ka index.
    pub col: usize,
    /// Key space ka id (catalog counter se).
    pub id: u32,
    /// Composite index ke baaki columns, order mein (khaali = single column).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<usize>,
    /// Har index column descending hai? (`col`, phir `more`; khaali / chhota = baaki ascending)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desc: Vec<bool>,
    /// Unique index: ek hi value (saare columns non-null) do rows mein nahi ho sakti.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique: bool,
}

impl IndexDef {
    /// Index ke saare columns (`columns` ke indices), key ke order mein.
    pub fn columns(&self) -> Vec<usize> {
        // leading column pehle, phir baaki
        std::iter::once(self.col)
            .chain(self.more.iter().copied())
            .collect()
    }

    /// Index ke `i`-ve column ki disha.
    pub fn order(&self, i: usize) -> SortOrder {
        // list chhoti ho to ascending maano (purane schemas mein list hoti hi nahi)
        if self.desc.get(i).copied().unwrap_or(false) {
            SortOrder::Desc
        } else {
            SortOrder::Asc
        }
    }
}

/// Table ke write-write conflicts ka niyam.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictMode {
    /// Snapshot Isolation: ek row ko do transactions badlein to doosra `Conflict` paata hai.
    #[default]
    Strict,
    /// Aakhri commit jeetta hai, write-write conflict check hota hi nahi (jaise "last_seen", cache).
    LastWriterWins,
}

impl ConflictMode {
    // Default ho to stored schema mein field likhte hi nahi (purana format hi rahe).
    fn is_strict(&self) -> bool {
        *self == ConflictMode::Strict
    }
}

/// Table / collection ka poora schema.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSchema {
    /// Catalog ne diya id (naya banate waqt 0 rakho).
    pub id: u32,
    /// Naam.
    pub name: String,
    /// Model.
    pub model: DataModel,
    /// Columns (Document mein khaali: schemaless).
    pub columns: Vec<ColumnDef>,
    /// Relational: primary key columns (`columns` ke indices).
    pub primary_key: Vec<usize>,
    /// Wide-column: partition key columns.
    pub partition_key: Vec<usize>,
    /// Wide-column: clustering key columns.
    pub clustering_key: Vec<usize>,
    /// Vector columns.
    pub vector_cols: Vec<VectorColDef>,
    /// Secondary indexes (sirf relational). Purane stored schemas mein nahi hote: default khaali.
    #[serde(default)]
    pub indexes: Vec<IndexDef>,
    /// JSON par inverted indexes (Day 55): document collection, ya relational JSON column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inverted: Vec<InvertedIndex>,
    /// Wide-column: har clustering column descending hai? (khaali / chhota = baaki ascending)
    #[serde(default)]
    pub clustering_desc: Vec<bool>,
    /// Table ka durability level (Day 40). `None` = kuch nahi bataya (purane schemas): client ka level, na ho to default
    /// `Strict`. `Some(Strict)` ko koi session `Async` nahi bana sakta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub durability: Option<Durability>,
    /// Conflict ka niyam (Day 41). Purane stored schemas mein nahi: `Strict`.
    #[serde(default, skip_serializing_if = "ConflictMode::is_strict")]
    pub conflict_mode: ConflictMode,
    /// Table ka default TTL (Day 51), seconds: jis insert ne apna TTL na diya wo itni der baad expire. `None` =
    /// kabhi nahi (purane schemas).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ttl_secs: Option<u64>,
}

/// IVF ki lists ki upari seema (isse aage centroids dhoondhna hi list scan se mehnga).
const MAX_NLIST: usize = 1 << 20;
/// DiskANN ke padosi: isse zyada par node ke links hi kai sectors le lete.
const MAX_DEGREE: usize = 512;

fn invalid(msg: impl Into<String>) -> ModelError {
    ModelError::InvalidSchema(msg.into())
}

impl TableSchema {
    // Key columns ki list: in range, unique, keyable, non-nullable. `used` mein sab key columns ginte hain.
    fn check_key_cols(&self, cols: &[usize], what: &str, used: &mut HashSet<usize>) -> Result<()> {
        for &i in cols {
            let col = self
                .columns
                .get(i)
                .ok_or_else(|| invalid(format!("{what}: column index {i} range ke bahar")))?;
            if !used.insert(i) {
                return Err(invalid(format!(
                    "{what}: column `{}` do baar key mein",
                    col.name
                )));
            }
            if !col.ty.is_keyable() {
                return Err(invalid(format!(
                    "{what}: `{}` ka type key nahi ban sakta",
                    col.name
                )));
            }
            if col.nullable {
                return Err(invalid(format!(
                    "{what}: key column `{}` nullable nahi ho sakta",
                    col.name
                )));
            }
        }
        Ok(())
    }

    // Inverted index: sahi model / column / path, aur ek hi (column, path) do baar nahi.
    fn check_inverted(&self) -> Result<()> {
        let mut seen = HashSet::new();
        for ix in &self.inverted {
            match (self.model, ix.col) {
                (DataModel::Document, None) => {}
                (DataModel::Relational, Some(c))
                    if self.columns.get(c).is_some_and(|c| c.ty == ColType::Json) => {}
                _ => {
                    return Err(invalid(
                        "inverted index sirf document collection ya relational JSON column par",
                    ))
                }
            }
            let path = ix.path.as_ref().map(|p| normalize(&p.segs));
            if path
                .as_ref()
                .is_some_and(|p| p.is_empty() || p.len() > JsonPath::MAX_SEGMENTS)
            {
                return Err(invalid("inverted index ka path khaali ya bahut lamba"));
            }
            if !seen.insert((ix.col, path)) {
                return Err(invalid("is column / path par inverted index pehle se hai"));
            }
        }
        Ok(())
    }

    /// Schema ke niyam check karta hai (naam, columns, key columns, vector columns).
    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() || self.name.len() > 255 {
            return Err(invalid("naam 1..=255 bytes ka hona chahiye"));
        }
        if self.columns.len() > 1024 {
            return Err(invalid("1024 se zyada columns"));
        }
        let mut names = HashSet::new();
        for c in &self.columns {
            if c.name.is_empty() {
                return Err(invalid("column ka naam khaali"));
            }
            if !names.insert(c.name.as_str()) {
                return Err(invalid(format!("column `{}` do baar", c.name)));
            }
            if let ColType::Vector { dim: 0 } = c.ty {
                return Err(invalid(format!("vector column `{}` ka dim 0", c.name)));
            }
        }
        let mut used = HashSet::new();
        match self.model {
            DataModel::Relational => {
                if self.columns.is_empty() || self.primary_key.is_empty() {
                    return Err(invalid(
                        "relational table ko columns aur primary key chahiye",
                    ));
                }
                if !self.partition_key.is_empty() || !self.clustering_key.is_empty() {
                    return Err(invalid(
                        "relational table mein partition/clustering key nahi",
                    ));
                }
                self.check_key_cols(&self.primary_key, "primary_key", &mut used)?;
            }
            DataModel::WideColumn => {
                if self.columns.is_empty() || self.partition_key.is_empty() {
                    return Err(invalid(
                        "wide-column table ko columns aur partition key chahiye",
                    ));
                }
                if !self.primary_key.is_empty() {
                    return Err(invalid("wide-column table mein primary_key nahi"));
                }
                self.check_key_cols(&self.partition_key, "partition_key", &mut used)?;
                self.check_key_cols(&self.clustering_key, "clustering_key", &mut used)?;
            }
            DataModel::Document => {
                if !self.columns.is_empty()
                    || !self.primary_key.is_empty()
                    || !self.partition_key.is_empty()
                    || !self.clustering_key.is_empty()
                {
                    return Err(invalid(
                        "document collection schemaless hai: columns/keys nahi",
                    ));
                }
            }
        }
        // LWW mein do writers ek row badlein to purani index entry dono hatate aur dono apni jodte: ek baasi bach jaati.
        if self.conflict_mode == ConflictMode::LastWriterWins
            && (!self.indexes.is_empty() || !self.inverted.is_empty())
        {
            return Err(invalid(
                "last-writer-wins table par secondary index mana hai",
            ));
        }
        if !self.indexes.is_empty() && self.model != DataModel::Relational {
            return Err(invalid("secondary index sirf relational table par"));
        }
        let mut index_names = HashSet::new();
        for ix in &self.indexes {
            // composite index mein ek column do baar nahi aa sakta
            let mut in_index = HashSet::new();
            for i in ix.columns() {
                let col = self.columns.get(i).ok_or_else(|| {
                    invalid(format!("index `{}`: column range ke bahar", ix.name))
                })?;
                if !col.ty.is_keyable() {
                    return Err(invalid(format!(
                        "index `{}`: `{}` ka type key nahi ban sakta",
                        ix.name, col.name
                    )));
                }
                if !in_index.insert(i) {
                    return Err(invalid(format!(
                        "index `{}`: column `{}` do baar",
                        ix.name, col.name
                    )));
                }
            }
            // direction list columns se lambi = galat schema
            if ix.desc.len() > ix.columns().len() {
                return Err(invalid(format!("index `{}`: desc list lambi", ix.name)));
            }
            if !index_names.insert(ix.name.as_str()) {
                return Err(invalid(format!("index `{}` do baar", ix.name)));
            }
        }
        self.check_inverted()?;
        if self.clustering_desc.len() > self.clustering_key.len() {
            return Err(invalid("clustering_desc clustering_key se lamba"));
        }
        if !self.vector_cols.is_empty() && self.model != DataModel::Relational {
            return Err(invalid("vector columns sirf relational table par"));
        }
        let mut seen = HashSet::new();
        for v in &self.vector_cols {
            let col = self
                .columns
                .get(v.col)
                .ok_or_else(|| invalid(format!("vector column index {} range ke bahar", v.col)))?;
            if col.ty != (ColType::Vector { dim: v.dim }) {
                return Err(invalid(format!(
                    "`{}` ka type VectorColDef ke dim se mel nahi khaata",
                    col.name
                )));
            }
            if !seen.insert(v.col) {
                return Err(invalid(format!("`{}` do baar vector_cols mein", col.name)));
            }
            if let Some(h) = v.hnsw.filter(|h| h.disk_ann) {
                if h.ivf.is_some() || h.partition.is_some() || !h.quantization.is_none() {
                    return Err(invalid(
                        "disk_ann index par ivf / partition column / quantization nahi",
                    ));
                }
                if h.recall.is_some() {
                    return Err(invalid("disk_ann index par recall target nahi, ef do"));
                }
                if h.m.is_some_and(|m| !(2..=MAX_DEGREE).contains(&m)) || h.ef == Some(0) {
                    return Err(invalid(format!(
                        "disk_ann: m 2..={MAX_DEGREE} aur ef kam se kam 1"
                    )));
                }
            }
            if let (Some(h), Some(ivf)) = (v.hnsw, v.ivf()) {
                if h.partition.is_some() {
                    return Err(invalid(
                        "partition column sirf hnsw index par, ivf par nahi",
                    ));
                }
                if h.m.is_some() || h.ef.is_some() || !h.quantization.is_none() {
                    return Err(invalid("ivf index par m / ef / quantization nahi"));
                }
                if ivf.nlist == Some(0) || ivf.nprobe == Some(0) {
                    return Err(invalid("nlist aur nprobe kam se kam 1"));
                }
                if ivf.nlist.is_some_and(|n| n > MAX_NLIST) {
                    return Err(invalid(format!("nlist zyada se zyada {MAX_NLIST}")));
                }
                if h.recall.is_some() && ivf.nprobe.is_some() {
                    return Err(invalid("recall target aur nprobe ek saath nahi"));
                }
            }
            if let Some(p) = v.partition() {
                let part = self
                    .columns
                    .get(p)
                    .ok_or_else(|| invalid(format!("partition column {p} range ke bahar")))?;
                if !part.ty.is_keyable() {
                    return Err(invalid(format!(
                        "`{}` ka type partition column nahi ban sakta",
                        part.name
                    )));
                }
                // `ef` ka auto-tune poore graph ki recall naapta hai, groups ki nahi.
                if v.hnsw.is_some_and(|h| h.recall.is_some()) {
                    return Err(invalid("partition column ke saath recall target nahi"));
                }
            }
        }
        Ok(())
    }

    /// Row (`columns` ke order mein) schema se mel khati hai? Ginti, type, nullability.
    pub fn check_row(&self, row: &[Datum]) -> Result<()> {
        if row.len() != self.columns.len() {
            return Err(ModelError::TypeMismatch(format!(
                "{} columns chahiye, {} mile",
                self.columns.len(),
                row.len()
            )));
        }
        for (col, d) in self.columns.iter().zip(row) {
            match d {
                Datum::Null if col.nullable => {}
                Datum::Null => {
                    return Err(ModelError::TypeMismatch(format!(
                        "`{}` null nahi ho sakta",
                        col.name
                    )))
                }
                Datum::Vector(v) if col.ty.accepts(d) && !crate::vector::is_finite(v) => {
                    return Err(ModelError::TypeMismatch(format!(
                        "`{}`: NaN/infinity vector mein mana",
                        col.name
                    )))
                }
                d if col.ty.accepts(d) => {}
                d => {
                    return Err(ModelError::TypeMismatch(format!(
                        "`{}`: {:?} chahiye, {} mila",
                        col.name,
                        col.ty,
                        d.type_name()
                    )))
                }
            }
        }
        Ok(())
    }
}
