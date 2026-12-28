//! `Op`: database **kya** kar sakta hai (logical operations). Isme koi keyword nahi hai: `Fetch`, `Remove`, `Nearest`
//! sirf Rust ke andar ke naam hain. User kaise likhta hai, wo language file tay karti hai.

use wisedb_model::{
    ColumnDef, CompactionStrategy, ConflictMode, DataModel, Datum, Durability, JsonPath, MergeKind,
    Quantization,
};

/// Table ki keys. Relational mein `primary`; wide-column mein `partition` + `clustering`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KeySpec {
    /// Primary key columns.
    pub primary: Vec<String>,
    /// Partition key columns.
    pub partition: Vec<String>,
    /// Clustering key columns.
    pub clustering: Vec<String>,
}

/// ORDER BY ya index column: naam aur disha.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OrderKey {
    /// Column ka naam.
    pub col: String,
    /// Bada pehle?
    pub desc: bool,
}

/// Index ki kism.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum IndexKind {
    /// Secondary index (barabari se dhoondhne ke liye).
    Secondary,
    /// Composite / descending / unique secondary index. Pehla column `Op::CreateIndex.col` hai.
    /// (Single ascending non-unique index `Secondary` hi rehta hai.)
    Ordered {
        /// Pehla column descending?
        first_desc: bool,
        /// Baaki columns, order mein.
        more: Vec<OrderKey>,
        /// Unique index?
        unique: bool,
    },
    /// Vector (HNSW) index.
    Hnsw {
        /// Har node ke neighbours (`None` = default).
        m: Option<usize>,
        /// Search beam (`None` = default).
        ef: Option<usize>,
        /// Day 60: recall target percent (`None` = auto-tune band). Purane Raft entries mein field nahi = `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recall: Option<usize>,
        /// Day 62: vectors ka compressed roop (nahi diya = f32). Purane Raft entries mein field nahi.
        #[serde(default, skip_serializing_if = "Quantization::is_none")]
        quantization: Quantization,
        /// Day 63: is column ki har value ke vectors ka alag graph. Purane Raft entries mein field nahi = `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partition: Option<String>,
    },
    // Day 55 (aakhir mein: purane Raft log entries ka encoding na badle).
    /// JSON ke andar ki values par inverted index. `Op::CreateIndex.col` khaali rehta hai.
    Inverted {
        /// Relational: `column[.andar ka path]`. Document: field path; `None` = saare paths.
        path: Option<JsonPath>,
    },
    // Day 64 (aakhir mein, wahi wajah).
    /// Vector (IVF) index.
    Ivf {
        /// Kitni lists (`None` = rows ki ginti se).
        nlist: Option<usize>,
        /// Search kitni lists dekhe (`None` = default, ya recall target se).
        nprobe: Option<usize>,
        /// Recall target percent (`None` = auto-tune band).
        recall: Option<usize>,
    },
    // Day 65 (aakhir mein, wahi wajah).
    /// Vector (DiskANN) index: graph aur vectors SSD par.
    DiskAnn {
        /// Har node ke padosi (`None` = default).
        m: Option<usize>,
        /// Search ki beam (`None` = default).
        ef: Option<usize>,
    },
}

/// Kaun se columns laane hain.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Projection {
    /// Saare columns.
    All,
    /// Ye columns, is order mein.
    Columns(Vec<String>),
    /// Day 54: kam se kam ek nested path (`address.city`, `tags[0]`). Sirf top-level naam hon to `Columns` hi rehta hai.
    Paths(Vec<PathColumn>),
}

/// Projection ka ek nested column.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PathColumn {
    /// Result column ka naam: poora path, language ke separator ke saath.
    pub name: String,
    /// Path.
    pub path: JsonPath,
}

/// Day 54 partial update ka ek assignment.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PathAssign {
    /// Kya badalna hai (column, ya JSON ke andar ki jagah).
    pub path: JsonPath,
    /// `None` = seedha set; warna merge operator (add / max / min / set-append).
    pub merge: Option<MergeKind>,
    /// Nayi value / operand.
    pub value: Datum,
}

/// Tulna ka operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CmpOp {
    /// Barabar.
    Eq,
    /// Chhota.
    Lt,
    /// Bada.
    Gt,
    /// Chhota ya barabar.
    Le,
    /// Bada ya barabar.
    Ge,
}

