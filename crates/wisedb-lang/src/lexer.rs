//! Lexer: text -> tokens. Isme koi keyword hard-code nahi: "symbol" wo hai jo language file ke words mein se
//! alphanumeric nahi hai (jaise `==`, `+>`), baaki sab words hain. Sirf punctuation `( ) , . [ ]` fixed hai.

use crate::error::{LangError, Result};

/// Ek token.
#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    /// Shabd (letters/digits/`_`, kisi bhi script mein). Keyword ya naam: parser tay karta hai.
    Word(String),
    /// Quote wala string (`'..'` ya `".."`).
    Str(String),
    /// Poora number.
    Int(i64),
    /// Dashamlav number.
    Float(f64),
    /// Symbol (operator ya punctuation).
    Sym(String),
    /// Line ka ant (sirf tab jab statement_end newline ho).
    Newline,
}

/// Token + jagah (error messages ke liye).
#[derive(Clone, Debug)]
pub struct Spanned {
    /// Token.
    pub tok: Tok,
    /// Line (1 se).
    pub line: usize,
    /// Column (1 se).
    pub col: usize,
}

/// Fixed punctuation.
pub const PUNCT: [&str; 6] = ["(", ")", ",", ".", "[", "]"];

/// Lexer ka config (language se).
#[derive(Clone, Debug)]
pub struct Lexer {
    // Jaane-pehchane symbols, lambe pehle (longest match).
    symbols: Vec<String>,
    newline_token: bool,
    comment: Option<String>,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Lexer {
    /// `symbols`: language ke saare non-word strings (operators, statement end...). fixed punctuation apne aap judta hai.
    pub fn new(mut symbols: Vec<String>, newline_token: bool, comment: Option<String>) -> Self {
        for p in PUNCT.iter() {
            if !symbols.iter().any(|s| s == p) {
                symbols.push((*p).to_string());
            }
        }
        symbols.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
        symbols.dedup();
        Self {
            symbols,
            newline_token,
            comment,
        }
    }

    /// Text ko tokens mein todo.
    pub fn lex(&self, text: &str) -> Result<Vec<Spanned>> {
        let chars: Vec<char> = text.chars().collect();
        let (mut i, mut line, mut col) = (0usize, 1usize, 1usize);
        let mut out = Vec::new();
        let err = |line, col, msg: String| LangError::Lex { line, col, msg };
        // `n` chars aage badho (position track karte hue).
        macro_rules! advance {
            ($n:expr) => {
                for _ in 0..$n {
                    if chars[i] == '\n' {
                        line += 1;
                        col = 1;
                    } else {
                        col += 1;
                    }
                    i += 1;
                }
            };
        }
        while i < chars.len() {
            let c = chars[i];
            let (tl, tc) = (line, col);
            if c == '\n' {
                if self.newline_token {
                    out.push(Spanned {
                        tok: Tok::Newline,
                        line: tl,
                        col: tc,
                    });
                }
                advance!(1);
                continue;
            }
            if c.is_whitespace() {
                advance!(1);
                continue;
            }
            if let Some(cm) = &self.comment {
                let cm: Vec<char> = cm.chars().collect();
                if !cm.is_empty() && chars[i..].starts_with(&cm) {
                    while i < chars.len() && chars[i] != '\n' {
                        advance!(1);
                    }
                    continue;
                }
            }
            // String.
            if c == '\'' || c == '"' {
                let quote = c;
                let mut s = String::new();
                advance!(1);
                loop {
                    if i >= chars.len() {
                        return Err(err(tl, tc, "string band nahi hui".into()));
                    }
                    let ch = chars[i];
                    if ch == '\\'
                        && i + 1 < chars.len()
                        && (chars[i + 1] == quote || chars[i + 1] == '\\')
                    {
                        s.push(chars[i + 1]);
                        advance!(2);
                    } else if ch == quote {
                        advance!(1);
                        break;
                    } else {
                        s.push(ch);
                        advance!(1);
                    }
                }
                out.push(Spanned {
                    tok: Tok::Str(s),
                    line: tl,
                    col: tc,
                });
                continue;
            }
            // Lambe symbols (2+ chars) number se pehle: `->` jaisa operator `-` + `>` na ban jaye.
            let sym_len = |chars: &[char]| {
                self.symbols.iter().find(|s| {
                    let sc: Vec<char> = s.chars().collect();
                    chars.starts_with(&sc)
                })
            };
            let long_sym = sym_len(&chars[i..])
                .filter(|s| s.chars().count() >= 2)
                .cloned();
            if let Some(s) = long_sym {
                advance!(s.chars().count());
                out.push(Spanned {
                    tok: Tok::Sym(s),
                    line: tl,
                    col: tc,
                });
                continue;
            }
            // Number (negative bhi: `-` ke turant baad digit).
            let neg = c == '-' && chars.get(i + 1).is_some_and(char::is_ascii_digit);
            if c.is_ascii_digit() || neg {
                let start = i;
                advance!(1);
                while i < chars.len() && chars[i].is_ascii_digit() {
                    advance!(1);
                }
                let mut is_float = false;
                if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                    is_float = true;
                    advance!(1);
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        advance!(1);
                    }
                }
                // Number ke turant baad word-char (jaise `12abc`) galat hai.
                if i < chars.len() && is_word_char(chars[i]) {
                    return Err(err(tl, tc, "number ke baad turant akshar".into()));
                }
                let lit: String = chars[start..i].iter().collect();
                let tok = if is_float {
                    Tok::Float(
                        lit.parse()
                            .map_err(|_| err(tl, tc, format!("number `{lit}` galat")))?,
                    )
                } else {
                    Tok::Int(
                        lit.parse()
                            .map_err(|_| err(tl, tc, format!("number `{lit}` bahut bada")))?,
                    )
                };
                out.push(Spanned {
                    tok,
                    line: tl,
                    col: tc,
                });
                continue;
            }
            if is_word_char(c) {
                let start = i;
                while i < chars.len() && is_word_char(chars[i]) {
                    advance!(1);
                }
                out.push(Spanned {
                    tok: Tok::Word(chars[start..i].iter().collect()),
                    line: tl,
                    col: tc,
                });
                continue;
            }
            // Chhota symbol.
            if let Some(s) = sym_len(&chars[i..]).cloned() {
                advance!(s.chars().count());
                out.push(Spanned {
                    tok: Tok::Sym(s),
                    line: tl,
                    col: tc,
                });
                continue;
            }
            return Err(err(tl, tc, format!("anjaana akshar `{c}`")));
        }
        Ok(out)
    }
}
