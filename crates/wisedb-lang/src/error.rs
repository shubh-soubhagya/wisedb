//! Language layer ke errors.

use thiserror::Error;

/// Language file load karne ya text parse karne ke errors.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LangError {
    /// Language file valid TOML nahi, ya shape galat (koi section / key kam ya anjaana).
    #[error("language file galat hai: {0}")]
    Toml(String),
    /// Template mein `{{...}}` placeholders abhi bache hain: tumhe unki jagah apne words likhne hain.
    #[error("language template abhi bhara nahi gaya: {} placeholder(s) baaki: {}", .0.len(), .0.join(", "))]
    UnfilledTemplate(Vec<String>),
    /// Language file ka matlab galat hai (jaise pattern mein zaroori slot nahi).
    #[error("invalid language: {0}")]
    Invalid(String),
    /// Text ko tokens mein todte waqt galti.
    #[error("lex error at line {line}, column {col}: {msg}")]
    Lex {
        /// Line (1 se).
        line: usize,
        /// Column (1 se).
        col: usize,
        /// Kya galat hai.
        msg: String,
    },
    /// Statement kisi command se match nahi hua.
    #[error("parse error at line {line}, column {col}: {msg}")]
    Parse {
        /// Line (1 se).
        line: usize,
        /// Column (1 se).
        col: usize,
        /// Kya chahiye tha.
        msg: String,
    },
    /// Statement ek se zyada commands se poora match hota hai (language file mein patterns takrate hain).
    #[error("ambiguous: statement in commands se match hota hai: {0:?}")]
    Ambiguous(Vec<String>),
}

/// Language layer ka `Result`.
pub type Result<T> = std::result::Result<T, LangError>;
