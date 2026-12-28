//! Language layer tests. Tests `lang/test.lang.toml` (dummy words) se chalte hain, asli language se nahi.

use proptest::prelude::*;
use wisedb_lang::{
    CmpOp, Consistency, Expr, IndexKind, KeySpec, LangError, Language, Op, Projection,
};
use wisedb_model::{ColType, ColumnDef, CompactionStrategy, DataModel, Datum, Quantization};

fn test_lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

fn cmp(col: &str, op: CmpOp, v: Datum) -> Expr {
    Expr::Cmp {
        col: col.into(),
        op,
        value: v,
    }
}

#[test]
fn every_op_type_parses() {
    let l = test_lang();
    // CreateTable (relational), keys optional.
    assert_eq!(
        l.parse(
            "kw_make kw_tbl users ( id t_int, name t_text kw_maybe, emb t_vec(3) ) kw_key ( id );"
        )
        .unwrap(),
        Op::CreateTable {
            default_ttl: None,
            compaction: None,
            durability: None,
            name: "users".into(),
            model: DataModel::Relational,
            cols: vec![
                ColumnDef {
                    name: "id".into(),
                    ty: ColType::Int,
                    nullable: false
                },
                ColumnDef {
                    name: "name".into(),
                    ty: ColType::Text,
                    nullable: true
                },
                ColumnDef {
                    name: "emb".into(),
                    ty: ColType::Vector { dim: 3 },
                    nullable: false
                },
            ],
            keys: KeySpec {
                primary: vec!["id".into()],
                ..KeySpec::default()
            },
        }
    );
    assert!(
        matches!(l.parse("kw_make kw_tbl t ( a t_int )").unwrap(), Op::CreateTable { keys, .. } if keys == KeySpec::default())
    );
    // Wide-column aur document: `model` command se aata hai.
    let Op::CreateTable { model, keys, .. } = l
        .parse("kw_make kw_wide ev ( d t_text, ts t_int, v t_float ) kw_part ( d ) kw_clust ( ts )")
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(model, DataModel::WideColumn);
    assert_eq!(
        (keys.partition, keys.clustering),
        (vec!["d".to_string()], vec!["ts".to_string()])
    );
    // Document collection: schemaless, columns nahi.
    assert!(matches!(
        l.parse("kw_make kw_doc posts").unwrap(),
        Op::CreateTable { model: DataModel::Document, cols, .. } if cols.is_empty()
    ));
    assert!(matches!(
        l.parse("kw_make kw_doc posts ( body t_json )").unwrap_err(),
        LangError::Parse { .. }
    ));
    // Row mein vector literal.
    assert!(matches!(
        l.parse("kw_put docs ( id, emb ) kw_rows ( 1, [0.5, 1] )").unwrap(),
        Op::Insert { rows, .. } if rows == vec![vec![Datum::Int(1), Datum::Vector(vec![0.5, 1.0])]]
    ));
    // Drop, indexes.
    assert_eq!(
        l.parse("kw_drop kw_tbl users").unwrap(),
        Op::DropTable {
            name: "users".into()
        }
    );
    assert_eq!(
        l.parse("kw_make kw_idx users.city").unwrap(),
        Op::CreateIndex {
            table: "users".into(),
            col: "city".into(),
            kind: IndexKind::Secondary
        }
    );
    assert_eq!(
        l.parse("kw_make kw_ann docs.emb kw_m 16 kw_ef 200")
            .unwrap(),
        Op::CreateIndex {
            table: "docs".into(),
            col: "emb".into(),
            kind: IndexKind::Hnsw {
                m: Some(16),
                ef: Some(200),
                recall: None,
                quantization: Quantization::None,
                partition: None,
            }
        }
    );
    // Day 60: recall target (percent).
    assert!(matches!(
        l.parse("kw_make kw_ann docs.emb kw_recall 95").unwrap(),
        Op::CreateIndex {
            kind: IndexKind::Hnsw {
                m: None,
                ef: None,
                recall: Some(95),
                quantization: Quantization::None,
                partition: None,
            },
            ..
        }
    ));
    // Day 62: quantization.
    for (word, want) in [
        ("kw_full", Quantization::None),
        ("kw_sq", Quantization::Sq8),
        ("kw_pq", Quantization::Pq),
        ("kw_bits", Quantization::Binary),
    ] {
        let op = l
            .parse(&format!("kw_make kw_ann docs.emb kw_ef 40 kw_quant {word}"))
            .unwrap();
        let Op::CreateIndex {
            kind: kind @ IndexKind::Hnsw { quantization, .. },
            ..
        } = &op
        else {
            panic!("{op:?}");
        };
        assert_eq!(*quantization, want);
        // Raft log: purane entries (field nahi) ab bhi padhe jaate hain, aur `None` field likhta hi nahi.
        let json = serde_json::to_string(kind).unwrap();
        assert_eq!(json.contains("quantization"), want != Quantization::None);
        assert_eq!(&serde_json::from_str::<IndexKind>(&json).unwrap(), kind);
    }
    assert!(l.parse("kw_make kw_ann docs.emb kw_quant 8").is_err());
    // Day 63: partition column. Na diya ho to field likha hi nahi jaata (purane Raft entries jaisa).
    let op = l.parse("kw_make kw_ann docs.emb kw_ef 40 kw_split_by team");
    let Op::CreateIndex { kind, .. } = op.unwrap() else {
        panic!("CreateIndex chahiye");
    };
    let IndexKind::Hnsw { partition, .. } = &kind else {
        panic!("{kind:?}");
    };
    assert_eq!(partition.as_deref(), Some("team"));
    let json = serde_json::to_string(&kind).unwrap();
    assert_eq!(serde_json::from_str::<IndexKind>(&json).unwrap(), kind);
    let Op::CreateIndex { kind, .. } = l.parse("kw_make kw_ann docs.emb").unwrap() else {
        panic!("CreateIndex chahiye");
    };
    let json = serde_json::to_string(&kind).unwrap();
    assert!(!json.contains("partition"));
    assert_eq!(serde_json::from_str::<IndexKind>(&json).unwrap(), kind);
    assert!(l.parse("kw_make kw_ann docs.emb kw_split_by 8").is_err());
    assert!(matches!(
        l.parse("kw_make kw_ann docs.emb").unwrap(),
        Op::CreateIndex {
            kind: IndexKind::Hnsw {
                m: None,
                ef: None,
                recall: None,
                quantization: Quantization::None,
                partition: None,
            },
            ..
        }
    ));
    // Day 64: IVF index. Options kisi bhi kami ke saath, par HNSW wale nahi.
    let ivf = |text: &str| match l.parse(text).unwrap() {
        Op::CreateIndex { col, kind, .. } => (col, kind),
        op => panic!("{op:?}"),
    };
    let kind = |nlist, nprobe, recall| IndexKind::Ivf {
        nlist,
        nprobe,
        recall,
    };
    for (text, want) in [
        ("kw_make kw_ann docs.emb kw_lists", kind(None, None, None)),
        (
            "kw_make kw_ann docs.emb kw_lists kw_count 400 kw_probe 12",
            kind(Some(400), Some(12), None),
        ),
        (
            "kw_make kw_ann docs.emb kw_lists kw_recall 95",
            kind(None, None, Some(95)),
        ),
    ] {
        let (col, got) = ivf(text);
        assert_eq!((col.as_str(), &got), ("emb", &want), "{text}");
        let json = serde_json::to_string(&got).unwrap();
        assert_eq!(serde_json::from_str::<IndexKind>(&json).unwrap(), got);
    }
    for bad in [
        "kw_make kw_ann docs.emb kw_lists kw_m 8",
        "kw_make kw_ann docs.emb kw_count 8",
        "kw_make kw_ann docs.emb kw_lists kw_split_by team",
    ] {
        assert!(l.parse(bad).is_err(), "{bad}");
    }
    // Day 65: DiskANN index, sirf `m` aur `ef` ke saath.
    for (text, m, ef) in [
        ("kw_make kw_ann docs.emb kw_on_disk", None, None),
        (
            "kw_make kw_ann docs.emb kw_on_disk kw_m 48 kw_ef 90",
            Some(48),
            Some(90),
        ),
    ] {
        let (col, got) = ivf(text);
        assert_eq!((col.as_str(), &got), ("emb", &IndexKind::DiskAnn { m, ef }));
        let json = serde_json::to_string(&got).unwrap();
        assert_eq!(serde_json::from_str::<IndexKind>(&json).unwrap(), got);
    }
    for bad in [
        "kw_recall 90",
        "kw_count 8",
        "kw_split_by team",
        "kw_quant kw_sq",
    ] {
        let text = format!("kw_make kw_ann docs.emb kw_on_disk {bad}");
        assert!(l.parse(&text).is_err(), "{bad}");
    }
    // Day 63 tak ke Raft entry ke bytes.
    let old = r#"{"Hnsw":{"m":8,"ef":50,"recall":95,"partition":"team"}}"#;
    let old: IndexKind = serde_json::from_str(old).unwrap();
    assert!(matches!(old, IndexKind::Hnsw { m: Some(8), .. }));
    // Insert: do rows, mixed literals.
    assert_eq!(
        l.parse("kw_put users ( id, name, ok ) kw_rows ( 1, 'a b', kw_yes ), ( -2, \"c\\\"d\", kw_nil )").unwrap(),
        Op::Insert {
            ttl: None,
            table: "users".into(),
            cols: vec!["id".into(), "name".into(), "ok".into()],
            rows: vec![
                vec![Datum::Int(1), Datum::Text("a b".into()), Datum::Bool(true)],
                vec![Datum::Int(-2), Datum::Text("c\"d".into()), Datum::Null],
            ],
        }
    );
    // Fetch: star, columns, filter, limit.
    assert_eq!(
        l.parse("kw_get kw_all kw_from users").unwrap(),
        Op::Fetch {
            table: "users".into(),
            cols: Projection::All,
            filter: None,
            limit: None,
            order: vec![],
        }
    );
    assert_eq!(
        l.parse("kw_get id, name kw_from users kw_when age > 18 kw_cap 10")
            .unwrap(),
        Op::Fetch {
            table: "users".into(),
            cols: Projection::Columns(vec!["id".into(), "name".into()]),
            filter: Some(cmp("age", CmpOp::Gt, Datum::Int(18))),
            limit: Some(10),
            order: vec![],
        }
    );
    // Remove, Modify.
    assert_eq!(
        l.parse("kw_del kw_from users kw_when id == 5").unwrap(),
        Op::Remove {
            table: "users".into(),
            filter: cmp("id", CmpOp::Eq, Datum::Int(5))
        }
    );
    assert_eq!(
        l.parse("kw_chg users kw_set city == 'x', age == 3 kw_when id < 9")
            .unwrap(),
        Op::Modify {
            table: "users".into(),
            set: vec![
                ("city".into(), Datum::Text("x".into())),
                ("age".into(), Datum::Int(3))
            ],
            filter: cmp("id", CmpOp::Lt, Datum::Int(9)),
        }
    );
    // Nearest: vector (int + float), optional filter.
    assert_eq!(
        l.parse("kw_near 5 kw_in docs.emb kw_to [1, 2.5, -0.5] kw_when cat == 'a'")
            .unwrap(),
        Op::Nearest {
            table: "docs".into(),
            col: "emb".into(),
            query: vec![1.0, 2.5, -0.5],
            k: 5,
            filter: Some(cmp("cat", CmpOp::Eq, Datum::Text("a".into()))),
        }
    );
    // Raw KV.
    assert_eq!(
        l.parse("kw_kvput 'k' 'v'").unwrap(),
        Op::PutKv {
            key: b"k".to_vec(),
            value: b"v".to_vec()
        }
    );
    assert_eq!(
        l.parse("kw_kvget 'k'").unwrap(),
        Op::GetKv { key: b"k".to_vec() }
    );
    assert!(l.parse("kw_kvget 5").is_err()); // key string chahiye
                                             // Transactions + consistency.
    assert_eq!(l.parse("kw_begin").unwrap(), Op::Begin);
    assert_eq!(l.parse("kw_commit;").unwrap(), Op::Commit);
    assert_eq!(l.parse("kw_rollback").unwrap(), Op::Rollback);
    assert_eq!(
        l.parse("kw_level lv_strong").unwrap(),
        Op::SetConsistency(Consistency::Strong)
    );
    assert_eq!(
        l.parse("kw_level LV_EVENTUAL").unwrap(),
        Op::SetConsistency(Consistency::Eventual)
    ); // case-insensitive
}

