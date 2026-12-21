//! Shared-token auth: har RPC (`Execute` aur `Raft` dono) par `authorization: Bearer <token>` metadata.
//!
//! **Kyun:** pehle koi bhi network se judne wala data padh/badal sakta tha aur Raft RPC bhej kar cluster bigaad sakta tha.
//! Token ek file se aata hai (`--auth-token-file`), command line par nahi, taaki process list mein na dikhe.
//! **Limit:** token plaintext channel par chalta hai to sniff ho sakta hai; isliye TLS ke saath use karo (dekho `tls`).
//! Token ek hi hai (user/role nahi); peers aur clients wahi token use karte hain.

use std::path::Path;
use std::sync::Arc;

use tonic::metadata::MetadataValue;
use tonic::service::Interceptor;
use tonic::{Request, Status};

/// Token ki kam se kam lambai (chhota token guess ho jaata hai).
pub const MIN_TOKEN_LEN: usize = 16;

/// File se token padho (aage-peeche ka whitespace hata kar); bahut chhota ho to error.
pub fn read_token_file(path: &Path) -> Result<Arc<str>, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let token = raw.trim();
    if token.len() < MIN_TOKEN_LEN {
        return Err(format!(
            "{}: token kam se kam {MIN_TOKEN_LEN} characters ka chahiye",
            path.display()
        ));
    }
    Ok(token.into())
}

// Constant-time barabari: pehle galat byte par ruk jaane se time se token nahi nikalta. Lambai alag ho to seedha false
// (lambai ka andaaza lagna theek hai, MIN_TOKEN_LEN ke upar bhi random token mein itna hi leak hota hai).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Server ka interceptor: `None` = auth band (sab ko jaane do), `Some(token)` = sirf sahi token wale.
#[derive(Clone)]
pub struct AuthInterceptor {
    token: Option<Arc<str>>,
}

impl AuthInterceptor {
    /// Naya interceptor.
    pub fn new(token: Option<Arc<str>>) -> Self {
        Self { token }
    }
}

impl Interceptor for AuthInterceptor {
    fn call(&mut self, req: Request<()>) -> Result<Request<()>, Status> {
        let Some(token) = &self.token else {
            return Ok(req);
        };
        let given = req
            .metadata()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        match given {
            Some(g) if ct_eq(g.as_bytes(), token.as_bytes()) => Ok(req),
            // Wajah nahi batate (token galat hai ya header hi nahi): guess karne waale ko kuch nahi milta.
            _ => Err(Status::unauthenticated("auth fail")),
        }
    }
}

/// Client ki taraf: request par token ka header lagao (`None` = kuch nahi).
pub fn attach<T>(req: &mut Request<T>, token: Option<&str>) -> Result<(), String> {
    if let Some(t) = token {
        let v: MetadataValue<_> = format!("Bearer {t}")
            .parse()
            .map_err(|_| "token mein galat character (sirf printable ASCII)".to_string())?;
        req.metadata_mut().insert("authorization", v);
    }
    Ok(())
}

/// Admin token ka header naam (client port par admin commands ke liye: normal client token se alag).
pub const ADMIN_HEADER: &str = "x-admin-token";

/// Client ki taraf: admin token ka header lagao (`None` = kuch nahi).
pub fn attach_admin<T>(req: &mut Request<T>, token: Option<&str>) -> Result<(), String> {
    if let Some(t) = token {
        let v: MetadataValue<_> = t
            .parse()
            .map_err(|_| "admin token mein galat character (sirf printable ASCII)".to_string())?;
        req.metadata_mut().insert(ADMIN_HEADER, v);
    }
    Ok(())
}

/// Server ki taraf: request ke saath sahi admin token aaya? `expected = None` (server ke paas admin token hi nahi) to
/// kisi ko admin nahi maante: admin commands tab client port par band hain.
pub fn is_admin(meta: &tonic::metadata::MetadataMap, expected: Option<&str>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    meta.get(ADMIN_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|g| ct_eq(g.as_bytes(), expected.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ct_eq_basics() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn short_token_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t");
        std::fs::write(&p, "short\n").unwrap();
        assert!(read_token_file(&p).is_err());
        std::fs::write(&p, "  a-long-enough-secret-token \n").unwrap();
        assert_eq!(&*read_token_file(&p).unwrap(), "a-long-enough-secret-token");
    }
}