/// Filter expression.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Expr {
    /// `column <op> value`.
    Cmp {
        /// Column ka naam.
        col: String,
        /// Operator.
        op: CmpOp,
        /// Value.
        value: Datum,
    },
    /// Dono sach.
    And(Box<Expr>, Box<Expr>),
    /// Koi ek sach.
    Or(Box<Expr>, Box<Expr>),
    /// Ulta.
    Not(Box<Expr>),
    // Day 54 (aakhir mein: purane Raft log entries ka encoding na badle).
    /// Nested path ki tulna. Path na ho ya type alag ho to match nahi (error nahi).
    PathCmp {
        /// Path (kam se kam do segment).
        path: JsonPath,
        /// Operator.
        op: CmpOp,
        /// Value.
        value: Datum,
    },
    /// Path par array hai aur usme ye scalar value hai.
    Contains {
        /// Path.
        path: JsonPath,
        /// Value.
        value: Datum,
    },
    /// Path maujood hai (JSON `null` bhi maujood hai).
    Exists {
        /// Path.
        path: JsonPath,
    },
}

/// Read ki consistency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Consistency {
    /// Leader / majority se (sabse taaza).
    Strong,
    /// Local replica se (thoda purana ho sakta hai).
    Eventual,
}

/// Day 57: aggregate function (language mein iska word `[functions]` se aata hai).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AggFn {
    /// Ginti: `*` = saari rows, path = sirf non-null values.
    Count,
    /// Jod (numbers).
    Sum,
    /// Ausat (hamesha float).
    Avg,
    /// Sabse chhota.
    Min,
    /// Sabse bada.
    Max,
}

/// Aggregate query ka ek term: seedha path, ya function.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AggExpr {
    /// Column / nested path.
    Path(JsonPath),
    /// `fn(path)`; `path` = `None` matlab `fn(*)` (sirf count).
    Call {
        /// Function.
        func: AggFn,
        /// Argument.
        path: Option<JsonPath>,
    },
}

/// Term aur uska naam (result column / having mein reference).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AggItem {
    /// Alias, ya term jaisa likha gaya.
    pub name: String,
    /// Term.
    pub expr: AggExpr,
}

/// `order by` ki ek key.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AggOrder {
    /// Kis par sort (path, alias ya function).
    pub item: AggItem,
    /// Bada pehle?
    pub desc: bool,
}

/// Day 57: group / aggregate / having / offset wali read. Saada fetch `Op::Fetch` hi rehta hai.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AggQuery {
    /// Table / collection.
    pub table: String,
    /// Projection; khaali = saare columns (`*`).
    pub items: Vec<AggItem>,
    /// Row filter (grouping se pehle).
    pub filter: Option<Expr>,
    /// Group keys.
    pub group: Vec<PathColumn>,
    /// Group filter; isme column = `items` / `group` / `having_calls` ka naam.
    pub having: Option<Expr>,
    /// `having` ke andar likhe aggregate calls.
    pub having_calls: Vec<AggItem>,
    /// Sort keys.
    pub order: Vec<AggOrder>,
    /// Max rows.
    pub limit: Option<usize>,
    /// Shuru ki itni rows chhodo.
    pub offset: usize,
}

/// Cluster transaction ke ek read ki pehchaan (decision 0057): kaunsi storage keys padhi gayi aur tab unka content kya
/// tha. Language se nahi banta: sirf leader banata hai, aur Raft log mein writes se pehle jaata hai.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ReadCheck {
    /// Padhi hui key, ya range ki pehli key.
    pub start: Vec<u8>,
    /// `None` = sirf `start` key; `Some` = `[start, end)` range.
    pub end: Option<Vec<u8>>,
    /// Padhne ke waqt ke (key, value) jodon ka 128-bit hash.
    pub digest: [u8; 16],
}