#[test]
fn expression_precedence_parens_and_not() {
    let l = test_lang();
    let f = |t: &str| match l.parse(&format!("kw_del kw_from t kw_when {t}")).unwrap() {
        Op::Remove { filter, .. } => filter,
        _ => unreachable!(),
    };
    let (a, b, c) = (
        cmp("a", CmpOp::Eq, Datum::Int(1)),
        cmp("b", CmpOp::Eq, Datum::Int(2)),
        cmp("c", CmpOp::Eq, Datum::Int(3)),
    );
    // and > or: a or b and c == a or (b and c)
    assert_eq!(
        f("a == 1 kw_or b == 2 kw_and c == 3"),
        Expr::Or(
            a.clone().into(),
            Expr::And(b.clone().into(), c.clone().into()).into()
        )
    );
    // parens badal dete hain.
    assert_eq!(
        f("( a == 1 kw_or b == 2 ) kw_and c == 3"),
        Expr::And(
            Expr::Or(a.clone().into(), b.clone().into()).into(),
            c.clone().into()
        )
    );
    // not sabse tez.
    assert_eq!(
        f("kw_not a == 1 kw_and b == 2"),
        Expr::And(Expr::Not(a.clone().into()).into(), b.clone().into())
    );
    assert_eq!(
        f("kw_not kw_not a == 1"),
        Expr::Not(Expr::Not(a.into()).into())
    );
    // left-associative.
    assert_eq!(
        f("a == 1 kw_and b == 2 kw_and c == 3"),
        Expr::And(
            Expr::And(cmp("a", CmpOp::Eq, Datum::Int(1)).into(), b.into()).into(),
            c.into()
        )
    );
}

