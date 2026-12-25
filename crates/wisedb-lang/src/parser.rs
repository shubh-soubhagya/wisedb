//! Generic parser: language file ke patterns se text ko `Op` mein badalna. Koi keyword hard-coded nahi.
//!
//! Har statement ke liye saare commands try hote hain; jo poora match kare wo jeet-ta hai (ek se zyada = `Ambiguous`).
//! Koi match na ho to error us jagah ka batata hai jahan tak sabse door pahunche ("kya chahiye tha").

use std::collections::HashMap;

use wisedb_model::{
    ColType, ColumnDef, CompactionStrategy, ConflictMode, Datum, Durability, JsonPath, PathSeg,
};

use crate::error::{LangError, Result};
use crate::language::{Command, Language, OpKind};
use crate::lexer::{Spanned, Tok};
use crate::op::{
    CmpOp, Consistency, Expr, IndexKind, KeySpec, Op, OrderKey, PathAssign, PathColumn, Projection,
};
use crate::pattern::{Node, SlotKind};
use crate::prepared::{Prepared, PreparedStmt};

// Slot se pakdi hui value.
#[derive(Clone, Debug)]
enum Value {
    Ident(String),
    Path(JsonPath),
    IdentList(Vec<String>),
    Literal(Datum),
    Rows(Vec<Vec<Datum>>),
    ColDefs(Vec<ColumnDef>),
    Expr(Expr),
    Vector(Vec<f32>),
    Int(i64),
    Projection(Projection),
    Assignments(Vec<PathAssign>),
    Level(Consistency),
    Durability(Durability),
    Compaction(CompactionStrategy),
    Order(Vec<OrderKey>),
    Mode(ConflictMode),
    Statement(Box<Op>),
}

// Match fail: kahan (token index) aur kya chahiye tha.
#[derive(Debug, Clone)]
struct Fail {
    pos: usize,
    expected: String,
}

type M<T> = std::result::Result<T, Fail>;

// Param marker mile to kya karein.
#[derive(Clone, Copy)]
enum Binding<'a> {
    // Aam parse: marker galti hai.
    None,
    // Prepare: sirf dhancha jaanchna hai, value ki jagah khaali.
    Check,
    // Bind: is statement ke pehle param ka index aur saari values.
    Values(usize, &'a [Datum]),
}

struct Cur<'a> {
    toks: &'a [Spanned],
    pos: usize,
    // Parser ki apni recursion (NOT / bracket) abhi kitni gehri hai: stack overflow se bachne ke liye.
    nest: usize,
    // Abhi-abhi bane expression ke tree ki gehrai (har and/or/not +1, bracket +0).
    depth: usize,
    // Param marker ka matlab.
    binding: Binding<'a>,
}

impl<'a> Cur<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.toks.get(self.pos).map(|s| &s.tok)
    }
    fn fail<T>(&self, expected: impl Into<String>) -> M<T> {
        Err(Fail {
            pos: self.pos,
            expected: expected.into(),
        })
    }
}

