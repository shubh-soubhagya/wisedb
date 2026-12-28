//! Day 66: bina type ke vector index (auto-select), `EXPLAIN` mein chuna hua index, aur recall ka guard.

use std::sync::Arc;

use tempfile::TempDir;
use wisedb_exec::{Executor, QueryResult, Session};
use wisedb_lang::Language;
use wisedb_model::{Datum, ModelDb};
use wisedb_storage::{MemoryAccountant, MvccDb};
use wisedb_txn::TxnManager;

struct Env {
    _dir: TempDir,
    lang: Language,
    ex: Executor,
}

impl Env {
    // `budget` 0 = koi seema nahi. `v` par index banega, `w` par kabhi nahi (exact jawab).
    fn new(budget: usize, rows: i64) -> Self {
        let dir = TempDir::new().unwrap();
        let mgr = TxnManager::open(Arc::new(MvccDb::open(dir.path()).unwrap())).unwrap();
        let env = Self {
            ex: Executor::new(ModelDb::new(mgr))
                .with_memory(Arc::new(MemoryAccountant::new(budget))),
            _dir: dir,
            lang: Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap(),
        };
        for table in ["v", "w"] {
            env.run(&format!(
                "kw_make kw_tbl {table} (id t_int, e t_vec(8)) kw_key (id)"
            ));
            for start in (0..rows).step_by(500) {
                let batch: Vec<String> = (start..rows.min(start + 500))
                    .map(|i| format!("({i}, {})", point(i)))
                    .collect();
                env.run(&format!(
                    "kw_put {table} (id, e) kw_rows {}",
                    batch.join(", ")
                ));
            }
        }
        env.run("kw_make kw_idx v . e");
        env.ex.db().wait_ann_indexed();
        env
    }

    fn run(&self, text: &str) -> QueryResult {
        self.ex
            .execute(&mut Session::new(), self.lang.parse(text).unwrap())
            .unwrap_or_else(|e| panic!("`{text}`: {e}"))
    }

    fn index_used(&self) -> Datum {
        let q = format!("kw_explain kw_near 3 kw_in v . e kw_to {}", point(1));
        let QueryResult::Rows { rows, .. } = self.run(&q) else {
            panic!("rows chahiye");
        };
        rows[0][3].clone()
    }

    fn ids(&self, table: &str, q: i64) -> Vec<Datum> {
        let text = format!("kw_near 10 kw_in {table} . e kw_to {}", point(q));
        let QueryResult::Scored { rows, .. } = self.run(&text) else {
            panic!("Scored chahiye");
        };
        rows.into_iter().map(|(row, _)| row[0].clone()).collect()
    }
}

// Bikhra hua 8d point.
fn point(i: i64) -> String {
    let x = |m: i64| (i * m + 13) % 101;
    let parts: Vec<String> = [37, 59, 71, 89, 17, 23, 41, 53]
        .iter()
        .map(|&m| x(m).to_string())
        .collect();
    format!("[{}]", parts.join(", "))
}

// Recall guard (CI): auto se chuna index exact jawab ka kam se kam 90% de.
#[test]
fn auto_picked_hnsw_keeps_its_recall() {
    let env = Env::new(0, 2000);
    assert_eq!(env.index_used(), Datum::Text("HNSW+sq8 ef=64".into()));
    let (mut hit, mut total) = (0, 0);
    for q in 5000..5040 {
        let want = env.ids("w", q);
        let got = env.ids("v", q);
        total += want.len();
        hit += want.iter().filter(|id| got.contains(id)).count();
    }
    assert!(hit * 10 >= total * 9, "recall {hit}/{total}");
}

#[test]
fn a_tight_memory_budget_picks_the_disk_index() {
    // 2000 rows ka sq8 andaaza 370 KB se upar; budget usse kam.
    let env = Env::new(200_000, 1000);
    assert_eq!(env.index_used(), Datum::Text("DiskANN ef=64".into()));
    assert_eq!(env.ids("v", 7)[0], env.ids("w", 7)[0]);
}
