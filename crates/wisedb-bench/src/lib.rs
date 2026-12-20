//! Bench aur demo ka saanjha hissa: ek chhota `Db` jo text se chalta hai (test language ke dummy words ke saath, kyunki
//! asli language aap bharte hain). Poora raasta: text -> `Language::parse` -> `Executor::execute`.

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Metric, ModelDb};
use wisedb_storage::MvccDb;
use wisedb_txn::TxnManager;

/// Temp directory mein khula database + parser + ek session.
pub struct Db {
    _dir: TempDir,
    lang: Language,
    exec: Executor,
    session: Session,
}

impl Db {
    /// Naya khaali database (temp directory, default options = har write par fsync).
    pub fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let engine = Arc::new(MvccDb::open(dir.path()).expect("engine open"));
        let mgr = TxnManager::open(engine).expect("txn open");
        let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml"))
            .expect("test language");
        let exec = Executor::new(ModelDb::new(mgr)).with_default_metric(Metric::Cosine);
        Self {
            _dir: dir,
            lang,
            exec,
            session: Session::new(),
        }
    }

    /// Ek statement chalao; galti par panic (bench/demo ke liye theek).
    pub fn run(&mut self, text: &str) -> QueryResult {
        let op = self
            .lang
            .parse(text)
            .unwrap_or_else(|e| panic!("parse `{text}`: {e}"));
        self.exec
            .execute(&mut self.session, op)
            .unwrap_or_else(|e| panic!("exec `{text}`: {e}"))
    }
}

impl Default for Db {
    fn default() -> Self {
        Self::new()
    }
}

/// Chhota deterministic random (xorshift), taaki har run mein wahi data bane.
pub struct Rng(pub u64);

impl Rng {
    /// Agla 64-bit number.
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// [-1, 1) ke beech f32.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }
}

/// `n` f32 ka vector literal text, jaise `[0.1, -0.2]`.
pub fn vec_literal(v: &[f32]) -> String {
    let parts: Vec<String> = v.iter().map(|x| format!("{x:.4}")).collect();
    format!("[{}]", parts.join(", "))
}