fn describe(t: &[Tok]) -> String {
    t.iter()
        .map(|t| match t {
            Tok::Word(w) | Tok::Sym(w) => w.clone(),
            Tok::Str(s) => format!("'{s}'"),
            Tok::Int(i) => i.to_string(),
            Tok::Float(f) => f.to_string(),
            Tok::Newline => "<newline>".into(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Language {
    // Tokens ka ek poora sequence (multi-word keyword) match karo.
    fn eat_seq(&self, cur: &mut Cur<'_>, seq: &[Tok]) -> bool {
        let start = cur.pos;
        for want in seq {
            match cur.peek() {
                Some(got) if self.tok_eq(got, want) => cur.pos += 1,
                _ => {
                    cur.pos = start;
                    return false;
                }
            }
        }
        true
    }

    fn expect_seq(&self, cur: &mut Cur<'_>, seq: &[Tok]) -> M<()> {
        if self.eat_seq(cur, seq) {
            Ok(())
        } else {
            cur.fail(format!("`{}`", describe(seq)))
        }
    }

    fn ident(&self, cur: &mut Cur<'_>) -> M<String> {
        match cur.peek() {
            Some(Tok::Word(w)) if !self.is_reserved(w) => {
                cur.pos += 1;
                Ok(w.clone())
            }
            Some(Tok::Word(w)) => cur.fail(format!("naam (`{w}` language ka reserved word hai)")),
            _ => cur.fail("naam"),
        }
    }

    // Path: `naam (<sep> naam | [int])*`. Path hamesha likha hua hota hai, param nahi: index chunna aur planning usi
    // par tiki hai (aur user input se column / field chunna injection jaisa hota).
    fn path(&self, cur: &mut Cur<'_>) -> M<JsonPath> {
        self.no_param_in_path(cur)?;
        let mut segs = vec![PathSeg::Key(self.ident(cur)?)];
        loop {
            if self
                .path_sep
                .as_ref()
                .is_some_and(|sep| cur.peek().is_some_and(|t| self.tok_eq(t, sep)))
            {
                cur.pos += 1;
                self.no_param_in_path(cur)?;
                // separator ke baad koi bhi shabd key hai (reserved bhi): yahan keyword ka matlab ban hi nahi sakta
                match cur.peek() {
                    Some(Tok::Word(w)) => {
                        cur.pos += 1;
                        segs.push(PathSeg::Key(w.clone()));
                    }
                    _ => return cur.fail("path ka agla naam"),
                }
            } else if matches!(cur.peek(), Some(Tok::Sym(s)) if s == "[") {
                cur.pos += 1;
                self.no_param_in_path(cur)?;
                let index = match cur.peek() {
                    Some(Tok::Int(i)) => usize::try_from(*i).ok(),
                    _ => None,
                };
                let Some(index) = index else {
                    return cur.fail("array index (0 ya bada number)");
                };
                cur.pos += 1;
                self.expect_seq(cur, &[Tok::Sym("]".into())])?;
                segs.push(PathSeg::Index(index));
            } else {
                return Ok(JsonPath { segs });
            }
            if segs.len() > JsonPath::MAX_SEGMENTS {
                return cur.fail(format!(
                    "chhota path (adhiktam {} segment)",
                    JsonPath::MAX_SEGMENTS
                ));
            }
        }
    }

    fn no_param_in_path(&self, cur: &Cur<'_>) -> M<()> {
        let at_param = self
            .param
            .as_ref()
            .is_some_and(|m| cur.peek().is_some_and(|t| self.tok_eq(t, m)));
        if at_param {
            return cur.fail("likha hua path (path param nahi ho sakta, sirf value)");
        }
        Ok(())
    }

    // Ek assignment: `path (<eq> | merge op) value`.
    fn assignment(&self, cur: &mut Cur<'_>) -> M<PathAssign> {
        let path = self.path(cur)?;
        let merge = if self.eat_seq(cur, &self.operators.eq) {
            None
        } else {
            let found = self
                .operators
                .merges
                .iter()
                .find(|(toks, _)| self.eat_seq(cur, toks));
            let Some((_, kind)) = found else {
                return cur.fail(format!(
                    "`{}` ke baad `{}` ya merge operator",
                    path.text(&self.path_sep_text),
                    describe(&self.operators.eq)
                ));
            };
            Some(*kind)
        };
        let value = self.literal(cur)?;
        Ok(PathAssign { path, merge, value })
    }

    // Projection ki list: sab seedhe naam hon to purana `Columns`, warna `Paths`.
    fn projection(&self, cur: &mut Cur<'_>) -> M<Projection> {
        let paths = self.list(cur, Self::path)?;
        let plain: Option<Vec<String>> = paths
            .iter()
            .map(|p| p.as_column().map(str::to_string))
            .collect();
        Ok(match plain {
            Some(cols) => Projection::Columns(cols),
            None => Projection::Paths(
                paths
                    .into_iter()
                    .map(|path| PathColumn {
                        name: path.text(&self.path_sep_text),
                        path,
                    })
                    .collect(),
            ),
        })
    }

    fn list<T>(
        &self,
        cur: &mut Cur<'_>,
        mut one: impl FnMut(&Self, &mut Cur<'_>) -> M<T>,
    ) -> M<Vec<T>> {
        let mut v = vec![one(self, cur)?];
        while matches!(cur.peek(), Some(Tok::Sym(s)) if s == ",") {
            cur.pos += 1;
            v.push(one(self, cur)?);
        }
        Ok(v)
    }

    // Agla token param marker ho to use khao aur uski value do. `Ok(None)` = marker nahi.
    fn param(&self, cur: &mut Cur<'_>) -> M<Option<Datum>> {
        let Some(marker) = &self.param else {
            return Ok(None);
        };
        if !cur.peek().is_some_and(|t| self.tok_eq(t, marker)) {
            return Ok(None);
        }
        let value = match cur.binding {
            Binding::None => {
                return cur.fail("value (param marker sirf Prepare / params ke saath)")
            }
            Binding::Check => Datum::Null,
            Binding::Values(first, values) => {
                // Index = statement mein is se pehle ke markers (backtracking se asar nahi padta).
                let before = cur.toks[..cur.pos]
                    .iter()
                    .filter(|t| self.tok_eq(&t.tok, marker))
                    .count();
                match values.get(first + before) {
                    Some(v) => v.clone(),
                    None => return cur.fail("param ki value"),
                }
            }
        };
        cur.pos += 1;
        Ok(Some(value))
    }

    fn literal(&self, cur: &mut Cur<'_>) -> M<Datum> {
        if let Some(v) = self.param(cur)? {
            return Ok(v);
        }
        match cur.peek() {
            Some(Tok::Int(i)) => {
                cur.pos += 1;
                Ok(Datum::Int(*i))
            }
            Some(Tok::Float(f)) => {
                cur.pos += 1;
                Ok(Datum::Float(*f))
            }
            Some(Tok::Str(s)) => {
                cur.pos += 1;
                Ok(Datum::Text(s.clone()))
            }
            // Vector literal `[1, 2.5]`: row/assignment/filter mein vector column ke liye.
            Some(Tok::Sym(b)) if b == "[" => Ok(Datum::Vector(self.vector(cur)?)),
            _ => {
                if self.eat_seq(cur, &self.literals.true_) {
                    Ok(Datum::Bool(true))
                } else if self.eat_seq(cur, &self.literals.false_) {
                    Ok(Datum::Bool(false))
                } else if self.eat_seq(cur, &self.literals.null) {
                    Ok(Datum::Null)
                } else {
                    cur.fail("value (number, 'string', ya true/false/null ka word)")
                }
            }
        }
    }

    // `int` slot (k, limit, ...): number ya int param.
    fn int(&self, cur: &mut Cur<'_>) -> M<i64> {
        match self.param(cur)? {
            Some(Datum::Int(i)) => Ok(i),
            Some(Datum::Null) if matches!(cur.binding, Binding::Check) => Ok(0),
            Some(_) => {
                cur.pos -= 1;
                cur.fail("poora number (int param)")
            }
            None => self.int_literal(cur),
        }
    }

    // Sirf likha hua number (schema jaise vector ka dim param nahi ho sakta).
    fn int_literal(&self, cur: &mut Cur<'_>) -> M<i64> {
        match cur.peek() {
            Some(Tok::Int(i)) => {
                cur.pos += 1;
                Ok(*i)
            }
            _ => cur.fail("poora number"),
        }
    }

    fn coldef(&self, cur: &mut Cur<'_>) -> M<ColumnDef> {
        let name = self.ident(cur)?;
        let t = &self.types;
        let ty = if self.eat_seq(cur, &t.int) {
            ColType::Int
        } else if self.eat_seq(cur, &t.float) {
            ColType::Float
        } else if self.eat_seq(cur, &t.text) {
            ColType::Text
        } else if self.eat_seq(cur, &t.bool) {
            ColType::Bool
        } else if self.eat_seq(cur, &t.bytes) {
            ColType::Bytes
        } else if self.eat_seq(cur, &t.json) {
            ColType::Json
        } else if self.eat_seq(cur, &t.vector) {
            self.expect_seq(cur, &[Tok::Sym("(".into())])?;
            let dim = self.int_literal(cur)?;
            let dim = u16::try_from(dim).ok().filter(|d| *d > 0).ok_or(Fail {
                pos: cur.pos.saturating_sub(1),
                expected: "vector ka dim 1..=65535".into(),
            })?;
            self.expect_seq(cur, &[Tok::Sym(")".into())])?;
            ColType::Vector { dim }
        } else {
            return cur.fail(format!("`{name}` ka type word"));
        };
        let nullable = self.eat_seq(cur, &t.nullable);
        Ok(ColumnDef { name, ty, nullable })
    }

    // Vector slot: `[ .. ]` ya poora vector ek param mein (binary, text parse nahi).
    fn vector(&self, cur: &mut Cur<'_>) -> M<Vec<f32>> {
        match self.param(cur)? {
            Some(Datum::Vector(v)) => return Ok(v),
            Some(Datum::Null) if matches!(cur.binding, Binding::Check) => return Ok(Vec::new()),
            Some(_) => {
                cur.pos -= 1;
                return cur.fail("vector param");
            }
            None => {}
        }
        self.expect_seq(cur, &[Tok::Sym("[".into())])?;
        let v = self.list(cur, |_, c| match c.peek() {
            Some(Tok::Int(i)) => {
                c.pos += 1;
                Ok(*i as f32)
            }
            Some(Tok::Float(f)) => {
                c.pos += 1;
                Ok(*f as f32)
            }
            _ => c.fail("vector ka number"),
        })?;
        self.expect_seq(cur, &[Tok::Sym("]".into())])?;
        Ok(v)
    }

    // ---- expression: not > and > or
    fn expr(&self, cur: &mut Cur<'_>) -> M<Expr> {
        let mut left = self.and_expr(cur)?;
        let mut depth = cur.depth;
        while self.eat_seq(cur, &self.operators.or) {
            let right = self.and_expr(cur)?;
            depth = depth.max(cur.depth) + 1;
            Self::check_depth(cur, depth)?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        cur.depth = depth;
        Ok(left)
    }
    fn and_expr(&self, cur: &mut Cur<'_>) -> M<Expr> {
        let mut left = self.not_expr(cur)?;
        let mut depth = cur.depth;
        while self.eat_seq(cur, &self.operators.and) {
            let right = self.not_expr(cur)?;
            depth = depth.max(cur.depth) + 1;
            Self::check_depth(cur, depth)?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        cur.depth = depth;
        Ok(left)
    }
    fn not_expr(&self, cur: &mut Cur<'_>) -> M<Expr> {
        if self.eat_seq(cur, &self.operators.not) {
            // Parser recursion bhi gini jaati hai (tree banne se PEHLE hi 100k `not` stack khaa jaate).
            Self::enter(cur)?;
            let inner = self.not_expr(cur);
            cur.nest -= 1;
            let inner = inner?;
            cur.depth += 1;
            Self::check_depth(cur, cur.depth)?;
            return Ok(Expr::Not(Box::new(inner)));
        }
        self.primary(cur)
    }
    // Recursion mein ek level andar: seema paar ho to error.
    fn enter(cur: &mut Cur<'_>) -> M<()> {
        cur.nest += 1;
        if cur.nest > crate::MAX_EXPR_DEPTH {
            return cur.fail(format!(
                "expression bahut gehra (adhiktam {} level)",
                crate::MAX_EXPR_DEPTH
            ));
        }
        Ok(())
    }
    // Tree ki gehrai seema ke andar?
    fn check_depth(cur: &Cur<'_>, depth: usize) -> M<()> {
        if depth > crate::MAX_EXPR_DEPTH {
            return cur.fail(format!(
                "expression bahut gehra (adhiktam {} level)",
                crate::MAX_EXPR_DEPTH
            ));
        }
        Ok(())
    }
    fn primary(&self, cur: &mut Cur<'_>) -> M<Expr> {
        if self.eat_seq(cur, &[Tok::Sym("(".into())]) {
            Self::enter(cur)?;
            let e = self.expr(cur);
            cur.nest -= 1;
            let e = e?;
            self.expect_seq(cur, &[Tok::Sym(")".into())])?;
            return Ok(e);
        }
        let path = self.path(cur)?;
        cur.depth = 1;
        if self.eat_opt(cur, &self.operators.exists) {
            return Ok(Expr::Exists { path });
        }
        if self.eat_opt(cur, &self.operators.contains) {
            let value = self.literal(cur)?;
            return Ok(Expr::Contains { path, value });
        }
        // Seedha column = purana `Cmp` (planner aur Raft encoding wahi); nested = `PathCmp`.
        let side = |op, value| match path.as_column() {
            Some(col) => Expr::Cmp {
                col: col.to_string(),
                op,
                value,
            },
            None => Expr::PathCmp {
                path: path.clone(),
                op,
                value,
            },
        };
        if self.eat_opt(cur, &self.operators.between) {
            // `col between a and b` = `col >= a and col <= b` (beech wala word language ka `and` hi hai)
            let low = self.literal(cur)?;
            self.expect_seq(cur, &self.operators.and)?;
            let high = self.literal(cur)?;
            cur.depth = 2;
            return Ok(Expr::And(
                Box::new(side(CmpOp::Ge, low)),
                Box::new(side(CmpOp::Le, high)),
            ));
        }
        // le/ge pehle: agar `<=` wala word `<` se shuru hota ho to bhi lamba wala jeete
        let op = if self.eat_opt(cur, &self.operators.le) {
            CmpOp::Le
        } else if self.eat_opt(cur, &self.operators.ge) {
            CmpOp::Ge
        } else if self.eat_seq(cur, &self.operators.eq) {
            CmpOp::Eq
        } else if self.eat_seq(cur, &self.operators.lt) {
            CmpOp::Lt
        } else if self.eat_seq(cur, &self.operators.gt) {
            CmpOp::Gt
        } else {
            let name = path.text(&self.path_sep_text);
            return cur.fail(format!("`{name}` ke baad tulna ka operator"));
        };
        let value = self.literal(cur)?;
        Ok(side(op, value))
    }

    // Optional word (language mein na ho to kabhi match nahi).
    fn eat_opt(&self, cur: &mut Cur<'_>, seq: &Option<Vec<Tok>>) -> bool {
        seq.as_ref().is_some_and(|s| self.eat_seq(cur, s))
    }

    // `naam [asc|desc]`: order by aur index columns ke liye.
    fn order_key(&self, cur: &mut Cur<'_>) -> M<OrderKey> {
        let col = self.ident(cur)?;
        let desc = !self.eat_opt(cur, &self.asc) && self.eat_opt(cur, &self.desc);
        Ok(OrderKey { col, desc })
    }

    fn slot(&self, kind: SlotKind, cmd: &Command, cur: &mut Cur<'_>) -> M<Value> {
        Ok(match kind {
            SlotKind::Ident => Value::Ident(self.ident(cur)?),
            SlotKind::IdentList => Value::IdentList(self.list(cur, Self::ident)?),
            SlotKind::Literal => Value::Literal(self.literal(cur)?),
            SlotKind::RowList => Value::Rows(self.list(cur, |s, c| {
                s.expect_seq(c, &[Tok::Sym("(".into())])?;
                let row = s.list(c, Self::literal)?;
                s.expect_seq(c, &[Tok::Sym(")".into())])?;
                Ok(row)
            })?),
            SlotKind::ColDefs => Value::ColDefs(self.list(cur, Self::coldef)?),
            SlotKind::Expr => Value::Expr(self.expr(cur)?),
            SlotKind::Vector => Value::Vector(self.vector(cur)?),
            SlotKind::Int => Value::Int(self.int(cur)?),
            SlotKind::OrderList => Value::Order(self.list(cur, Self::order_key)?),
            SlotKind::Path => Value::Path(self.path(cur)?),
            SlotKind::Statement => Value::Statement(Box::new(self.statement(cur)?)),
            SlotKind::Projection => match &self.star {
                Some(star) if self.eat_seq(cur, star) => Value::Projection(Projection::All),
                _ => Value::Projection(self.projection(cur)?),
            },
            SlotKind::Assignments => Value::Assignments(self.list(cur, Self::assignment)?),
            SlotKind::Level if cmd.kind == OpKind::SetConflictMode => {
                for (toks, mode) in &cmd.modes {
                    if self.eat_seq(cur, toks) {
                        return Ok(Value::Mode(*mode));
                    }
                }
                let all: Vec<String> = cmd
                    .modes
                    .iter()
                    .map(|(t, _)| format!("`{}`", describe(t)))
                    .collect();
                return cur.fail(format!("conflict mode ({})", all.join(" ya ")));
            }
            SlotKind::Level => {
                for (toks, level) in &cmd.levels {
                    if self.eat_seq(cur, toks) {
                        return Ok(Value::Level(*level));
                    }
                }
                let all: Vec<String> = cmd
                    .levels
                    .iter()
                    .map(|(t, _)| format!("`{}`", describe(t)))
                    .collect();
                return cur.fail(format!("consistency level ({})", all.join(" ya ")));
            }
            SlotKind::Durability => {
                // Language file ke words mein se jo mile.
                for (toks, level) in &cmd.durability_levels {
                    if self.eat_seq(cur, toks) {
                        return Ok(Value::Durability(*level));
                    }
                }
                let all: Vec<String> = cmd
                    .durability_levels
                    .iter()
                    .map(|(t, _)| format!("`{}`", describe(t)))
                    .collect();
                return cur.fail(format!("durability level ({})", all.join(" ya ")));
            }
            SlotKind::Compaction => {
                for (toks, strategy) in &cmd.strategies {
                    if self.eat_seq(cur, toks) {
                        return Ok(Value::Compaction(*strategy));
                    }
                }
                let all: Vec<String> = cmd
                    .strategies
                    .iter()
                    .map(|(t, _)| format!("`{}`", describe(t)))
                    .collect();
                return cur.fail(format!("compaction strategy ({})", all.join(" ya ")));
            }
        })
    }

    // Explain ke andar ka statement: baaki bache saare tokens. Sirf read commands (fetch / nearest), to explain kabhi
    // kuch badalta nahi aur khud ke andar bhi nahi aata.
    fn statement(&self, cur: &mut Cur<'_>) -> M<Op> {
        // prefix mein sirf keywords hain (param nahi), to params ki ginti slice par bhi sahi rehti hai
        let rest = cur.toks.get(cur.pos..).unwrap_or_default();
        let mut found = None;
        let mut furthest: Option<Fail> = None;
        for cmd in &self.commands {
            if !matches!(cmd.kind, OpKind::Fetch | OpKind::Nearest) {
                continue;
            }
            match self.match_command(cmd, rest, cur.binding) {
                Ok(caps) if found.is_none() => found = Some((cmd, caps)),
                Ok(_) => return cur.fail("ek hi matlab wala statement"),
                Err(f) => {
                    if furthest.as_ref().is_none_or(|b| f.pos > b.pos) {
                        furthest = Some(f);
                    }
                }
            }
        }
        let Some((cmd, caps)) = found else {
            let inner = furthest.unwrap_or(Fail {
                pos: 0,
                expected: "read statement".into(),
            });
            return Err(Fail {
                pos: cur.pos + inner.pos,
                expected: inner.expected,
            });
        };
        let op = self.build_op(cmd, caps).map_err(|expected| Fail {
            pos: cur.pos,
            expected,
        })?;
        cur.pos = cur.toks.len();
        Ok(op)
    }

    fn match_nodes(
        &self,
        cmd: &Command,
        nodes: &[Node],
        cur: &mut Cur<'_>,
        caps: &mut HashMap<String, Value>,
    ) -> M<()> {
        for node in nodes {
            match node {
                Node::Lit(t) => self.expect_seq(cur, t)?,
                Node::Slot { name, kind } => {
                    let v = self.slot(*kind, cmd, cur)?;
                    caps.insert(name.clone(), v);
                }
                Node::Opt(group) => {
                    let (save_pos, saved) = (cur.pos, caps.clone());
                    // Group literal se shuru ho to: literal mila = committed (aage ki galti error hai, chup-chaap skip nahi).
                    let committed_on_lit = matches!(group.first(), Some(Node::Lit(_)));
                    let r = if committed_on_lit {
                        let Some(Node::Lit(first)) = group.first() else {
                            continue;
                        };
                        if self.eat_seq(cur, first) {
                            self.match_nodes(cmd, &group[1..], cur, caps)
                        } else {
                            cur.pos = save_pos;
                            continue;
                        }
                    } else {
                        self.match_nodes(cmd, group, cur, caps)
                    };
                    if let Err(e) = r {
                        if committed_on_lit {
                            return Err(e);
                        }
                        cur.pos = save_pos;
                        *caps = saved;
                    }
                }
            }
        }
        Ok(())
    }

    // Ek command ko poore statement par lagao.
    fn match_command(
        &self,
        cmd: &Command,
        toks: &[Spanned],
        binding: Binding<'_>,
    ) -> M<HashMap<String, Value>> {
        let mut cur = Cur {
            toks,
            pos: 0,
            nest: 0,
            depth: 0,
            binding,
        };
        let mut caps = HashMap::new();
        self.match_nodes(cmd, &cmd.nodes, &mut cur, &mut caps)?;
        if cur.pos != toks.len() {
            return cur.fail("statement ka ant (ya aur kuch nahi)");
        }
        Ok(caps)
    }

    fn fail_to_error(toks: &[Spanned], f: Fail, end_hint: (usize, usize)) -> LangError {
        let (line, col) = toks.get(f.pos).map_or(end_hint, |t| (t.line, t.col));
        let got = toks.get(f.pos).map_or("statement ka ant".to_string(), |t| {
            format!("`{}`", describe(std::slice::from_ref(&t.tok)))
        });
        LangError::Parse {
            line,
            col,
            msg: format!("{} chahiye tha, {got} mila", f.expected),
        }
    }

    fn finish_op(
        &self,
        cmd: &Command,
        caps: HashMap<String, Value>,
        toks: &[Spanned],
        end_hint: (usize, usize),
    ) -> Result<Op> {
        self.build_op(cmd, caps).map_err(|m| LangError::Parse {
            line: toks.first().map_or(end_hint.0, |t| t.line),
            col: toks.first().map_or(end_hint.1, |t| t.col),
            msg: m,
        })
    }

    // Ek statement ke tokens par saare commands try karo: jeetne wale ka index aur uske slots.
    fn pick_command(
        &self,
        toks: &[Spanned],
        end_hint: (usize, usize),
        binding: Binding<'_>,
    ) -> Result<(usize, HashMap<String, Value>)> {
        let mut winners: Vec<(usize, HashMap<String, Value>)> = Vec::new();
        let mut furthest: Option<Fail> = None;
        for (i, cmd) in self.commands.iter().enumerate() {
            match self.match_command(cmd, toks, binding) {
                Ok(caps) => winners.push((i, caps)),
                Err(f) => {
                    if furthest.as_ref().is_none_or(|b| f.pos > b.pos) {
                        furthest = Some(f);
                    }
                }
            }
        }
        match winners.len() {
            1 => Ok(winners.remove(0)),
            0 => {
                let f = furthest.unwrap_or(Fail {
                    pos: 0,
                    expected: "koi command".into(),
                });
                Err(Self::fail_to_error(toks, f, end_hint))
            }
            _ => Err(LangError::Ambiguous(
                winners
                    .iter()
                    .map(|(i, _)| self.commands[*i].name.clone())
                    .collect(),
            )),
        }
    }

    fn build_op(
        &self,
        cmd: &Command,
        mut caps: HashMap<String, Value>,
    ) -> std::result::Result<Op, String> {
        fn ident(
            caps: &mut HashMap<String, Value>,
            k: &str,
        ) -> std::result::Result<String, String> {
            match caps.remove(k) {
                Some(Value::Ident(s)) => Ok(s),
                _ => Err(format!("slot `{k}` nahi mila")),
            }
        }
        fn list(caps: &mut HashMap<String, Value>, k: &str) -> Vec<String> {
            match caps.remove(k) {
                Some(Value::IdentList(v)) => v,
                _ => Vec::new(),
            }
        }
        fn expr(caps: &mut HashMap<String, Value>, k: &str) -> Option<Expr> {
            match caps.remove(k) {
                Some(Value::Expr(e)) => Some(e),
                _ => None,
            }
        }
        fn uint(
            caps: &mut HashMap<String, Value>,
            k: &str,
        ) -> std::result::Result<Option<usize>, String> {
            match caps.remove(k) {
                Some(Value::Int(i)) => usize::try_from(i)
                    .map(Some)
                    .map_err(|_| format!("`{k}` negative nahi ho sakta")),
                _ => Ok(None),
            }
        }
        // Node id: negative nahi ho sakta (u64).
        fn node_id(caps: &mut HashMap<String, Value>, k: &str) -> std::result::Result<u64, String> {
            match caps.remove(k) {
                Some(Value::Int(i)) => {
                    u64::try_from(i).map_err(|_| format!("`{k}` negative nahi ho sakta"))
                }
                _ => Err(format!("slot `{k}` nahi mila")),
            }
        }
        fn bytes(
            caps: &mut HashMap<String, Value>,
            k: &str,
        ) -> std::result::Result<Vec<u8>, String> {
            match caps.remove(k) {
                Some(Value::Literal(Datum::Text(s))) => Ok(s.into_bytes()),
                Some(Value::Literal(Datum::Bytes(b))) => Ok(b), // sirf param se aa sakta hai
                Some(Value::Literal(_)) => Err(format!("`{k}` string hona chahiye")),
                _ => Err(format!("slot `{k}` nahi mila")),
            }
        }
        // Optional TTL slot (Day 51): likha ho to 1 ya zyada seconds.
        fn ttl_slot(caps: &mut HashMap<String, Value>) -> std::result::Result<Option<u64>, String> {
            match caps.remove("ttl") {
                Some(Value::Int(n)) => u64::try_from(n)
                    .ok()
                    .filter(|&n| n > 0)
                    .map(Some)
                    .ok_or_else(|| "ttl 1 ya zyada seconds".to_string()),
                _ => Ok(None),
            }
        }
        let c = &mut caps;
        Ok(match cmd.kind {
            OpKind::CreateTable => {
                // `cols` optional: document collection schemaless hoti hai.
                let cols = match c.remove("cols") {
                    Some(Value::ColDefs(v)) => v,
                    _ => Vec::new(),
                };
                let keys = KeySpec {
                    primary: list(c, "keys"),
                    partition: list(c, "partition"),
                    clustering: list(c, "clustering"),
                };
                // Window sirf time-window strategy ke saath; akela ya galat strategy par saaf error.
                let window = match c.remove("window") {
                    Some(Value::Int(n)) => Some(
                        u64::try_from(n)
                            .ok()
                            .filter(|&n| n > 0)
                            .ok_or_else(|| "compaction window 1 ya zyada seconds".to_string())?,
                    ),
                    _ => None,
                };
                let compaction = match (c.remove("compaction"), window) {
                    (Some(Value::Compaction(CompactionStrategy::TimeWindow { .. })), w) => {
                        Some(CompactionStrategy::TimeWindow {
                            window_secs: w.unwrap_or(0),
                        })
                    }
                    (Some(Value::Compaction(s)), None) => Some(s),
                    (None, None) => None,
                    _ => {
                        return Err(
                            "compaction window sirf time-window strategy ke saath".to_string()
                        )
                    }
                };
                Op::CreateTable {
                    default_ttl: ttl_slot(c)?,
                    compaction,
                    name: ident(c, "name")?,
                    model: cmd.model,
                    cols,
                    keys,
                    // Optional slot: na likha ho to table ka apna level nahi.
                    durability: match c.remove("durability") {
                        Some(Value::Durability(d)) => Some(d),
                        _ => None,
                    },
                }
            }
            OpKind::Analyze => Op::Analyze {
                table: ident(c, "table")?,
            },
            OpKind::Explain => match c.remove("stmt") {
                Some(Value::Statement(op)) => Op::Explain(op),
                _ => return Err("slot `stmt` nahi mila".into()),
            },
            OpKind::DropTable => Op::DropTable {
                name: ident(c, "name")?,
            },
            // Inverted index: column nahi, poora path (column / field executor tay karta hai).
            OpKind::CreateIndex if cmd.inverted => Op::CreateIndex {
                table: ident(c, "table")?,
                col: String::new(),
                kind: IndexKind::Inverted {
                    path: match c.remove("path") {
                        Some(Value::Path(p)) => Some(p),
                        _ => None,
                    },
                },
            },
            OpKind::CreateIndex => {
                // `cols` list ho to pehla column `col`, baaki kind mein
                let (col, first_desc, more) = match c.remove("cols") {
                    Some(Value::Order(mut keys)) if !keys.is_empty() => {
                        let first = keys.remove(0);
                        (first.col, first.desc, keys)
                    }
                    _ => (ident(c, "col")?, false, Vec::new()),
                };
                let kind = if cmd.hnsw {
                    IndexKind::Hnsw {
                        m: uint(c, "m")?,
                        ef: uint(c, "ef")?,
                    }
                } else if first_desc || cmd.unique || !more.is_empty() {
                    IndexKind::Ordered {
                        first_desc,
                        more,
                        unique: cmd.unique,
                    }
                } else {
                    // seedha single ascending index: pehle jaisa hi Op
                    IndexKind::Secondary
                };
                Op::CreateIndex {
                    table: ident(c, "table")?,
                    col,
                    kind,
                }
            }
            OpKind::Insert => {
                let rows = match c.remove("rows") {
                    Some(Value::Rows(r)) => r,
                    _ => return Err("slot `rows` nahi mila".into()),
                };
                let cols = list(c, "cols");
                if let Some(bad) = rows.iter().position(|r| r.len() != cols.len()) {
                    return Err(format!(
                        "row {} mein {} values hain, {} columns diye",
                        bad + 1,
                        rows[bad].len(),
                        cols.len()
                    ));
                }
                Op::Insert {
                    table: ident(c, "table")?,
                    cols,
                    rows,
                    ttl: ttl_slot(c)?,
                }
            }
            OpKind::Fetch => {
                let cols = match c.remove("cols") {
                    Some(Value::Projection(p)) => p,
                    _ => return Err("slot `cols` nahi mila".into()),
                };
                Op::Fetch {
                    table: ident(c, "table")?,
                    cols,
                    filter: expr(c, "filter"),
                    limit: uint(c, "limit")?,
                    order: match c.remove("order") {
                        Some(Value::Order(v)) => v,
                        _ => Vec::new(),
                    },
                }
            }
            OpKind::Remove => Op::Remove {
                table: ident(c, "table")?,
                filter: expr(c, "filter").ok_or("slot `filter` nahi mila")?,
            },
            OpKind::Modify => {
                let set = match c.remove("set") {
                    Some(Value::Assignments(v)) => v,
                    _ => return Err("slot `set` nahi mila".into()),
                };
                let table = ident(c, "table")?;
                let filter = expr(c, "filter").ok_or("slot `filter` nahi mila")?;
                // Koi nested path nahi to purane `Modify` / `Merge` hi (Raft log aur behaviour wahi).
                let plain: Option<Vec<String>> = set
                    .iter()
                    .map(|a| a.path.as_column().map(str::to_string))
                    .collect();
                match plain {
                    None => Op::Update { table, set, filter },
                    Some(cols) if set.iter().all(|a| a.merge.is_none()) => Op::Modify {
                        table,
                        set: cols
                            .into_iter()
                            .zip(set)
                            .map(|(c, a)| (c, a.value))
                            .collect(),
                        filter,
                    },
                    Some(cols) => Op::Merge {
                        table,
                        set: cols
                            .into_iter()
                            .zip(set)
                            .map(|(c, a)| (c, a.merge, a.value))
                            .collect(),
                        filter,
                    },
                }
            }
            OpKind::Nearest => {
                let query = match c.remove("query") {
                    Some(Value::Vector(v)) => v,
                    _ => return Err("slot `query` nahi mila".into()),
                };
                let k = uint(c, "k")?.ok_or("slot `k` nahi mila")?;
                Op::Nearest {
                    table: ident(c, "table")?,
                    col: ident(c, "col")?,
                    query,
                    k,
                    filter: expr(c, "filter"),
                }
            }
            OpKind::PutKv => Op::PutKv {
                key: bytes(c, "key")?,
                value: bytes(c, "value")?,
            },
            OpKind::GetKv => Op::GetKv {
                key: bytes(c, "key")?,
            },
            OpKind::Begin => Op::Begin,
            OpKind::Commit => Op::Commit,
            OpKind::Rollback => Op::Rollback,
            OpKind::SetConsistency => match c.remove("level") {
                Some(Value::Level(l)) => Op::SetConsistency(l),
                _ => return Err("slot `level` nahi mila".into()),
            },
            OpKind::SetDurability => match c.remove("level") {
                Some(Value::Durability(d)) => Op::SetDurability(d),
                _ => return Err("slot `level` nahi mila".into()),
            },
            OpKind::AdminAddNode => Op::AdminAddNode {
                id: node_id(c, "id")?,
                addr: match c.remove("addr") {
                    Some(Value::Literal(Datum::Text(s))) => s,
                    _ => return Err("slot `addr` string hona chahiye".into()),
                },
            },
            OpKind::AdminRemoveNode => Op::AdminRemoveNode {
                id: node_id(c, "id")?,
            },
            OpKind::AdminStatus => Op::AdminStatus,
            OpKind::ShowMemory => Op::ShowMemory,
            OpKind::SetConflictMode => Op::SetConflictMode {
                table: ident(c, "table")?,
                mode: match c.remove("mode") {
                    Some(Value::Mode(m)) => m,
                    _ => return Err("slot `mode` nahi mila".into()),
                },
            },
            OpKind::ShowConflicts => Op::ShowConflicts,
            OpKind::LockRows => {
                let cols = match c.remove("cols") {
                    Some(Value::Projection(p)) => p,
                    _ => return Err("slot `cols` nahi mila".into()),
                };
                Op::LockRows {
                    table: ident(c, "table")?,
                    cols,
                    filter: expr(c, "filter"),
                    limit: uint(c, "limit")?,
                }
            }
        })
    }

    /// Text mein **ek** statement parse karo (ant ka terminator ho to theek, na ho to bhi).
    pub fn parse(&self, text: &str) -> Result<Op> {
        let mut ops = self.parse_script(text)?;
        match ops.len() {
            1 => Ok(ops.remove(0)),
            0 => Err(LangError::Parse {
                line: 1,
                col: 1,
                msg: "khaali statement".into(),
            }),
            n => Err(LangError::Parse {
                line: 1,
                col: 1,
                msg: format!("{n} statements mile, ek chahiye (`parse_script` use karo)"),
            }),
        }
    }

    // Text ko tokens mein, aur end position (error ke liye).
    fn lex_script(&self, text: &str) -> Result<(Vec<Spanned>, (usize, usize))> {
        // Bahut bada text lex hone se pehle hi mana (memory/time).
        if text.len() > crate::MAX_SCRIPT_BYTES {
            return Err(LangError::Parse {
                line: 1,
                col: 1,
                msg: format!(
                    "text bahut bada hai ({} bytes, adhiktam {})",
                    text.len(),
                    crate::MAX_SCRIPT_BYTES
                ),
            });
        }
        let toks = self.lexer.lex(text)?;
        let end_pos = toks.last().map_or((1, 1), |t| (t.line, t.col));
        Ok((toks, end_pos))
    }

    /// Text ke saare statements (statement_end se alag), khaali wale chhod kar.
    pub fn parse_script(&self, text: &str) -> Result<Vec<Op>> {
        let (toks, end_pos) = self.lex_script(text)?;
        let mut ops = Vec::new();
        for stmt in toks.split(|t| t.tok == self.statement_end) {
            if stmt.is_empty() {
                continue;
            }
            let (i, caps) = self.pick_command(stmt, end_pos, Binding::None)?;
            ops.push(self.finish_op(&self.commands[i], caps, stmt, end_pos)?);
        }
        Ok(ops)
    }

    /// Script ko tayyar karo: lex aur har statement ka command ek hi baar. Values ki jagah `[meta] param` wala token.
    /// Syntax galti yahin milti hai; value ki kism (aur column/value ginti) `bind` par.
    pub fn prepare(&self, text: &str) -> Result<Prepared> {
        let (toks, end_pos) = self.lex_script(text)?;
        let mut stmts = Vec::new();
        let mut params = 0;
        for stmt in toks.split(|t| t.tok == self.statement_end) {
            if stmt.is_empty() {
                continue;
            }
            let (cmd, _) = self.pick_command(stmt, end_pos, Binding::Check)?;
            stmts.push(PreparedStmt {
                toks: stmt.to_vec(),
                cmd,
                first_param: params,
            });
            if let Some(marker) = &self.param {
                params += stmt.iter().filter(|t| self.tok_eq(&t.tok, marker)).count();
            }
        }
        Ok(Prepared {
            stmts,
            params,
            end_pos,
        })
    }

    /// Values jod kar `Op` banao. Ginti barabar honi chahiye; NaN / infinity mana (text se bhi nahi likhe ja sakte).
    pub fn bind(&self, prepared: &Prepared, values: &[Datum]) -> Result<Vec<Op>> {
        let bad = |msg: String| LangError::Parse {
            line: 1,
            col: 1,
            msg,
        };
        if values.len() != prepared.params {
            return Err(bad(format!(
                "{} params chahiye, {} mile",
                prepared.params,
                values.len()
            )));
        }
        for (i, v) in values.iter().enumerate() {
            let finite = match v {
                Datum::Float(f) => f.is_finite(),
                Datum::Vector(v) => v.iter().all(|f| f.is_finite()),
                _ => true,
            };
            if !finite {
                return Err(bad(format!("param {}: NaN/infinity mana", i + 1)));
            }
        }
        let mut ops = Vec::with_capacity(prepared.stmts.len());
        for s in &prepared.stmts {
            let cmd = self
                .commands
                .get(s.cmd)
                .ok_or_else(|| bad("prepared statement doosri language ka hai".into()))?;
            let binding = Binding::Values(s.first_param, values);
            let caps = self
                .match_command(cmd, &s.toks, binding)
                .map_err(|f| Self::fail_to_error(&s.toks, f, prepared.end_pos))?;
            ops.push(self.finish_op(cmd, caps, &s.toks, prepared.end_pos)?);
        }
        Ok(ops)
    }
}
