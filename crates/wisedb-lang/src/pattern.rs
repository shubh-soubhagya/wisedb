//! Pattern: ek command ka "dhancha". Whitespace se alag pieces:
//! - `<naam:kind>`: slot, parser yahan value pakadta hai;
//! - `[` ... `]`: optional hissa;
//! - baaki: literal words/symbols jo input mein aise hi aane chahiye (multi-word bhi: `a b` = do pieces).

use crate::error::{LangError, Result};
use crate::lexer::{Lexer, Tok};

/// Slot ki kism.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    /// Ek naam (reserved word nahi).
    Ident,
    /// Naam, naam, ...
    IdentList,
    /// Ek value.
    Literal,
    /// `( v, v ), ( v, v )`.
    RowList,
    /// `naam type [( dim )] [nullable]`, ...
    ColDefs,
    /// Filter expression.
    Expr,
    /// `[ f, f, ... ]`.
    Vector,
    /// Poora number.
    Int,
    /// Naam list ya (language mein ho to) star.
    Projection,
    /// `naam <eq> value`, ...
    Assignments,
    /// Consistency level ka word.
    Level,
    /// Durability level ka word (Day 40).
    Durability,
    /// Compaction strategy ka word (Day 50).
    Compaction,
    /// Vector quantization ka word (Day 62).
    Quantization,
    /// `naam [asc|desc]`, ...
    OrderList,
    /// JSON path `a.b[0]` (Day 55: inverted index ka path).
    Path,
    /// Poora read statement (Day 56: explain ke andar).
    Statement,
    /// Path / `fn(path)` list, alias ke saath, ya star (Day 57).
    AggProjection,
    /// Group keys: path list (Day 57).
    PathList,
    /// Group filter: expression jisme aggregate calls bhi (Day 57).
    Having,
    /// `term [asc|desc]`, ...: term = path / alias / function (Day 57).
    AggOrder,
}

impl SlotKind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "ident" => Self::Ident,
            "ident_list" => Self::IdentList,
            "literal" => Self::Literal,
            "row_list" => Self::RowList,
            "coldefs" => Self::ColDefs,
            "expr" => Self::Expr,
            "vector" => Self::Vector,
            "int" => Self::Int,
            "projection" => Self::Projection,
            "assignments" => Self::Assignments,
            "level" => Self::Level,
            "durability" => Self::Durability,
            "compaction" => Self::Compaction,
            "quantization" => Self::Quantization,
            "order_list" => Self::OrderList,
            "path" => Self::Path,
            "statement" => Self::Statement,
            "agg_projection" => Self::AggProjection,
            "path_list" => Self::PathList,
            "having" => Self::Having,
            "agg_order" => Self::AggOrder,
            _ => return None,
        })
    }
}

/// Pattern ka ek hissa.
#[derive(Clone, Debug)]
pub enum Node {
    /// Ye tokens aise hi aane chahiye.
    Lit(Vec<Tok>),
    /// Value pakdo.
    Slot {
        /// Slot ka naam.
        name: String,
        /// Kism.
        kind: SlotKind,
    },
    /// Optional hissa.
    Opt(Vec<Node>),
}

/// Pattern text ko compile karo.
pub fn compile(pattern: &str, lexer: &Lexer, cmd: &str) -> Result<Vec<Node>> {
    let bad = |m: String| LangError::Invalid(format!("command `{cmd}`: {m}"));
    let mut stack: Vec<Vec<Node>> = vec![Vec::new()];
    let mut names: Vec<String> = Vec::new();
    for piece in pattern.split_whitespace() {
        if piece == "[" {
            stack.push(Vec::new());
        } else if piece == "]" {
            if stack.len() < 2 {
                return Err(bad("`]` bina `[` ke".into()));
            }
            let group = stack.pop().unwrap_or_default();
            if group.is_empty() {
                return Err(bad("khaali `[ ]`".into()));
            }
            if let Some(top) = stack.last_mut() {
                top.push(Node::Opt(group));
            }
        } else if piece.starts_with('<') && piece.ends_with('>') && piece.contains(':') {
            let inner = &piece[1..piece.len() - 1];
            let (name, kind) = inner.split_once(':').unwrap_or((inner, ""));
            let kind = SlotKind::parse(kind)
                .ok_or_else(|| bad(format!("slot `{piece}`: anjaani kism")))?;
            if name.is_empty() || names.iter().any(|n| n == name) {
                return Err(bad(format!("slot `{piece}`: naam khaali ya dohra")));
            }
            names.push(name.to_string());
            if let Some(top) = stack.last_mut() {
                top.push(Node::Slot {
                    name: name.to_string(),
                    kind,
                });
            }
        } else {
            let toks: Vec<Tok> = lexer
                .lex(piece)
                .map_err(|e| bad(e.to_string()))?
                .into_iter()
                .map(|s| s.tok)
                .collect();
            if toks.is_empty() {
                return Err(bad(format!("literal `{piece}` se koi token nahi bana")));
            }
            if let Some(top) = stack.last_mut() {
                top.push(Node::Lit(toks));
            }
        }
    }
    if stack.len() != 1 {
        return Err(bad("`[` band nahi hua".into()));
    }
    let nodes = stack.pop().unwrap_or_default();
    if nodes.is_empty() {
        return Err(bad("pattern khaali".into()));
    }
    Ok(nodes)
}

/// Pattern ke saare (naam, kism, top-level-hai?) slots.
pub fn slots(nodes: &[Node]) -> Vec<(String, SlotKind, bool)> {
    fn walk(nodes: &[Node], top: bool, out: &mut Vec<(String, SlotKind, bool)>) {
        for n in nodes {
            match n {
                Node::Slot { name, kind } => out.push((name.clone(), *kind, top)),
                Node::Opt(g) => walk(g, false, out),
                Node::Lit(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(nodes, true, &mut out);
    out
}