#[test]
fn scripts_comments_and_multiple_statements() {
    let l = test_lang();
    let ops = l
        .parse_script("kw_begin; # shuru\n kw_kvput 'a' 'b';;\n kw_commit; # ant\n")
        .unwrap();
    assert_eq!(
        ops,
        vec![
            Op::Begin,
            Op::PutKv {
                key: b"a".to_vec(),
                value: b"b".to_vec()
            },
            Op::Commit
        ]
    );
    assert!(l.parse("kw_begin; kw_commit").is_err()); // parse() = ek hi statement
    assert!(l.parse("").is_err());
    assert!(l.parse_script("  ;; ").unwrap().is_empty());
}

#[test]
fn errors_carry_line_and_column_and_say_what_was_expected() {
    let l = test_lang();
    let e = l
        .parse("kw_get id kw_from users kw_when age >")
        .unwrap_err();
    let LangError::Parse { line, col, msg } = &e else {
        panic!("{e:?}")
    };
    // Statement khatam ho gaya jab value chahiye thi: position aakhri token (`>`, column 37) ki.
    assert_eq!((*line, *col), (1, 37));
    assert!(msg.contains("value"), "{msg}");
    // Doosri line.
    let e = l
        .parse("kw_get id\n kw_from users\n kw_when age ?? 1")
        .unwrap_err();
    let LangError::Lex { line, col, .. } = e else {
        panic!("{e:?}")
    };
    assert_eq!((line, col), (3, 14)); // " kw_when age ?? 1": pehla `?` 14vin column
    let e = l.parse("kw_get id kw_from").unwrap_err();
    assert!(matches!(e, LangError::Parse { line: 1, .. }), "{e:?}");
    // Reserved word naam nahi ban sakta.
    let e = l.parse("kw_drop kw_tbl kw_commit").unwrap_err();
    assert!(e.to_string().contains("reserved"), "{e}");
    // Optional ke andar keyword mila magar value galat: chup-chaap skip nahi, error.
    let e = l.parse("kw_get id kw_from users kw_cap").unwrap_err();
    assert!(e.to_string().contains("poora number"), "{e}");
    // Aakhir mein faltu cheez.
    assert!(l.parse("kw_begin extra").is_err());
    // Anjaana command.
    assert!(l.parse("zzz").is_err());
}

