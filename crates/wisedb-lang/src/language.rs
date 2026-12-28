//! Language file (TOML) ko load aur validate karna. **Koi word yahan hard-coded nahi**: sab file se aata hai.
//!
//! Template (`lang/wisedb.lang.toml`) mein `{{...}}` placeholders hain; jab tak koi bacha hai, load `UnfilledTemplate`
//! error deta hai jisme saare baaki placeholders ki list hoti hai.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Deserialize;
use wisedb_model::{
    CompactionStrategy, ConflictMode, DataModel, Durability, MergeKind, Quantization,
};

use crate::error::{LangError, Result};
use crate::lexer::{Lexer, Tok};
use crate::op::{AggFn, Consistency};
use crate::pattern::{self, Node, SlotKind};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMeta {
    name: String,
    #[serde(default)]
    case_sensitive: bool,
    statement_end: String,
    comment: Option<String>,
    star: Option<String>,
    param: Option<String>,
    // Day 54: nested path ka separator (na ho to sirf `[index]` wale paths).
    path_sep: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOperators {
    eq: String,
    lt: String,
    gt: String,
    and: String,
    or: String,
    not: String,
    // Day 41 merge operators: optional, taaki purani language files load hoti rahein.
    add: Option<String>,
    max: Option<String>,
    min: Option<String>,
    append: Option<String>,
    // neeche ke teeno optional: purani language files bina badle load hoti hain
    le: Option<String>,
    ge: Option<String>,
    between: Option<String>,
    // Day 54: JSON operators, optional (purani language files ke liye).
    contains: Option<String>,
    exists: Option<String>,
    // Day 57: `term <alias> naam`, optional.
    alias: Option<String>,
}

// Day 57: aggregate functions ke words; poora section aur har word optional.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFunctions {
    count: Option<String>,
    sum: Option<String>,
    avg: Option<String>,
    min: Option<String>,
    max: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOrdering {
    asc: String,
    desc: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLiterals {
    #[serde(rename = "true")]
    true_: String,
    #[serde(rename = "false")]
    false_: String,
    null: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTypes {
    int: String,
    float: String,
    text: String,
    bool: String,
    bytes: String,
    json: String,
    vector: String,
    nullable: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    op: String,
    pattern: String,
    model: Option<String>,
    index: Option<String>,
    levels: Option<BTreeMap<String, String>>,
    // Compaction slot ke strategy words (leveled / size_tiered / time_window).
    #[serde(default)]
    strategies: Option<BTreeMap<String, String>>,
    // Quantization slot ke words (none / sq8 / pq / binary).
    #[serde(default)]
    quantizers: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    meta: RawMeta,
    operators: RawOperators,
    literals: RawLiterals,
    types: RawTypes,
    ordering: Option<RawOrdering>,
    functions: Option<RawFunctions>,
    commands: BTreeMap<String, RawCommand>,
}

/// Command ki kism (`Op` ke variants ke barabar, bina data ke).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    /// `Op::CreateTable`.
    CreateTable,
    /// `Op::DropTable`.
    DropTable,
    /// `Op::CreateIndex`.
    CreateIndex,
    /// `Op::Insert`.
    Insert,
    /// `Op::Fetch`.
    Fetch,
    /// `Op::Remove`.
    Remove,
    /// `Op::Modify`.
    Modify,
    /// `Op::Nearest`.
    Nearest,
    /// `Op::PutKv`.
    PutKv,
    /// `Op::GetKv`.
    GetKv,
    /// `Op::Begin`.
    Begin,
    /// `Op::Commit`.
    Commit,
    /// `Op::Rollback`.
    Rollback,
    /// `Op::SetConsistency`.
    SetConsistency,
    /// `Op::SetDurability`.
    SetDurability,
    /// `Op::AdminAddNode`.
    AdminAddNode,
    /// `Op::AdminRemoveNode`.
    AdminRemoveNode,
    /// `Op::AdminStatus`.
    AdminStatus,
    /// `Op::ShowMemory`.
    ShowMemory,
    /// `Op::SetConflictMode`.
    SetConflictMode,
    /// `Op::ShowConflicts`.
    ShowConflicts,
    /// `Op::LockRows`.
    LockRows,
    /// `Op::Analyze`.
    Analyze,
    /// `Op::Explain`.
    Explain,
}

impl OpKind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "CreateTable" => Self::CreateTable,
            "DropTable" => Self::DropTable,
            "CreateIndex" => Self::CreateIndex,
            "Insert" => Self::Insert,
            "Fetch" => Self::Fetch,
            "Remove" => Self::Remove,
            "Modify" => Self::Modify,
            "Nearest" => Self::Nearest,
            "PutKv" => Self::PutKv,
            "GetKv" => Self::GetKv,
            "Begin" => Self::Begin,
            "Commit" => Self::Commit,
            "Rollback" => Self::Rollback,
            "SetConsistency" => Self::SetConsistency,
            "SetDurability" => Self::SetDurability,
            "AdminAddNode" => Self::AdminAddNode,
            "AdminRemoveNode" => Self::AdminRemoveNode,
            "AdminStatus" => Self::AdminStatus,
            "ShowMemory" => Self::ShowMemory,
            "SetConflictMode" => Self::SetConflictMode,
            "ShowConflicts" => Self::ShowConflicts,
            "LockRows" => Self::LockRows,
            "Analyze" => Self::Analyze,
            "Explain" => Self::Explain,
            _ => return None,
        })
    }

    // (slot naam, kism, zaroori?) jo is op ke liye maane jaate hain.
    fn spec(self) -> &'static [(&'static str, SlotKind, bool)] {
        use SlotKind::*;
        match self {
            Self::CreateTable => &[
                ("name", Ident, true),
                ("cols", ColDefs, false),
                ("keys", IdentList, false),
                ("partition", IdentList, false),
                ("clustering", IdentList, false),
                ("durability", Durability, false),
                ("compaction", Compaction, false),
                ("window", Int, false),
                ("ttl", Int, false),
            ],
            Self::DropTable => &[("name", Ident, true)],
            Self::Analyze => &[("table", Ident, true)],
            // Poora andar wala statement (fetch / nearest).
            Self::Explain => &[("stmt", Statement, true)],
            // `col` (ek column) ya `cols` (list): dono mein se theek ek, neeche alag se jaancha jaata hai.
            Self::CreateIndex => &[
                ("table", Ident, true),
                ("col", Ident, false),
                ("cols", OrderList, false),
                ("path", Path, false),
                ("m", Int, false),
                ("ef", Int, false),
                ("recall", Int, false),
                ("quantization", SlotKind::Quantization, false),
                ("partition", Ident, false),
                ("nlist", Int, false),
                ("nprobe", Int, false),
            ],
            Self::Insert => &[
                ("table", Ident, true),
                ("cols", IdentList, true),
                ("rows", RowList, true),
                ("ttl", Int, false),
            ],
            Self::Fetch => &[
                ("table", Ident, true),
                ("cols", Projection, true),
                ("filter", Expr, false),
                ("order", OrderList, false),
                ("limit", Int, false),
                // Day 57: aggregation stages.
                ("group", PathList, false),
                ("having", Having, false),
                ("offset", Int, false),
            ],
            Self::Remove => &[("table", Ident, true), ("filter", Expr, true)],
            Self::LockRows => &[
                ("table", Ident, true),
                ("cols", Projection, true),
                ("filter", Expr, false),
                ("limit", Int, false),
            ],
            Self::Modify => &[
                ("table", Ident, true),
                ("set", Assignments, true),
                ("filter", Expr, true),
            ],
            Self::Nearest => &[
                ("table", Ident, true),
                ("col", Ident, true),
                ("query", Vector, true),
                ("k", Int, true),
                ("filter", Expr, false),
            ],
            Self::PutKv => &[("key", Literal, true), ("value", Literal, true)],
            Self::GetKv => &[("key", Literal, true)],
            Self::Begin | Self::Commit | Self::Rollback => &[],
            Self::SetConsistency => &[("level", Level, true)],
            Self::SetDurability => &[("level", Durability, true)],
            // Node jodna: id (number) + address (string literal, jaise "10.0.0.5:7001").
            Self::AdminAddNode => &[("id", Int, true), ("addr", Literal, true)],
            Self::AdminRemoveNode => &[("id", Int, true)],
            Self::SetConflictMode => &[("table", Ident, true), ("mode", Level, true)],
            Self::AdminStatus | Self::ShowMemory | Self::ShowConflicts => &[],
        }
    }
}

