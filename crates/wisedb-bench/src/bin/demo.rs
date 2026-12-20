//! Demo app: ek chhota "knowledge base": articles (relational) + metadata (document) + embeddings (vector) +
//! settings (kv), ek hi database mein. `cargo run --release -p wisedb-bench --bin demo`.
//! (Test language ke dummy words, kyunki asli language aap bharte hain.)

use wisedb_bench::{vec_literal, Db};
use wisedb_exec::QueryResult;
use wisedb_model::Datum;

fn show(title: &str, r: QueryResult) {
    println!("\n== {title}");
    match r {
        QueryResult::Rows { cols, rows } => {
            println!("{}", cols.join(" | "));
            for r in rows {
                println!("{}", r.iter().map(fmt).collect::<Vec<_>>().join(" | "));
            }
        }
        QueryResult::Scored { cols, rows } => {
            println!("{} | score", cols.join(" | "));
            for (r, s) in rows {
                println!(
                    "{} | {s:.3}",
                    r.iter().map(fmt).collect::<Vec<_>>().join(" | ")
                );
            }
        }
        QueryResult::Value(v) => {
            println!("{:?}", v.map(|b| String::from_utf8_lossy(&b).into_owned()))
        }
        QueryResult::Affected(n) => println!("{n} rows"),
        QueryResult::Ok => println!("ok"),
    }
}

fn fmt(d: &Datum) -> String {
    match d {
        Datum::Int(i) => i.to_string(),
        Datum::Text(t) => t.clone(),
        other => format!("{other:?}"),
    }
}

fn main() {
    let mut db = Db::new();
    // 1. schema: relational + vector column, document collection, secondary index, HNSW
    db.run("kw_make kw_tbl articles ( id t_int, title t_text, topic t_text, emb t_vec(3) ) kw_key ( id )");
    db.run("kw_make kw_idx articles.topic");
    db.run("kw_make kw_doc meta");
    // 2. data: topic ke hisaab se embeddings alag disha mein (food ~ [1,0,0], tech ~ [0,1,0], sport ~ [0,0,1])
    let arts = [
        (1, "Pasta at home", "food", [0.9, 0.1, 0.0]),
        (2, "Rust ownership", "tech", [0.1, 0.9, 0.1]),
        (3, "Biryani guide", "food", [0.8, 0.2, 0.1]),
        (4, "Raft consensus", "tech", [0.0, 0.8, 0.2]),
        (5, "Cricket finals", "sport", [0.1, 0.0, 0.9]),
        (6, "Vector databases", "tech", [0.2, 0.9, 0.0]),
    ];
    let rows: Vec<String> = arts
        .iter()
        .map(|(i, t, c, e)| format!("({i}, '{t}', '{c}', {})", vec_literal(e)))
        .collect();
    db.run(&format!(
        "kw_put articles ( id, title, topic, emb ) kw_rows {}",
        rows.join(", ")
    ));
    db.run("kw_make kw_ann articles.emb kw_m 8 kw_ef 50");
    db.run("kw_kvput 'site' 'wisedb demo'");

    show(
        "relational: tech articles (secondary index)",
        db.run("kw_get id, title kw_from articles kw_when topic == 'tech'"),
    );
    show(
        "vector: 'tech jaisa' sabse 3 paas (HNSW)",
        db.run("kw_near 3 kw_in articles.emb kw_to [0.1, 0.9, 0.1]"),
    );
    show(
        "hybrid: sirf food mein, [1,0,0] ke paas",
        db.run("kw_near 2 kw_in articles.emb kw_to [1.0, 0.0, 0.0] kw_when topic == 'food'"),
    );
    show("kv", db.run("kw_kvget 'site'"));

    // 3. transaction: dono insert ek saath, rollback par kuch nahi
    db.run("kw_begin");
    db.run(
        "kw_put articles ( id, title, topic, emb ) kw_rows (7, 'Draft', 'tech', [0.0, 1.0, 0.0])",
    );
    db.run("kw_rollback");
    show(
        "rollback ke baad (7 nahi hona chahiye)",
        db.run("kw_get id kw_from articles kw_when id == 7"),
    );
    db.run("kw_begin");
    db.run("kw_put articles ( id, title, topic, emb ) kw_rows (8, 'Committed', 'sport', [0.0, 0.1, 0.9])");
    db.run("kw_commit");
    show(
        "commit ke baad",
        db.run("kw_get id, title kw_from articles kw_when id == 8"),
    );
}