#[test]
fn semantic_checks_at_parse_time() {
    let l = test_lang();
    // Row ki lambai.
    let e = l.parse("kw_put t ( a, b ) kw_rows ( 1 )").unwrap_err();
    assert!(e.to_string().contains("1 values"), "{e}");
    // Negative limit / k.
    assert!(l.parse("kw_get kw_all kw_from t kw_cap -1").is_err());
    // vector dim 0, bada.
    assert!(l.parse("kw_make kw_tbl t ( v t_vec(0) )").is_err());
    assert!(l.parse("kw_make kw_tbl t ( v t_vec(70000) )").is_err());
    // Vector literal khaali / string wala.
    assert!(l.parse("kw_near 1 kw_in t.v kw_to []").is_err());
    assert!(l.parse("kw_near 1 kw_in t.v kw_to ['a']").is_err());
}

#[test]
fn unfilled_template_fails_and_lists_every_placeholder() {
    let e = Language::from_toml(include_str!("../../../lang/wisedb.lang.toml")).unwrap_err();
    let LangError::UnfilledTemplate(list) = &e else {
        panic!("{e:?}")
    };
    for must in [
        "LANG_NAME",
        "STMT_END",
        "OP_EQ",
        "KW_CREATE_TABLE",
        "KW_FETCH",
        "KW_NEAREST",
        "LVL_STRONG",
        "TYPE_VECTOR",
        "KW_NULLABLE",
        "LIT_NULL",
        "OP_LE",
        "OP_GE",
        "KW_BETWEEN",
        "KW_ASC",
        "KW_DESC",
        "KW_UNIQUE",
        "KW_ORDER_BY",
        "KW_GROUP_BY",
        "KW_HAVING",
        "KW_OFFSET",
        "KW_AS",
        "FN_COUNT",
        "FN_SUM",
        "FN_AVG",
        "FN_MIN",
        "FN_MAX",
        "PATH_SEP",
        "OP_CONTAINS",
        "OP_EXISTS",
    ] {
        assert!(
            list.iter().any(|p| p == must),
            "{must} list mein nahi: {list:?}"
        );
    }
    let msg = e.to_string();
    assert!(
        msg.contains("KW_FETCH") && msg.contains("placeholder"),
        "{msg}"
    );
    // Ek bhi bacha ho to fail: test language mein ek placeholder daalo.
    let one = include_str!("../../../lang/test.lang.toml").replace("kw_begin\"", "{{KW_BEGIN}}\"");
    assert!(
        matches!(Language::from_toml(&one), Err(LangError::UnfilledTemplate(v)) if v == ["KW_BEGIN"])
    );
}

#[test]
fn invalid_language_files_are_rejected_with_reasons() {
    let base = include_str!("../../../lang/test.lang.toml");
    let bad = |from: &str, to: &str| Language::from_toml(&base.replace(from, to));
    // Zaroori slot gayab (fetch mein table).
    let e = bad(
        "kw_get <cols:agg_projection> kw_from <table:ident>",
        "kw_get <cols:agg_projection> kw_from",
    )
    .unwrap_err();
    assert!(e.to_string().contains("zaroori slot `table`"), "{e}");
    // Zaroori slot optional ke andar.
    let e = bad(
        "kw_del kw_from <table:ident> kw_when <filter:expr>",
        "kw_del kw_from <table:ident> [ kw_when <filter:expr> ]",
    )
    .unwrap_err();
    assert!(e.to_string().contains("zaroori slot `filter`"), "{e}");
    // Galat kism / anjaana slot / anjaani kism.
    assert!(bad("<limit:int>", "<limit:ident>")
        .unwrap_err()
        .to_string()
        .contains("kism"));
    assert!(bad("<limit:int>", "<bogus:int>")
        .unwrap_err()
        .to_string()
        .contains("nahi hai"));
    assert!(bad("<limit:int>", "<limit:wat>")
        .unwrap_err()
        .to_string()
        .contains("anjaani kism"));
    // Anjaana op / model / index.
    assert!(bad("op = \"Begin\"", "op = \"Nope\"")
        .unwrap_err()
        .to_string()
        .contains("anjaana op"));
    assert!(bad("model = \"wide_column\"", "model = \"x\"").is_err());
    // Bracket band nahi.
    assert!(bad(
        "[ kw_key ( <keys:ident_list> ) ]",
        "[ kw_key ( <keys:ident_list> )"
    )
    .unwrap_err()
    .to_string()
    .contains("band nahi"));
    // Section kam / anjaani key.
    assert!(matches!(
        bad("[literals]", "[literalz]"),
        Err(LangError::Toml(_))
    ));
    assert!(matches!(
        bad("star = \"kw_all\"", "star = \"kw_all\"\nbogus = 1"),
        Err(LangError::Toml(_))
    ));
    // Levels adhoore.
    assert!(bad(
        "levels = { strong = \"lv_strong\", eventual = \"lv_eventual\" }",
        "levels = { strong = \"lv_strong\" }"
    )
    .is_err());
    // Dohra slot naam.
    assert!(bad(
        "kw_drop kw_tbl <name:ident>",
        "kw_drop kw_tbl <name:ident> <name:ident>"
    )
    .unwrap_err()
    .to_string()
    .contains("dohra"));
    assert!(Language::from_toml("not toml [").is_err());
}

