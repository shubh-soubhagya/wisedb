//! Request se `Op` list: seedha text, ek-baar ka `text + params`, ya pehle se prepared `statement_id + params` (Day 37).
//! Params binary protobuf values hain: unhe kabhi text ki tarah parse nahi kiya jaata.

use wisedb_lang::{Language, Op, PreparedCache};

use crate::convert::param_from_pb;
use crate::pb::{self, ErrorCode};

/// Request mein statement kaise aaya.
#[derive(Clone, Debug, Default)]
pub struct StmtInput {
    /// Statement text (`statement_id` ho to khaali).
    pub text: String,
    /// `Prepare` se mila id (0 = nahi).
    pub statement_id: u64,
    /// Param values, markers ke order mein.
    pub params: Vec<pb::Value>,
}

/// Galti: message aur wire code.
pub type StmtError = (String, ErrorCode);

/// `input` ko chalane layak `Op`s mein badlo. `cache` is session ke prepared statements.
pub fn resolve(
    lang: &Language,
    cache: &mut PreparedCache,
    input: &StmtInput,
) -> Result<Vec<Op>, StmtError> {
    let invalid = |m: String| (m, ErrorCode::Invalid);
    if input.statement_id == 0 && input.params.is_empty() {
        return lang
            .parse_script(&input.text)
            .map_err(|e| invalid(e.to_string()));
    }
    let values = input
        .params
        .iter()
        .enumerate()
        .map(|(i, v)| param_from_pb(v).map_err(|e| invalid(format!("param {}: {e}", i + 1))))
        .collect::<Result<Vec<_>, _>>()?;
    let bound = if input.statement_id == 0 {
        lang.prepare(&input.text)
            .and_then(|p| lang.bind(&p, &values))
    } else {
        if !input.text.is_empty() {
            return Err(invalid("`text` aur `statement_id` saath nahi".into()));
        }
        let prepared = cache.get(input.statement_id).ok_or_else(|| {
            (
                "prepared statement nahi mila (hat gaya ho to dobara Prepare karo)".to_string(),
                ErrorCode::NotFound,
            )
        })?;
        lang.bind(&prepared, &values)
    };
    bound.map_err(|e| invalid(e.to_string()))
}
