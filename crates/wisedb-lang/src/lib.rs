//! WiseDB command layer: **language data hai, code nahi**.
//!
//! - [`Op`]: database kya kar sakta hai (fixed).
//! - [`Language`]: TOML file jo batati hai user kaise likhega (command words **tumhare** hain).
//! - Generic parser: `Language::parse(text) -> Op`. Isme koi keyword hard-coded nahi.

pub mod error;
pub mod language;
pub mod lexer;
pub mod op;
pub mod parser;
pub mod pattern;
pub mod prepared;

pub use error::{LangError, Result};
pub use language::Language;
pub use prepared::{Prepared, PreparedCache};
/// Expression (filter) ki adhiktam gehrai (Not / And / Or / bracket milakar). Isse zyada par parse error.
/// Wajah: gehre `Expr` ka recursive drop/eval stack overflow karta hai, aur `serde_json` (Raft log) ki apni recursion
/// limit 128 hai: parse ho jaaye par follower deserialize na kar paaye to cluster atak jaata.
pub const MAX_EXPR_DEPTH: usize = 64;
/// Ek script (request text) ki adhiktam lambai bytes mein. Isse bada text parse hone se pehle hi mana.
pub const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024;
pub use op::ReadCheck;
pub use op::{
    AggExpr, AggFn, AggItem, AggOrder, AggQuery, CmpOp, Consistency, Expr, IndexKind, KeySpec, Op,
    OrderKey, PathAssign, PathColumn, Projection,
};
