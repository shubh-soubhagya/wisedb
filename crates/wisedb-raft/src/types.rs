//! Raft ke types: log mein kya jaata hai (`Command`) aur apply ke baad kya lautta hai (`CommandResult`).

use std::fmt;

use openraft::BasicNode;
use serde::{Deserialize, Serialize};
use wisedb_exec::QueryResult;
use wisedb_lang::Op;

/// Log ki ek entry: `ops` ek **atomic transaction** mein chalte hain (sab ya kuch nahi).
///
/// Plan mein yahan serialized `WriteBatch` tha. Humne **statement replication** chuna (decision 0022): har node
/// state machine mein wahi `Op`s serial order mein chalata hai. Write-set bhejne par commit ka conflict-check
/// (`recent` map, GC watermark) har node ki local halat par nirbhar hota hai, to nodes alag faisla le sakte hain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Command {
    /// Chalane wale ops (sirf writes; reads local chalte hain).
    pub ops: Vec<Op>,
    /// Leader ki ghadi propose ke waqt (wall-clock seconds, Day 51). TTL isi se: har replica wahi "abhi" use karta
    /// hai. `default` 0: purani log entries (unmein TTL wala data ban hi nahi sakta tha).
    #[serde(default)]
    pub now: u64,
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Command({} ops)", self.ops.len())
    }
}

/// Apply ka nateeja. Deterministic hai: har node par wahi (galti bhi wahi).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    /// Har op ka nateeja (galti hui to khaali).
    pub results: Vec<QueryResult>,
    /// `Some` = transaction fail hui (kuch nahi likha gaya), wajah text mein.
    pub error: Option<String>,
    /// `error` ki kism (client ko "dobara try karun ya nahi" batane ke liye). `error` ho to `Some`.
    #[serde(default)]
    pub kind: Option<wisedb_exec::ErrKind>,
}

openraft::declare_raft_types!(
    /// WiseDB ka Raft type config: `D` = `Command`, `R` = `CommandResult`, node id `u64`, node = `BasicNode` (address).
    pub TypeConfig:
        D = Command,
        R = CommandResult,
        NodeId = u64,
        Node = BasicNode,
);