/// Ek compile hua command.
#[derive(Clone, Debug)]
pub struct Command {
    /// Language file mein naam (`[commands.<naam>]`).
    pub name: String,
    /// Kaun sa `Op`.
    pub kind: OpKind,
    /// Pattern.
    pub nodes: Vec<Node>,
    /// `CreateTable` ka model.
    pub model: DataModel,
    /// `CreateIndex` ki kism: true = Hnsw.
    pub hnsw: bool,
    /// `CreateIndex` IVF vector index hai (`index = "ivf"`).
    pub ivf: bool,
    /// `CreateIndex` DiskANN vector index hai (`index = "disk_ann"`).
    pub disk_ann: bool,
    /// `CreateIndex` unique hai (`index = "unique"`).
    pub unique: bool,
    /// `CreateIndex` inverted (JSON) index hai (`index = "inverted"`).
    pub inverted: bool,
    /// `SetConsistency` ke level words.
    pub levels: Vec<(Vec<Tok>, Consistency)>,
    /// Durability slot (`CreateTable`, `SetDurability`) ke level words.
    pub durability_levels: Vec<(Vec<Tok>, Durability)>,
    /// `SetConflictMode` ke mode words.
    pub modes: Vec<(Vec<Tok>, ConflictMode)>,
    /// Compaction slot (`CreateTable`) ke strategy words.
    pub strategies: Vec<(Vec<Tok>, CompactionStrategy)>,
    /// Quantization slot (`CreateIndex`, vector) ke words.
    pub quantizers: Vec<(Vec<Tok>, Quantization)>,
}