/// Database ki fixed capabilities.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Op {
    /// Nayi table / collection.
    CreateTable {
        /// Table ka default TTL seconds mein (Day 51); `None` = data expire nahi hota. `default`: purane Raft log.
        #[serde(default)]
        default_ttl: Option<u64>,
        /// Naam.
        name: String,
        /// Model.
        model: DataModel,
        /// Columns.
        cols: Vec<ColumnDef>,
        /// Keys.
        keys: KeySpec,
        /// Table ka durability level (Day 40); `None` = nahi bataya. `default`: purane Raft log entries bina field ke.
        #[serde(default)]
        durability: Option<Durability>,
        /// Apni column family aur compaction strategy (Day 50); `None` = default family.
        #[serde(default)]
        compaction: Option<CompactionStrategy>,
    },
    /// Table hatao.
    DropTable {
        /// Naam.
        name: String,
    },
    /// Index banao.
    CreateIndex {
        /// Table.
        table: String,
        /// Column.
        col: String,
        /// Kism.
        kind: IndexKind,
    },
    /// Rows daalo.
    Insert {
        /// Table.
        table: String,
        /// Columns (values isi order mein).
        cols: Vec<String>,
        /// Rows.
        rows: Vec<Vec<Datum>>,
        /// Is insert ki rows itne seconds baad expire (Day 51); `None` = table ka default. `default`: purane Raft log.
        #[serde(default)]
        ttl: Option<u64>,
    },
    /// Rows padho.
    Fetch {
        /// Table.
        table: String,
        /// Columns.
        cols: Projection,
        /// Filter.
        filter: Option<Expr>,
        /// Max rows.
        limit: Option<usize>,
        /// Sort order (khaali = koi wada nahi).
        #[serde(default)]
        order: Vec<OrderKey>,
    },
    /// Rows hatao.
    Remove {
        /// Table.
        table: String,
        /// Filter (zaroori: galti se poori table na ud jaye).
        filter: Expr,
    },
    /// Rows badlo.
    Modify {
        /// Table.
        table: String,
        /// (column, nayi value).
        set: Vec<(String, Datum)>,
        /// Filter (zaroori).
        filter: Expr,
    },
    /// Sabse nazdeek vectors.
    Nearest {
        /// Table.
        table: String,
        /// Vector column.
        col: String,
        /// Query vector.
        query: Vec<f32>,
        /// Kitne.
        k: usize,
        /// Filter.
        filter: Option<Expr>,
    },
    /// Raw key-value likho.
    PutKv {
        /// Key.
        key: Vec<u8>,
        /// Value.
        value: Vec<u8>,
    },
    /// Raw key-value padho.
    GetKv {
        /// Key.
        key: Vec<u8>,
    },
    /// Transaction shuru.
    Begin,
    /// Transaction commit.
    Commit,
    /// Transaction rollback.
    Rollback,
    /// Session ki read consistency badlo.
    SetConsistency(Consistency),
    /// Session ke aage ke commits ka durability level badlo (Day 40).
    SetDurability(Durability),
    /// Cluster mein naya node jodo (learner banakar catch-up, phir voter). Sirf cluster server chalata hai; leader par.
    AdminAddNode {
        /// Naye node ka Raft id.
        id: u64,
        /// Naye node ka peer address (`host:port`, scheme ke bina).
        addr: String,
    },
    /// Cluster se node hatao (voter list se nikalo).
    AdminRemoveNode {
        /// Hatane wale node ka id.
        id: u64,
    },
    /// Cluster ka haal: har node ka role, last log index, applied index, lag.
    AdminStatus,
    /// Is node ki memory ka hisaab: har hisse ke bytes, total aur budget.
    ShowMemory,
    // Day 41 ke variants aakhir mein: purane Raft log entries ka encoding na badle.
    /// Rows badlo jab kam se kam ek assignment merge ho (add / max / min / set-append).
    Merge {
        /// Table.
        table: String,
        /// (column, `None` = seedha set, value).
        set: Vec<(String, Option<MergeKind>, Datum)>,
        /// Filter (zaroori).
        filter: Expr,
    },
    /// Table ka conflict mode badlo.
    SetConflictMode {
        /// Table.
        table: String,
        /// Naya mode.
        mode: ConflictMode,
    },
    /// Kahan conflict ho rahe hain: table ke hisaab se aur garam keys.
    ShowConflicts,
    // Day 42 (aakhir mein: purane Raft log entries ka encoding na badle).
    /// Khuli transaction mein matching rows ke row locks lo aur unki abhi ki committed values lautao.
    LockRows {
        /// Table.
        table: String,
        /// Columns.
        cols: Projection,
        /// Filter (`None` = saari rows).
        filter: Option<Expr>,
        /// Max rows.
        limit: Option<usize>,
    },
    // Day 54 (aakhir mein, upar wali wajah se).
    /// Partial update: JSON ke andar ki jagah badlo. Ek hi transaction mein read-modify-write.
    Update {
        /// Table / collection.
        table: String,
        /// Assignments, order mein lagte hain.
        set: Vec<PathAssign>,
        /// Filter (zaroori).
        filter: Expr,
    },
    // Day 56 (aakhir mein, upar wali wajah se).
    /// Table ke statistics dobara banao (planner inse rasta chunta hai).
    Analyze {
        /// Table / collection.
        table: String,
    },
    /// Read statement chalao aur batao kaun sa plan chuna, andaazan aur asli rows.
    Explain(Box<Op>),
    // Day 57 (aakhir mein, upar wali wajah se).
    /// Aggregation pipeline: filter -> group -> having -> sort -> offset -> limit. Sirf read.
    Aggregate(Box<AggQuery>),
    /// Andar ka op (keyword nahi): in reads mein se koi badla ho to poori command `Conflict` se fail. Purana binary is
    /// variant ko decode nahi kar sakta, to wo bina check ke writes apply nahi karta (ruk jaata hai).
    CheckReads {
        /// Leader par transaction ke reads.
        checks: Vec<ReadCheck>,
    },
}