#[test]
fn ambiguous_patterns_are_reported() {
    let base = include_str!("../../../lang/test.lang.toml");
    // Do commands jo ek hi text par poora match karte hain.
    let twice = format!("{base}\n[commands.begin2]\nop = \"Begin\"\npattern = \"kw_begin\"\n");
    let l = Language::from_toml(&twice).unwrap();
    let e = l.parse("kw_begin").unwrap_err();
    assert!(
        matches!(&e, LangError::Ambiguous(v) if v.len() == 2),
        "{e:?}"
    );
}

/// Bilkul alag style: multi-word keywords, symbol keywords, Hindi (Devanagari) words, case-sensitive, newline se ant.
#[test]
fn a_very_different_language_works_without_code_changes() {
    let toml = r##"
[meta]
name = "alag"
case_sensitive = true
statement_end = "\n"
star = "**"

[operators]
eq = "=>"
lt = "<="
gt = ">="
and = "aur bhi"
or = "ya phir"
not = "nahi hai"

[literals]
true = "haan"
false = "naa"
null = "khaali"

[types]
int = "ginti"
float = "dashmlav"
text = "shabd"
bool = "sach"
bytes = "bytes"
json = "json"
vector = "disha"
nullable = "chalega khaali"

[commands.fetch]
op = "Fetch"
pattern = "dikhao <cols:projection> se <table:ident> [ jahan <filter:expr> ]"

[commands.insert]
op = "Insert"
pattern = ">>> <table:ident> ( <cols:ident_list> ) <rows:row_list>"

[commands.create]
op = "CreateTable"
pattern = "बनाओ तालिका <name:ident> ( <cols:coldefs> )"

[commands.remove]
op = "Remove"
pattern = "hatao se <table:ident> jahan <filter:expr>"

[commands.consistency]
op = "SetConsistency"
pattern = "padhai <level:level>"
levels = { strong = "pakka", eventual = "jaldi baazi" }
"##;
    let l = Language::from_toml(toml).unwrap();
    assert_eq!(
        l.parse("dikhao ** se logon jahan umar >= 18 aur bhi nahi hai shahar => 'x'")
            .unwrap(),
        Op::Fetch {
            table: "logon".into(),
            cols: Projection::All,
            filter: Some(Expr::And(
                cmp("umar", CmpOp::Gt, Datum::Int(18)).into(),
                Expr::Not(cmp("shahar", CmpOp::Eq, Datum::Text("x".into())).into()).into()
            )),
            limit: None,
            order: vec![],
        }
    );
    // Newline = statement ka ant; do statements.
    let ops = l
        .parse_script("dikhao a, b se t\nhatao se t jahan a <= 1\n")
        .unwrap();
    assert_eq!(ops.len(), 2);
    // Symbol-keyword wala insert (">>>").
    assert!(
        matches!(l.parse(">>> t ( a ) ( 1 ), ( 2 )").unwrap(), Op::Insert { rows, .. } if rows.len() == 2)
    );
    // Devanagari multi-word keyword + nullable ke do shabd.
    let Op::CreateTable { cols, .. } = l
        .parse("बनाओ तालिका लोग ( नाम shabd chalega khaali, umar ginti )")
        .unwrap()
    else {
        panic!()
    };
    assert!(cols[0].nullable);
    assert!(!cols[1].nullable);
    // Case-sensitive: DIKHAO nahi chalega.
    assert!(l.parse("DIKHAO ** se t").is_err());
    // Multi-word level.
    assert_eq!(
        l.parse("padhai jaldi baazi").unwrap(),
        Op::SetConsistency(Consistency::Eventual)
    );
}

// ---- properties

fn lit() -> impl Strategy<Value = Datum> {
    prop_oneof![
        (-1000i64..1000).prop_map(Datum::Int),
        "[a-z ]{0,6}".prop_map(Datum::Text),
        any::<bool>().prop_map(Datum::Bool),
        Just(Datum::Null),
    ]
}

fn expr() -> impl Strategy<Value = Expr> {
    let leaf = (
        "[a-z]{1,4}",
        prop_oneof![
            Just(CmpOp::Eq),
            Just(CmpOp::Lt),
            Just(CmpOp::Gt),
            Just(CmpOp::Le),
            Just(CmpOp::Ge)
        ],
        lit(),
    )
        .prop_filter("naam reserved na ho", |(c, _, _)| {
            !c.starts_with("kw") && !c.starts_with("lv") && !c.starts_with("t_")
        })
        .prop_map(|(col, op, value)| Expr::Cmp { col, op, value });
    leaf.prop_recursive(4, 24, 2, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone()).prop_map(|(a, b)| Expr::And(a.into(), b.into())),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| Expr::Or(a.into(), b.into())),
            inner.prop_map(|a| Expr::Not(a.into())),
        ]
    })
}