/// Operators ke token sequences.
#[derive(Clone, Debug)]
pub struct Operators {
    /// Barabar.
    pub eq: Vec<Tok>,
    /// Chhota.
    pub lt: Vec<Tok>,
    /// Bada.
    pub gt: Vec<Tok>,
    /// Aur.
    pub and: Vec<Tok>,
    /// Ya.
    pub or: Vec<Tok>,
    /// Nahi.
    pub not: Vec<Tok>,
    /// Chhota ya barabar (agar language mein hai).
    pub le: Option<Vec<Tok>>,
    /// Bada ya barabar.
    pub ge: Option<Vec<Tok>>,
    /// `col between a <and> b`.
    pub between: Option<Vec<Tok>>,
    /// `path <contains> value`: array mein value hai (Day 54).
    pub contains: Option<Vec<Tok>>,
    /// `path <exists>`: path maujood hai (Day 54).
    pub exists: Option<Vec<Tok>>,
    /// `term <alias> naam` (Day 57).
    pub alias: Option<Vec<Tok>>,
    /// Assignment mein merge operators (jo language mein diye hain).
    pub merges: Vec<(Vec<Tok>, MergeKind)>,
}

/// Literal words.
#[derive(Clone, Debug)]
pub struct Literals {
    /// Sach.
    pub true_: Vec<Tok>,
    /// Jhooth.
    pub false_: Vec<Tok>,
    /// Khaali.
    pub null: Vec<Tok>,
}

/// Type words.
#[derive(Clone, Debug)]
pub struct Types {
    /// i64.
    pub int: Vec<Tok>,
    /// f64.
    pub float: Vec<Tok>,
    /// Text.
    pub text: Vec<Tok>,
    /// Bool.
    pub bool: Vec<Tok>,
    /// Bytes.
    pub bytes: Vec<Tok>,
    /// Json.
    pub json: Vec<Tok>,
    /// Vector.
    pub vector: Vec<Tok>,
    /// "Is column mein null chalega".
    pub nullable: Vec<Tok>,
}

/// Load hui language.
#[derive(Clone, Debug)]
pub struct Language {
    /// Naam.
    pub name: String,
    /// Words ka case dekhna hai?
    pub case_sensitive: bool,
    /// Lexer.
    pub lexer: Lexer,
    /// Statement ka ant.
    pub statement_end: Tok,
    /// Operators.
    pub operators: Operators,
    /// Literal words.
    pub literals: Literals,
    /// Type words.
    pub types: Types,
    /// `select *` jaisa star (agar language mein hai).
    pub star: Option<Vec<Tok>>,
    /// Prepared statement mein value ki jagah likha jaane wala token (`[meta] param`; na ho to params nahi).
    pub param: Option<Tok>,
    /// Nested path ka separator (`[meta] path_sep`, Day 54).
    pub path_sep: Option<Tok>,
    /// Separator jaisa likha gaya (result column ke naam ke liye).
    pub path_sep_text: String,
    /// Ascending ka word (`[ordering] asc`).
    pub asc: Option<Vec<Tok>>,
    /// Descending ka word.
    pub desc: Option<Vec<Tok>>,
    /// Aggregate functions ke words (Day 57). Reserved nahi: sirf `(` se pehle function maane jaate hain.
    pub functions: Vec<(Vec<Tok>, AggFn)>,
    /// Commands.
    pub commands: Vec<Command>,
    // Reserved words (normalised): naam (ident) inme se nahi ho sakte.
    reserved: HashSet<String>,
}

// Value ke andar saare `{{...}}` ke naam.
fn collect_placeholders(v: &toml::Value, out: &mut BTreeSet<String>) {
    match v {
        toml::Value::String(s) => {
            let mut rest = s.as_str();
            while let Some(a) = rest.find("{{") {
                match rest[a + 2..].find("}}") {
                    Some(b) => {
                        out.insert(rest[a + 2..a + 2 + b].trim().to_string());
                        rest = &rest[a + 2 + b + 2..];
                    }
                    None => {
                        out.insert(rest[a..].to_string());
                        break;
                    }
                }
            }
        }
        toml::Value::Table(t) => t.values().for_each(|x| collect_placeholders(x, out)),
        toml::Value::Array(a) => a.iter().for_each(|x| collect_placeholders(x, out)),
        _ => {}
    }
}

