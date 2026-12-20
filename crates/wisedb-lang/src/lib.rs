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

pub use error::{LangError, Result};
pub use language::Language;
pub use op::{CmpOp, Consistency, Expr, IndexKind, KeySpec, Op, Projection};