// Expr ko test language ke words mein poori parentheses ke saath likho.
fn print(e: &Expr) -> String {
    match e {
        Expr::Cmp { col, op, value } => {
            let op = match op {
                CmpOp::Eq => "==",
                CmpOp::Lt => "<",
                CmpOp::Gt => ">",
                CmpOp::Le => "<=",
                CmpOp::Ge => ">=",
            };
            let v = match value {
                Datum::Int(i) => i.to_string(),
                Datum::Text(s) => format!("'{s}'"),
                Datum::Bool(true) => "kw_yes".into(),
                Datum::Bool(false) => "kw_no".into(),
                _ => "kw_nil".into(),
            };
            format!("{col} {op} {v}")
        }
        Expr::And(a, b) => format!("( {} ) kw_and ( {} )", print(a), print(b)),
        Expr::Or(a, b) => format!("( {} ) kw_or ( {} )", print(a), print(b)),
        Expr::Not(a) => format!("kw_not ( {} )", print(a)),
        // generator ye nahi banata (inke apne tests tests/paths.rs mein)
        Expr::PathCmp { .. } | Expr::Contains { .. } | Expr::Exists { .. } => unreachable!(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    // print -> parse = original (precedence/parens ki koi gadbad nahi).
    #[test]
    fn expr_roundtrips_through_the_parser(e in expr(), limit in proptest::option::of(0usize..100)) {
        let l = test_lang();
        let text = format!("kw_get kw_all kw_from t kw_when {}{}", print(&e),
            limit.map(|n| format!(" kw_cap {n}")).unwrap_or_default());
        let op = l.parse(&text).unwrap();
        prop_assert_eq!(op, Op::Fetch { table: "t".into(), cols: Projection::All, filter: Some(e), limit, order: vec![] });
    }

    // Kuch bhi input: error ya Ok, panic kabhi nahi.
    #[test]
    fn arbitrary_text_never_panics(s in "\\PC{0,80}") {
        let l = test_lang();
        let _ = l.parse_script(&s);
    }

    // Language ke asli tokens ko random jodo: tab bhi panic nahi.
    #[test]
    fn random_token_soup_never_panics(toks in proptest::collection::vec(prop_oneof![
        Just("kw_get"), Just("kw_from"), Just("kw_when"), Just("kw_make"), Just("kw_tbl"), Just("("), Just(")"), Just(","),
        Just("."), Just("["), Just("]"), Just("=="), Just("kw_and"), Just("12"), Just("-3"), Just("'s'"), Just("x"), Just(";"),
        Just("kw_near"), Just("kw_to"), Just("kw_rows"), Just("t_vec"), Just("1.5"), Just("kw_all"),
    ], 0..25)) {
        let l = test_lang();
        let _ = l.parse_script(&toks.join(" "));
    }
}

#[test]
fn is_complete_tells_repl_when_to_send() {
    let l = test_lang();
    assert!(!l.is_complete(""));
    assert!(!l.is_complete("kw_get kw_all kw_from t"));
    assert!(l.is_complete("kw_get kw_all kw_from t;"));
    // `;` ke baad sirf comment: statement poora hai
    assert!(l.is_complete("kw_get kw_all kw_from t ;\n  # comment\n"));
    // khuli quote = abhi poora nahi (lex error), `;` quote ke andar ant nahi
    assert!(!l.is_complete("kw_kvput 'a;"));
    assert!(!l.is_complete("kw_kvput 'a;b' 'c"));
    assert!(l.is_complete("kw_kvput 'a;b' 'c';"));
}

// ---- Depth / size limits: hazaaron NOT / `(` / lambi and-chain se parser ya baad ka eval/drop/serde ka stack overflow nahi.

// Chhote stack wale thread par chalao: overflow hota to poora test process abort hota (yahi bug tha).
fn on_small_stack<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deeply_nested_not_is_rejected_not_crashed() {
    on_small_stack(|| {
        let l = test_lang();
        let q = format!(
            "kw_get id kw_from t kw_when {} id == 1;",
            "kw_not ".repeat(100_000)
        );
        assert!(matches!(l.parse(&q), Err(LangError::Parse { .. })));
    });
}

#[test]
fn deeply_nested_parentheses_are_rejected_not_crashed() {
    on_small_stack(|| {
        let l = test_lang();
        let q = format!(
            "kw_get id kw_from t kw_when {}id == 1{};",
            "( ".repeat(100_000),
            " )".repeat(100_000)
        );
        assert!(matches!(l.parse(&q), Err(LangError::Parse { .. })));
    });
}

#[test]
fn very_long_and_chain_is_rejected_not_crashed() {
    on_small_stack(|| {
        let l = test_lang();
        // `a and a and ...` left-deep tree banata hai: iska drop/eval/serde bhi gehra hota.
        let q = format!(
            "kw_get id kw_from t kw_when id == 1{};",
            " kw_and id == 1".repeat(100_000)
        );
        assert!(matches!(l.parse(&q), Err(LangError::Parse { .. })));
    });
}

#[test]
fn reasonable_nesting_still_parses_and_survives_json_roundtrip() {
    // Seema ke andar (limit 64) wala expression theek parse hota hai, aur Raft ke serde_json (recursion limit 128) se
    // bhi guzarta hai, warna follower log entry deserialize na kar paata.
    let l = test_lang();
    let q = format!(
        "kw_get id kw_from t kw_when {} id == 1;",
        "kw_not ".repeat(wisedb_lang::MAX_EXPR_DEPTH - 1)
    );
    let op = l.parse(&q).unwrap();
    let json = serde_json::to_vec(&vec![op.clone()]).unwrap();
    let back: Vec<Op> = serde_json::from_slice(&json).unwrap();
    assert_eq!(back, vec![op]);
    // seema se zyada: mana
    let q = format!(
        "kw_get id kw_from t kw_when {} id == 1;",
        "kw_not ".repeat(wisedb_lang::MAX_EXPR_DEPTH + 1)
    );
    assert!(l.parse(&q).is_err());
}

#[test]
fn oversized_script_is_rejected_up_front() {
    let l = test_lang();
    let q = format!(
        "kw_kvput 'k' '{}';",
        "x".repeat(wisedb_lang::MAX_SCRIPT_BYTES)
    );
    assert!(matches!(l.parse_script(&q), Err(LangError::Parse { .. })));
}

// Cluster admin commands (Day 34): node jodna/hatana/status. Words test language ke dummy hain.
#[test]
fn admin_ops_parse() {
    let l = test_lang();
    assert_eq!(
        l.parse("kw_node_add 4 'http://h:1#http://h:2';").unwrap(),
        Op::AdminAddNode {
            id: 4,
            addr: "http://h:1#http://h:2".into()
        }
    );
    assert_eq!(
        l.parse("kw_node_drop 3;").unwrap(),
        Op::AdminRemoveNode { id: 3 }
    );
    assert_eq!(l.parse("kw_node_status;").unwrap(), Op::AdminStatus);
    // id negative nahi, addr string hona chahiye
    assert!(l.parse("kw_node_drop -1;").is_err());
    assert!(l.parse("kw_node_add 4 5;").is_err());
}

// Day 40: session command aur table option; purane Raft log ka `CreateTable` (bina field) bhi khulta hai.
#[test]
fn durability_command_and_table_option() {
    use wisedb_model::Durability;
    let lang = Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap();
    for (word, level) in [
        ("lv_strict", Durability::Strict),
        ("lv_async", Durability::Async),
    ] {
        assert_eq!(
            lang.parse(&format!("kw_dura {word}")).unwrap(),
            Op::SetDurability(level)
        );
        let op = lang
            .parse(&format!("kw_make kw_doc d kw_durable {word}"))
            .unwrap();
        assert!(
            matches!(op, Op::CreateTable { durability, .. } if durability == Some(level)),
            "{word}"
        );
    }
    let op = lang.parse("kw_make kw_doc d").unwrap();
    assert!(matches!(
        op,
        Op::CreateTable {
            durability: None,
            ..
        }
    ));
    assert!(lang.parse("kw_dura").is_err());
    assert!(lang.parse("kw_make kw_doc d kw_durable").is_err());
    // Level words naam nahi ban sakte.
    assert!(lang.parse("kw_make kw_doc lv_async").is_err());

    let mut json = serde_json::to_value(&op).unwrap();
    json["CreateTable"]
        .as_object_mut()
        .unwrap()
        .remove("durability");
    assert_eq!(serde_json::from_value::<Op>(json).unwrap(), op);
}

// Day 52: le / ge / between, order by, composite / desc / unique index.
#[test]
fn range_operators_order_by_and_composite_index_parse() {
    use wisedb_lang::OrderKey;
    let l = test_lang();
    let key = |col: &str, desc: bool| OrderKey {
        col: col.into(),
        desc,
    };
    let filter = |text: &str| match l.parse(&format!("kw_get kw_all kw_from t kw_when {text}")) {
        Ok(Op::Fetch { filter, .. }) => filter.unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(filter("a <= 1"), cmp("a", CmpOp::Le, Datum::Int(1)));
    assert_eq!(filter("a >= 1"), cmp("a", CmpOp::Ge, Datum::Int(1)));
    // between = >= aur <=, aur uske baad wala `and` alag shart jodta hai
    let between = Expr::And(
        cmp("a", CmpOp::Ge, Datum::Int(1)).into(),
        cmp("a", CmpOp::Le, Datum::Int(5)).into(),
    );
    assert_eq!(filter("a kw_between 1 kw_and 5"), between);
    assert_eq!(
        filter("a kw_between 1 kw_and 5 kw_and b == 2"),
        Expr::And(between.into(), cmp("b", CmpOp::Eq, Datum::Int(2)).into())
    );
    let Ok(Op::Fetch { order, limit, .. }) =
        l.parse("kw_get kw_all kw_from t kw_sort a kw_desc , b , c kw_asc kw_cap 3")
    else {
        panic!("fetch");
    };
    assert_eq!(
        order,
        vec![key("a", true), key("b", false), key("c", false)]
    );
    assert_eq!(limit, Some(3));
    let index = |text: &str| match l.parse(text) {
        Ok(Op::CreateIndex { col, kind, .. }) => (col, kind),
        other => panic!("{other:?}"),
    };
    // single ascending: pehle jaisa hi Op
    assert_eq!(
        index("kw_make kw_idx t . a"),
        ("a".into(), IndexKind::Secondary)
    );
    assert_eq!(
        index("kw_make kw_idx t . a kw_desc , b"),
        (
            "a".into(),
            IndexKind::Ordered {
                first_desc: true,
                more: vec![key("b", false)],
                unique: false
            }
        )
    );
    assert_eq!(
        index("kw_make kw_unique kw_idx t . a"),
        (
            "a".into(),
            IndexKind::Ordered {
                first_desc: false,
                more: vec![],
                unique: true
            }
        )
    );
    // prepared: between ke dono taraf param
    let p = l
        .prepare("kw_get kw_all kw_from t kw_when a kw_between kw_arg kw_and kw_arg")
        .unwrap();
    let ops = l.bind(&p, &[Datum::Int(1), Datum::Int(5)]).unwrap();
    let Op::Fetch {
        filter: Some(f), ..
    } = &ops[0]
    else {
        panic!("{ops:?}");
    };
    assert_eq!(*f, filter("a kw_between 1 kw_and 5"));
}

// Purani language file (le/ge/between/ordering ke bina) ab bhi load hoti hai.
#[test]
fn language_without_the_new_words_still_loads() {
    let old = include_str!("../../../lang/test.lang.toml")
        .lines()
        .filter(|line| {
            !["le =", "ge =", "between =", "[ordering]", "asc =", "desc ="]
                .iter()
                .any(|p| line.starts_with(p))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let l = Language::from_toml(&old).unwrap();
    assert!(l.parse("kw_get kw_all kw_from t kw_sort a").is_ok());
    assert!(l
        .parse("kw_get kw_all kw_from t kw_sort a kw_desc")
        .is_err());
    assert!(l.parse("kw_get kw_all kw_from t kw_when a <= 1").is_err());
}

// Day 50: create ke baad compaction strategy (aur time-window ka window); galat jod saaf error.
#[test]
fn create_table_takes_a_compaction_strategy() {
    let lang = test_lang();
    let strategy = |text: &str| match lang.parse(text).unwrap() {
        Op::CreateTable { compaction, .. } => compaction,
        other => panic!("{other:?}"),
    };
    assert_eq!(strategy("kw_make kw_doc d"), None);
    assert_eq!(
        strategy("kw_make kw_doc d kw_compact kw_leveled"),
        Some(CompactionStrategy::Leveled)
    );
    assert_eq!(
        strategy("kw_make kw_tbl t ( id t_int ) kw_key ( id ) kw_compact kw_tiered"),
        Some(CompactionStrategy::SizeTiered)
    );
    assert_eq!(
        strategy("kw_make kw_doc d kw_compact kw_timewin"),
        Some(CompactionStrategy::TimeWindow { window_secs: 0 })
    );
    assert_eq!(
        strategy("kw_make kw_doc d kw_compact kw_timewin kw_window 60"),
        Some(CompactionStrategy::TimeWindow { window_secs: 60 })
    );
    for bad in [
        "kw_make kw_doc d kw_compact",
        "kw_make kw_doc d kw_window 60",
        "kw_make kw_doc d kw_compact kw_tiered kw_window 60",
        "kw_make kw_doc d kw_compact kw_timewin kw_window 0",
    ] {
        assert!(lang.parse(bad).is_err(), "{bad}");
    }
}

// Day 51: TTL slot insert aur table banane par; 0 / negative mana; purane Raft log ke op (bina field) khulte hain.
#[test]
fn ttl_slot_parses_on_insert_and_create() {
    let l = test_lang();
    let ttl = |text: &str| match l.parse(text).unwrap() {
        Op::Insert { ttl, .. } => ttl,
        Op::CreateTable { default_ttl, .. } => default_ttl,
        other => panic!("{other:?}"),
    };
    for (base, want) in [
        ("kw_put t ( a ) kw_rows ( 1 )", None),
        ("kw_put t ( a ) kw_rows ( 1 ) kw_ttl 30", Some(30)),
        (
            "kw_make kw_tbl t ( a t_int ) kw_key ( a ) kw_ttl 60",
            Some(60),
        ),
        ("kw_make kw_doc d kw_ttl 60", Some(60)),
    ] {
        assert_eq!(ttl(base), want, "{base}");
    }
    for bad in [
        "kw_put t ( a ) kw_rows ( 1 ) kw_ttl 0",
        "kw_put t ( a ) kw_rows ( 1 ) kw_ttl -5",
        "kw_put t ( a ) kw_rows ( 1 ) kw_ttl",
        "kw_make kw_doc d kw_ttl 0",
    ] {
        assert!(l.parse(bad).is_err(), "{bad}");
    }
    let mut old = serde_json::to_value(l.parse("kw_put t ( a ) kw_rows ( 1 )").unwrap()).unwrap();
    old["Insert"].as_object_mut().unwrap().remove("ttl");
    assert!(matches!(
        serde_json::from_value::<Op>(old).unwrap(),
        Op::Insert { ttl: None, .. }
    ));
}