impl Language {
    /// Language file (TOML text) load + validate.
    pub fn from_toml(text: &str) -> Result<Self> {
        let value: toml::Value =
            toml::from_str(text).map_err(|e| LangError::Toml(e.to_string()))?;
        let mut left = BTreeSet::new();
        collect_placeholders(&value, &mut left);
        if !left.is_empty() {
            return Err(LangError::UnfilledTemplate(left.into_iter().collect()));
        }
        let raw: Raw = value
            .try_into()
            .map_err(|e: toml::de::Error| LangError::Toml(e.to_string()))?;
        Self::build(raw)
    }

    fn build(raw: Raw) -> Result<Self> {
        let invalid = |m: String| LangError::Invalid(m);
        // Pehle sab strings se symbols jama karo (lexer ke liye): jo alphanumeric word nahi.
        let mut all: Vec<String> = Vec::new();
        let m = &raw.meta;
        all.extend([m.statement_end.clone()]);
        all.extend(m.star.clone());
        all.extend(m.param.clone());
        all.extend(m.path_sep.clone());
        let o = &raw.operators;
        all.extend([
            o.eq.clone(),
            o.lt.clone(),
            o.gt.clone(),
            o.and.clone(),
            o.or.clone(),
            o.not.clone(),
        ]);
        all.extend(o.le.clone());
        all.extend(o.ge.clone());
        all.extend(o.between.clone());
        all.extend(o.contains.clone());
        all.extend(o.exists.clone());
        all.extend(o.alias.clone());
        let f = raw.functions.as_ref();
        let fn_words = [
            (f.and_then(|f| f.count.as_ref()), "count", AggFn::Count),
            (f.and_then(|f| f.sum.as_ref()), "sum", AggFn::Sum),
            (f.and_then(|f| f.avg.as_ref()), "avg", AggFn::Avg),
            (f.and_then(|f| f.min.as_ref()), "min", AggFn::Min),
            (f.and_then(|f| f.max.as_ref()), "max", AggFn::Max),
        ];
        all.extend(fn_words.iter().filter_map(|(w, _, _)| w.cloned()));
        if let Some(d) = &raw.ordering {
            all.extend([d.asc.clone(), d.desc.clone()]);
        }
        all.extend(
            [&o.add, &o.max, &o.min, &o.append]
                .into_iter()
                .flatten()
                .cloned(),
        );
        let l = &raw.literals;
        all.extend([l.true_.clone(), l.false_.clone(), l.null.clone()]);
        let t = &raw.types;
        all.extend([
            t.int.clone(),
            t.float.clone(),
            t.text.clone(),
            t.bool.clone(),
            t.bytes.clone(),
            t.json.clone(),
            t.vector.clone(),
            t.nullable.clone(),
        ]);
        for c in raw.commands.values() {
            all.extend(c.pattern.split_whitespace().map(str::to_string));
            if let Some(lv) = &c.levels {
                all.extend(lv.values().cloned());
            }
        }
        let newline_token = m.statement_end == "\n";
        let mut symbols: Vec<String> = Vec::new();
        for s in &all {
            for piece in s.split_whitespace() {
                if piece.starts_with('<') && piece.ends_with('>') && piece.contains(':') {
                    continue; // slot
                }
                // Piece ko sirf-word aur symbol hisson mein todo: symbol hissa lexer ko batao.
                let mut cur = String::new();
                for ch in piece.chars() {
                    if ch.is_alphanumeric() || ch == '_' {
                        if !cur.is_empty() {
                            symbols.push(std::mem::take(&mut cur));
                        }
                    } else {
                        cur.push(ch);
                    }
                }
                if !cur.is_empty() {
                    symbols.push(cur);
                }
            }
        }
        let comment = m.comment.clone().filter(|c| !c.is_empty());
        let lexer = Lexer::new(symbols, newline_token, comment);
        let toks = |s: &str, what: &str| -> Result<Vec<Tok>> {
            let v: Vec<Tok> = lexer
                .lex(s)
                .map_err(|e| invalid(format!("{what}: {e}")))?
                .into_iter()
                .map(|x| x.tok)
                .collect();
            if v.is_empty() {
                return Err(invalid(format!("{what}: khaali")));
            }
            Ok(v)
        };
        let statement_end = if newline_token {
            Tok::Newline
        } else {
            let v = toks(&m.statement_end, "meta.statement_end")?;
            if v.len() != 1 {
                return Err(invalid(
                    "meta.statement_end ek hi token hona chahiye".into(),
                ));
            }
            v[0].clone()
        };
        // optional word ho to tokens, warna None
        let opt = |s: &Option<String>, what: &str| -> Result<Option<Vec<Tok>>> {
            s.as_deref().map(|s| toks(s, what)).transpose()
        };
        let asc = opt(
            &raw.ordering.as_ref().map(|d| d.asc.clone()),
            "ordering.asc",
        )?;
        let desc = opt(
            &raw.ordering.as_ref().map(|d| d.desc.clone()),
            "ordering.desc",
        )?;
        let mut merges = Vec::new();
        for (word, what, kind) in [
            (&o.add, "operators.add", MergeKind::AddInt),
            (&o.max, "operators.max", MergeKind::Max),
            (&o.min, "operators.min", MergeKind::Min),
            (&o.append, "operators.append", MergeKind::SetAppend),
        ] {
            if let Some(word) = word {
                merges.push((toks(word, what)?, kind));
            }
        }
        let operators = Operators {
            merges,
            eq: toks(&o.eq, "operators.eq")?,
            lt: toks(&o.lt, "operators.lt")?,
            gt: toks(&o.gt, "operators.gt")?,
            and: toks(&o.and, "operators.and")?,
            or: toks(&o.or, "operators.or")?,
            not: toks(&o.not, "operators.not")?,
            le: opt(&o.le, "operators.le")?,
            ge: opt(&o.ge, "operators.ge")?,
            between: opt(&o.between, "operators.between")?,
            contains: opt(&o.contains, "operators.contains")?,
            exists: opt(&o.exists, "operators.exists")?,
            alias: opt(&o.alias, "operators.alias")?,
        };
        let mut functions = Vec::new();
        for (word, what, func) in fn_words {
            if let Some(word) = word {
                let t = toks(word, &format!("functions.{what}"))?;
                // ek hi shabd: parser "shabd phir (" dekh kar function pehchanta hai
                if !matches!(t.as_slice(), [Tok::Word(_)]) {
                    return Err(invalid(format!("functions.{what}: ek shabd hona chahiye")));
                }
                functions.push((t, func));
            }
        }
        let literals = Literals {
            true_: toks(&l.true_, "literals.true")?,
            false_: toks(&l.false_, "literals.false")?,
            null: toks(&l.null, "literals.null")?,
        };
        let types = Types {
            int: toks(&t.int, "types.int")?,
            float: toks(&t.float, "types.float")?,
            text: toks(&t.text, "types.text")?,
            bool: toks(&t.bool, "types.bool")?,
            bytes: toks(&t.bytes, "types.bytes")?,
            json: toks(&t.json, "types.json")?,
            vector: toks(&t.vector, "types.vector")?,
            nullable: toks(&t.nullable, "types.nullable")?,
        };
        let star = m
            .star
            .as_deref()
            .map(|s| toks(s, "meta.star"))
            .transpose()?;
        // Param marker: ek hi token, aur language mein kahin aur use na ho (warna value aur keyword mein farq nahi rahega).
        let param = match m.param.as_deref() {
            None => None,
            Some(s) => {
                let v = toks(s, "meta.param")?;
                if v.len() != 1 {
                    return Err(invalid("meta.param ek hi token hona chahiye".into()));
                }
                Some(v[0].clone())
            }
        };

        // Path separator: ek token, aur brackets / comma / statement ant se alag (warna path ka ant pata na chale).
        let path_sep = match m.path_sep.as_deref() {
            None => None,
            Some(s) => {
                let v = toks(s, "meta.path_sep")?;
                let clash = |t: &Tok| {
                    matches!(t, Tok::Sym(s) if ["(", ")", ",", "[", "]"].contains(&s.as_str()))
                        || *t == statement_end
                };
                if v.len() != 1 || clash(&v[0]) {
                    return Err(invalid(
                        "meta.path_sep ek token ho, aur ( ) , [ ] ya statement ke ant jaisa na ho"
                            .into(),
                    ));
                }
                Some(v[0].clone())
            }
        };

        let mut commands = Vec::new();
        for (name, rc) in &raw.commands {
            let kind = OpKind::parse(&rc.op)
                .ok_or_else(|| invalid(format!("command `{name}`: anjaana op `{}`", rc.op)))?;
            let nodes = pattern::compile(&rc.pattern, &lexer, name)?;
            // Slots ka milan op ke spec se.
            let present = pattern::slots(&nodes);
            let spec = kind.spec();
            for (sname, skind, _top) in &present {
                match spec.iter().find(|(n, _, _)| n == sname) {
                    None => {
                        return Err(invalid(format!(
                            "command `{name}`: slot `{sname}` is op ke liye nahi hai"
                        )))
                    }
                    // Day 57: fetch ke `cols` / `order` naye (aggregate wale) ya purane dono kism ke ho sakte hain.
                    Some((_, k, _))
                        if k != skind
                            && !(kind == OpKind::Fetch
                                && matches!(
                                    (k, skind),
                                    (SlotKind::Projection, SlotKind::AggProjection)
                                        | (SlotKind::OrderList, SlotKind::AggOrder)
                                )) =>
                    {
                        return Err(invalid(format!(
                            "command `{name}`: slot `{sname}` ki kism {k:?} honi chahiye"
                        )))
                    }
                    _ => {}
                }
            }
            for (sname, _, required) in spec {
                if *required && !present.iter().any(|(n, _, top)| n == sname && *top) {
                    return Err(invalid(format!("command `{name}`: zaroori slot `{sname}` pattern mein (optional [..] ke bahar) nahi")));
                }
            }
            let model = match rc.model.as_deref() {
                None | Some("relational") => DataModel::Relational,
                Some("wide_column") => DataModel::WideColumn,
                Some("document") => DataModel::Document,
                Some(x) => return Err(invalid(format!("command `{name}`: anjaana model `{x}`"))),
            };
            if rc.model.is_some() && kind != OpKind::CreateTable {
                return Err(invalid(format!(
                    "command `{name}`: `model` sirf CreateTable par"
                )));
            }
            let unique = rc.index.as_deref() == Some("unique");
            let inverted = rc.index.as_deref() == Some("inverted");
            let ivf = rc.index.as_deref() == Some("ivf");
            let disk_ann = rc.index.as_deref() == Some("disk_ann");
            let hnsw = match rc.index.as_deref() {
                None | Some("secondary" | "unique" | "inverted" | "ivf" | "disk_ann") => false,
                Some("hnsw") => true,
                Some(x) => return Err(invalid(format!("command `{name}`: anjaana index `{x}`"))),
            };
            if rc.index.is_some() && kind != OpKind::CreateIndex {
                return Err(invalid(format!(
                    "command `{name}`: `index` sirf CreateIndex par"
                )));
            }
            // Vector index ke options: kaunsa kis kism par.
            for (n, _, _) in &present {
                let (allowed, on) = match n.as_str() {
                    "m" | "ef" => (hnsw || disk_ann, "\"hnsw\" / \"disk_ann\""),
                    // `partition` naam ka slot wide-column `CreateTable` mein bhi hai
                    "partition" => (hnsw || kind != OpKind::CreateIndex, "\"hnsw\""),
                    "nlist" | "nprobe" => (ivf, "\"ivf\""),
                    "recall" => (hnsw || ivf, "\"hnsw\" / \"ivf\""),
                    _ => (true, ""),
                };
                if !allowed {
                    return Err(invalid(format!(
                        "command `{name}`: slot `{n}` sirf index = {on} par"
                    )));
                }
            }
            if !inverted && present.iter().any(|(n, _, _)| n == "path") {
                return Err(invalid(format!(
                    "command `{name}`: `path` sirf index = \"inverted\" par"
                )));
            }
            if inverted && present.iter().any(|(n, _, _)| n == "col" || n == "cols") {
                return Err(invalid(format!(
                    "command `{name}`: inverted index `path` leta hai, `col` / `cols` nahi"
                )));
            }
            if kind == OpKind::CreateIndex && !inverted {
                // theek ek: `col` ya `cols`, optional [..] ke bahar
                let top = |n: &str| present.iter().any(|(p, _, top)| p == n && *top);
                let any = |n: &str| present.iter().any(|(p, _, _)| p == n);
                if !(top("col") && !any("cols") || top("cols") && !any("col")) {
                    return Err(invalid(format!(
                        "command `{name}`: zaroori slot `col` ya `cols` (dono nahi) chahiye"
                    )));
                }
                if (hnsw || ivf || disk_ann) && any("cols") {
                    return Err(invalid(format!(
                        "command `{name}`: vector index ek hi `col` leta hai"
                    )));
                }
            }
            let mut levels = Vec::new();
            if kind == OpKind::SetConsistency {
                let lv = rc
                    .levels
                    .as_ref()
                    .ok_or_else(|| invalid(format!("command `{name}`: `levels` chahiye")))?;
                for (k, w) in lv {
                    let c = match k.as_str() {
                        "strong" => Consistency::Strong,
                        "eventual" => Consistency::Eventual,
                        _ => {
                            return Err(invalid(format!(
                                "command `{name}`: anjaana level `{k}` (strong/eventual)"
                            )))
                        }
                    };
                    levels.push((toks(w, &format!("{name}.levels.{k}"))?, c));
                }
                if levels.len() != 2 {
                    return Err(invalid(format!(
                        "command `{name}`: levels mein strong aur eventual dono chahiye"
                    )));
                }
            }
            // Durability slot wale commands ko `strict` aur `async` dono ke words chahiye.
            let mut durability_levels = Vec::new();
            let has_durability = present
                .iter()
                .any(|(_, k, _)| *k == pattern::SlotKind::Durability);
            let mut modes = Vec::new();
            if has_durability {
                let lv = rc
                    .levels
                    .as_ref()
                    .ok_or_else(|| invalid(format!("command `{name}`: `levels` chahiye")))?;
                for (k, w) in lv {
                    let d = match k.as_str() {
                        "strict" => Durability::Strict,
                        "async" => Durability::Async,
                        _ => {
                            return Err(invalid(format!(
                                "command `{name}`: anjaana level `{k}` (strict/async)"
                            )))
                        }
                    };
                    durability_levels.push((toks(w, &format!("{name}.levels.{k}"))?, d));
                }
                if durability_levels.len() != 2 {
                    return Err(invalid(format!(
                        "command `{name}`: levels mein strict aur async dono chahiye"
                    )));
                }
            } else if kind == OpKind::SetConflictMode {
                let lv = rc
                    .levels
                    .as_ref()
                    .ok_or_else(|| invalid(format!("command `{name}`: `levels` chahiye")))?;
                for (k, w) in lv {
                    let mode = match k.as_str() {
                        "strict" => ConflictMode::Strict,
                        "last_writer_wins" => ConflictMode::LastWriterWins,
                        _ => {
                            return Err(invalid(format!(
                                "command `{name}`: anjaana mode `{k}` (strict/last_writer_wins)"
                            )))
                        }
                    };
                    modes.push((toks(w, &format!("{name}.levels.{k}"))?, mode));
                }
                if modes.len() != 2 {
                    return Err(invalid(format!(
                        "command `{name}`: levels mein strict aur last_writer_wins dono chahiye"
                    )));
                }
            } else if rc.levels.is_some() && kind != OpKind::SetConsistency {
                return Err(invalid(format!(
                    "command `{name}`: `levels` sirf SetConsistency, SetConflictMode ya durability slot ke saath"
                )));
            }
            // Compaction slot ko teeno strategies ke words chahiye.
            let mut strategies = Vec::new();
            if present
                .iter()
                .any(|(_, k, _)| *k == pattern::SlotKind::Compaction)
            {
                let words = rc
                    .strategies
                    .as_ref()
                    .ok_or_else(|| invalid(format!("command `{name}`: `strategies` chahiye")))?;
                for (k, w) in words {
                    let strategy = match k.as_str() {
                        "leveled" => CompactionStrategy::Leveled,
                        "size_tiered" => CompactionStrategy::SizeTiered,
                        // Window alag slot se aata hai; 0 = server ka default.
                        "time_window" => CompactionStrategy::TimeWindow { window_secs: 0 },
                        _ => {
                            return Err(invalid(format!(
                                "command `{name}`: anjaani strategy `{k}` (leveled/size_tiered/time_window)"
                            )))
                        }
                    };
                    strategies.push((toks(w, &format!("{name}.strategies.{k}"))?, strategy));
                }
                if strategies.len() != 3 {
                    return Err(invalid(format!(
                        "command `{name}`: strategies mein leveled, size_tiered aur time_window chahiye"
                    )));
                }
            } else if rc.strategies.is_some() {
                return Err(invalid(format!(
                    "command `{name}`: `strategies` sirf compaction slot ke saath"
                )));
            }
            // Quantization slot ko chaaron words chahiye.
            let mut quantizers = Vec::new();
            if present
                .iter()
                .any(|(_, k, _)| *k == pattern::SlotKind::Quantization)
            {
                let words = rc
                    .quantizers
                    .as_ref()
                    .ok_or_else(|| invalid(format!("command `{name}`: `quantizers` chahiye")))?;
                for (k, w) in words {
                    let q = match k.as_str() {
                        "none" => Quantization::None,
                        "sq8" => Quantization::Sq8,
                        "pq" => Quantization::Pq,
                        "binary" => Quantization::Binary,
                        _ => {
                            return Err(invalid(format!(
                                "command `{name}`: anjaana quantizer `{k}` (none/sq8/pq/binary)"
                            )))
                        }
                    };
                    quantizers.push((toks(w, &format!("{name}.quantizers.{k}"))?, q));
                }
                if quantizers.len() != 4 {
                    return Err(invalid(format!(
                        "command `{name}`: quantizers mein none, sq8, pq aur binary chahiye"
                    )));
                }
            } else if rc.quantizers.is_some() {
                return Err(invalid(format!(
                    "command `{name}`: `quantizers` sirf quantization slot ke saath"
                )));
            }
            commands.push(Command {
                name: name.clone(),
                kind,
                nodes,
                model,
                hnsw,
                ivf,
                disk_ann,
                unique,
                inverted,
                levels,
                durability_levels,
                modes,
                strategies,
                quantizers,
            });
        }
        if commands.is_empty() {
            return Err(invalid("koi command nahi".into()));
        }

        let mut lang = Self {
            name: raw.meta.name.clone(),
            case_sensitive: raw.meta.case_sensitive,
            lexer,
            statement_end,
            operators,
            literals,
            types,
            star,
            param,
            path_sep,
            path_sep_text: m.path_sep.as_deref().unwrap_or_default().trim().to_string(),
            asc,
            desc,
            functions,
            commands,
            reserved: HashSet::new(),
        };
        lang.reserved = lang.collect_reserved();
        if let Some(p) = &lang.param {
            let clash = lang.all_tokens().iter().any(|t| lang.tok_eq(t, p));
            let punct = matches!(p, Tok::Sym(s) if crate::lexer::PUNCT.contains(&s.as_str()));
            if clash || punct || *p == lang.statement_end {
                return Err(invalid(
                    "meta.param ka token language mein pehle se use ho raha hai".into(),
                ));
            }
        }
        Ok(lang)
    }

