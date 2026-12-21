//! Generic parser: language file ke patterns se text ko `Op` mein badalna. Koi keyword hard-coded nahi.
//!
//! Har statement ke liye saare commands try hote hain; jo poora match kare wo jeet-ta hai (ek se zyada = `Ambiguous`).
//! Koi match na ho to error us jagah ka batata hai jahan tak sabse door pahunche ("kya chahiye tha").

use std::collections::HashMap;

use wisedb_model::{ColType, ColumnDef, Datum};

use crate::error::{LangError, Result};
use crate::language::{Command, Language, OpKind};
use crate::lexer::{Spanned, Tok};
use crate::op::{CmpOp, Consistency, Expr, IndexKind, KeySpec, Op, Projection};
use crate::pattern::{Node, SlotKind};

// Slot se pakdi hui value.
#[derive(Clone, Debug)]
enum Value {
    Ident(String),
    IdentList(Vec<String>),
    Literal(Datum),
    Rows(Vec<Vec<Datum>>),
    ColDefs(Vec<ColumnDef>),
    Expr(Expr),
    Vector(Vec<f32>),
    Int(i64),
    Projection(Projection),
    Assignments(Vec<(String, Datum)>),
    Level(Consistency),
}

// Match fail: kahan (token index) aur kya chahiye tha.
#[derive(Debug, Clone)]
struct Fail {
    pos: usize,
    expected: String,
}

type M<T> = std::result::Result<T, Fail>;

struct Cur<'a> {
    toks: &'a [Spanned],
    pos: usize,
    // Parser ki apni recursion (NOT / bracket) abhi kitni gehri hai: stack overflow se bachne ke liye.
    nest: usize,
    // Abhi-abhi bane expression ke tree ki gehrai (har and/or/not +1, bracket +0).
    depth: usize,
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

    fn literal(&self, cur: &mut Cur<'_>) -> M<Datum> {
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

    fn int(&self, cur: &mut Cur<'_>) -> M<i64> {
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
            let dim = self.int(cur)?;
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

    fn vector(&self, cur: &mut Cur<'_>) -> M<Vec<f32>> {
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
        let col = self.ident(cur)?;
        cur.depth = 1;
        let op = if self.eat_seq(cur, &self.operators.eq) {
            CmpOp::Eq
        } else if self.eat_seq(cur, &self.operators.lt) {
            CmpOp::Lt
        } else if self.eat_seq(cur, &self.operators.gt) {
            CmpOp::Gt
        } else {
            return cur.fail(format!("`{col}` ke baad tulna ka operator"));
        };
        Ok(Expr::Cmp {
            col,
            op,
            value: self.literal(cur)?,
        })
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
            SlotKind::Projection => match &self.star {
                Some(star) if self.eat_seq(cur, star) => Value::Projection(Projection::All),
                _ => Value::Projection(Projection::Columns(self.list(cur, Self::ident)?)),
            },
            SlotKind::Assignments => Value::Assignments(self.list(cur, |s, c| {
                let col = s.ident(c)?;
                s.expect_seq(c, &s.operators.eq)?;
                Ok((col, s.literal(c)?))
            })?),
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
        })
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

    // Ek statement ke tokens par saare commands try karo.
    fn parse_statement(&self, toks: &[Spanned], end_hint: (usize, usize)) -> Result<Op> {
        let mut winners: Vec<(&Command, HashMap<String, Value>)> = Vec::new();
        let mut furthest: Option<Fail> = None;
        for cmd in &self.commands {
            let mut cur = Cur {
                toks,
                pos: 0,
                nest: 0,
                depth: 0,
            };
            let mut caps = HashMap::new();
            let r = self
                .match_nodes(cmd, &cmd.nodes, &mut cur, &mut caps)
                .and_then(|()| {
                    if cur.pos == toks.len() {
                        Ok(())
                    } else {
                        cur.fail("statement ka ant (ya aur kuch nahi)")
                    }
                });
            match r {
                Ok(()) => winners.push((cmd, caps)),
                Err(f) => {
                    if furthest.as_ref().is_none_or(|b| f.pos > b.pos) {
                        furthest = Some(f);
                    }
                }
            }
        }
        match winners.len() {
            1 => {
                let (cmd, caps) = winners.remove(0);
                self.build_op(cmd, caps).map_err(|m| LangError::Parse {
                    line: toks.first().map_or(end_hint.0, |t| t.line),
                    col: toks.first().map_or(end_hint.1, |t| t.col),
                    msg: m,
                })
            }
            0 => {
                let f = furthest.unwrap_or(Fail {
                    pos: 0,
                    expected: "koi command".into(),
                });
                let (line, col) = toks.get(f.pos).map_or(end_hint, |t| (t.line, t.col));
                let got = toks.get(f.pos).map_or("statement ka ant".to_string(), |t| {
                    format!("`{}`", describe(std::slice::from_ref(&t.tok)))
                });
                Err(LangError::Parse {
                    line,
                    col,
                    msg: format!("{} chahiye tha, {got} mila", f.expected),
                })
            }
            _ => Err(LangError::Ambiguous(
                winners.iter().map(|(c, _)| c.name.clone()).collect(),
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
                Some(Value::Literal(_)) => Err(format!("`{k}` string hona chahiye")),
                _ => Err(format!("slot `{k}` nahi mila")),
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
                Op::CreateTable {
                    name: ident(c, "name")?,
                    model: cmd.model,
                    cols,
                    keys,
                }
            }
            OpKind::DropTable => Op::DropTable {
                name: ident(c, "name")?,
            },
            OpKind::CreateIndex => {
                let kind = if cmd.hnsw {
                    IndexKind::Hnsw {
                        m: uint(c, "m")?,
                        ef: uint(c, "ef")?,
                    }
                } else {
                    IndexKind::Secondary
                };
                Op::CreateIndex {
                    table: ident(c, "table")?,
                    col: ident(c, "col")?,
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
                Op::Modify {
                    table: ident(c, "table")?,
                    set,
                    filter: expr(c, "filter").ok_or("slot `filter` nahi mila")?,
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

    /// Text ke saare statements (statement_end se alag), khaali wale chhod kar.
    pub fn parse_script(&self, text: &str) -> Result<Vec<Op>> {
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
        let mut ops = Vec::new();
        for stmt in toks.split(|t| t.tok == self.statement_end) {
            if stmt.is_empty() {
                continue;
            }
            ops.push(self.parse_statement(stmt, end_pos)?);
        }
        Ok(ops)
    }
}