    // Har Word jo language ka hissa hai (naam ke roop mein mana).
    fn collect_reserved(&self) -> HashSet<String> {
        let mut words: HashSet<String> = self
            .all_tokens()
            .into_iter()
            .filter_map(|t| match t {
                Tok::Word(w) => Some(self.norm(&w)),
                _ => None,
            })
            .collect();
        // Param marker word ho to wo bhi naam nahi ban sakta.
        if let Some(Tok::Word(w)) = &self.param {
            words.insert(self.norm(w));
        }
        words
    }

    // Language ke saare apne tokens (param marker ke bina).
    fn all_tokens(&self) -> Vec<Tok> {
        fn words(nodes: &[Node], out: &mut Vec<Tok>) {
            for n in nodes {
                match n {
                    Node::Lit(t) => out.extend(t.iter().cloned()),
                    Node::Opt(g) => words(g, out),
                    Node::Slot { .. } => {}
                }
            }
        }
        let mut all: Vec<Tok> = Vec::new();
        for c in &self.commands {
            words(&c.nodes, &mut all);
            for (t, _) in &c.levels {
                all.extend(t.iter().cloned());
            }
            for (t, _) in &c.durability_levels {
                all.extend(t.iter().cloned());
            }
            for (t, _) in &c.modes {
                all.extend(t.iter().cloned());
            }
            for (t, _) in &c.strategies {
                all.extend(t.iter().cloned());
            }
            for (t, _) in &c.quantizers {
                all.extend(t.iter().cloned());
            }
        }
        let (o, l, t) = (&self.operators, &self.literals, &self.types);
        for v in [
            &o.eq,
            &o.lt,
            &o.gt,
            &o.and,
            &o.or,
            &o.not,
            &l.true_,
            &l.false_,
            &l.null,
            &t.int,
            &t.float,
            &t.text,
            &t.bool,
            &t.bytes,
            &t.json,
            &t.vector,
            &t.nullable,
        ] {
            all.extend(v.iter().cloned());
        }
        for v in [
            &o.le,
            &o.ge,
            &o.between,
            &o.contains,
            &o.exists,
            &o.alias,
            &self.asc,
            &self.desc,
        ] {
            all.extend(v.iter().flatten().cloned());
        }
        for (t, _) in &o.merges {
            all.extend(t.iter().cloned());
        }
        all.extend(self.star.iter().flatten().cloned());
        all.extend(self.path_sep.iter().cloned());
        all
    }

    /// Word ko tulna ke liye normalise (case-insensitive ho to lowercase).
    pub fn norm(&self, w: &str) -> String {
        if self.case_sensitive {
            w.to_string()
        } else {
            w.to_lowercase()
        }
    }

    /// Kya ye word language ka reserved word hai?
    pub fn is_reserved(&self, w: &str) -> bool {
        self.reserved.contains(&self.norm(w))
    }

    /// Do tokens barabar hain (Word par case ka dhyan)?
    pub fn tok_eq(&self, a: &Tok, b: &Tok) -> bool {
        match (a, b) {
            (Tok::Word(x), Tok::Word(y)) => self.norm(x) == self.norm(y),
            _ => a == b,
        }
    }

    /// REPL ke liye: kya `text` ka aakhri token statement ka ant hai (statement poora likha gaya)?
    /// Lex error (jaise khuli quote) ya khaali text = abhi poora nahi: aur lines chahiye.
    pub fn is_complete(&self, text: &str) -> bool {
        self.lexer
            .lex(text)
            .ok()
            .and_then(|t| t.last().map(|l| l.tok == self.statement_end))
            .unwrap_or(false)
    }
}
