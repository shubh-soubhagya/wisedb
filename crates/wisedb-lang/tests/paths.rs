//! Day 54: nested path syntax (parser). Words test language ke dummy hain; separator language file se aata hai.

use wisedb_lang::{CmpOp, Expr, IndexKind, LangError, Language, Op, PathAssign, Projection};
use wisedb_model::{Datum, JsonPath, MergeKind, PathSeg};

const LANG: &str = include_str!("../../../lang/test.lang.toml");

fn lang() -> Language {
    Language::from_toml(LANG).unwrap()
}

fn path(parts: &[&str]) -> JsonPath {
    JsonPath {
        segs: parts
            .iter()
            .map(|s| match s.parse() {
                Ok(i) => PathSeg::Index(i),
                Err(_) => PathSeg::Key((*s).into()),
            })
            .collect(),
    }
}

fn filter_of(l: &Language, cond: &str) -> Expr {
    match l
        .parse(&format!("kw_get kw_all kw_from t kw_when {cond}"))
        .unwrap()
    {
        Op::Fetch {
            filter: Some(f), ..
        } => f,
        other => panic!("{other:?}"),
    }
}

#[test]
fn filters_use_path_variants_only_for_nested_paths() {
    let l = lang();
    let cmp = |p: &[&str], op, v| Expr::PathCmp {
        path: path(p),
        op,
        value: v,
    };
    assert_eq!(
        filter_of(&l, "a.b == 'x'"),
        cmp(&["a", "b"], CmpOp::Eq, Datum::Text("x".into()))
    );
    assert_eq!(
        filter_of(&l, "tags[0] <= 3"),
        cmp(&["tags", "0"], CmpOp::Le, Datum::Int(3))
    );
    // seedha column: purana `Cmp`, taaki planner aur Raft encoding wahi rahe
    assert!(matches!(filter_of(&l, "a == 1"), Expr::Cmp { .. }));
    assert_eq!(
        filter_of(&l, "a.b kw_between 1 kw_and 2"),
        Expr::And(
            Box::new(cmp(&["a", "b"], CmpOp::Ge, Datum::Int(1))),
            Box::new(cmp(&["a", "b"], CmpOp::Le, Datum::Int(2))),
        )
    );
    assert_eq!(
        filter_of(&l, "a.b[2].c kw_has kw_yes"),
        Expr::Contains {
            path: path(&["a", "b", "2", "c"]),
            value: Datum::Bool(true)
        }
    );
    assert_eq!(
        filter_of(&l, "kw_not a.b kw_present"),
        Expr::Not(Box::new(Expr::Exists {
            path: path(&["a", "b"])
        }))
    );
    // separator ke baad reserved word bhi key hai
    assert_eq!(
        filter_of(&l, "a.kw_from kw_present"),
        Expr::Exists {
            path: path(&["a", "kw_from"])
        }
    );
}

#[test]
fn projection_and_assignments_pick_old_or_new_variants() {
    let l = lang();
    match l.parse("kw_get id, name kw_from t").unwrap() {
        Op::Fetch { cols, .. } => {
            assert_eq!(cols, Projection::Columns(vec!["id".into(), "name".into()]))
        }
        other => panic!("{other:?}"),
    }
    match l.parse("kw_get id, a.city, tags[0] kw_from t").unwrap() {
        Op::Fetch {
            cols: Projection::Paths(p),
            ..
        } => {
            let names: Vec<&str> = p.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(names, ["id", "a.city", "tags[0]"]);
            assert_eq!(p[2].path, path(&["tags", "0"]));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        l.parse("kw_chg t kw_set a == 1 kw_when id == 1").unwrap(),
        Op::Modify { .. }
    ));
    assert!(matches!(
        l.parse("kw_chg t kw_set a kw_push 1 kw_when id == 1")
            .unwrap(),
        Op::Merge { .. }
    ));
    match l
        .parse("kw_chg t kw_set n == 1, a.city == 'p', a.tags kw_push 'x' kw_when id == 7")
        .unwrap()
    {
        Op::Update { set, .. } => {
            let want = |p: &[&str], merge, value| PathAssign {
                path: path(p),
                merge,
                value,
            };
            assert_eq!(
                set,
                vec![
                    want(&["n"], None, Datum::Int(1)),
                    want(&["a", "city"], None, Datum::Text("p".into())),
                    want(
                        &["a", "tags"],
                        Some(MergeKind::SetAppend),
                        Datum::Text("x".into())
                    ),
                ]
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn values_can_be_params_but_paths_cannot() {
    let l = lang();
    let p = l
        .prepare("kw_chg t kw_set a.b == kw_arg kw_when c.d kw_has kw_arg")
        .unwrap();
    let ops = l
        .bind(&p, &[Datum::Text("v".into()), Datum::Int(2)])
        .unwrap();
    assert!(
        matches!(&ops[0], Op::Update { set, filter: Expr::Contains { value: Datum::Int(2), .. }, .. }
        if set[0].value == Datum::Text("v".into()))
    );
    for bad in [
        "kw_get kw_all kw_from t kw_when kw_arg == 1",
        "kw_get kw_all kw_from t kw_when a.kw_arg == 1",
        "kw_get kw_all kw_from t kw_when a[kw_arg] == 1",
        "kw_get a.kw_arg kw_from t",
    ] {
        let err = l.prepare(bad).unwrap_err().to_string();
        assert!(err.contains("path param nahi"), "{bad}: {err}");
    }
    assert!(l.parse("kw_get a[-1] kw_from t").is_err());
    assert!(l.parse("kw_get a[x] kw_from t").is_err());
    assert!(l.parse("kw_get a. kw_from t").is_err());
}

#[test]
fn path_length_is_limited() {
    let l = lang();
    let dotted = |n: usize| vec!["k"; n].join(".");
    assert!(l.parse(&format!("kw_get {} kw_from t", dotted(32))).is_ok());
    assert!(matches!(
        l.parse(&format!("kw_get {} kw_from t", dotted(33))),
        Err(LangError::Parse { .. })
    ));
}

#[test]
fn separator_comes_from_the_language_file_and_is_optional() {
    let arrow = LANG.replace("path_sep = \".\"", "path_sep = \"->\"");
    let l = Language::from_toml(&arrow).unwrap();
    match l.parse("kw_get a->b[1] kw_from t").unwrap() {
        Op::Fetch {
            cols: Projection::Paths(p),
            ..
        } => assert_eq!(p[0].name, "a->b[1]"),
        other => panic!("{other:?}"),
    }
    // purani language file (path_sep / contains / exists ke bina) bhi load hoti hai
    let old: String = LANG
        .lines()
        .filter(|line| {
            !["path_sep", "contains =", "exists ="]
                .iter()
                .any(|p| line.starts_with(p))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let l = Language::from_toml(&old).unwrap();
    assert!(l.parse("kw_get kw_all kw_from t kw_when a == 1").is_ok());
    assert!(l.parse("kw_get a.b kw_from t").is_err());
    assert!(l
        .parse("kw_get kw_all kw_from t kw_when a kw_has 1")
        .is_err());
    // brackets fixed punctuation hain
    assert!(l.parse("kw_get a[0] kw_from t").is_ok());
    // separator brackets / comma jaisa nahi ho sakta
    for bad in ["[", ",", "(", ";"] {
        let text = LANG.replace("path_sep = \".\"", &format!("path_sep = \"{bad}\""));
        assert!(Language::from_toml(&text).is_err(), "{bad}");
    }
    // contains / exists ke words naam nahi ban sakte
    assert!(lang().is_reserved("kw_has") && lang().is_reserved("kw_present"));
}

// Raft log mein `Op` JSON ban kar jaata hai: purane variants ka roop wahi rehna chahiye, naye wapas padhe jaane chahiye.
#[test]
fn op_encoding_keeps_old_shapes_and_round_trips_new_ones() {
    let old = r#"{"Modify":{"table":"t","set":[["a",{"Int":1}]],"filter":{"Cmp":{"col":"id","op":"Eq","value":{"Int":1}}}}}"#;
    let l = lang();
    let op = l.parse("kw_chg t kw_set a == 1 kw_when id == 1").unwrap();
    assert_eq!(serde_json::to_string(&op).unwrap(), old);
    assert_eq!(serde_json::from_str::<Op>(old).unwrap(), op);
    for text in [
        "kw_chg t kw_set a.b[0] == 1, c kw_push 'x' kw_when d.e kw_present",
        "kw_get a.b kw_from t kw_when a.b > 1 kw_and c kw_has 2",
    ] {
        let op = l.parse(text).unwrap();
        let bytes = serde_json::to_vec(&op).unwrap();
        assert_eq!(serde_json::from_slice::<Op>(&bytes).unwrap(), op);
    }
}

// Day 55: inverted index command. Path param nahi ho sakta, purani language file (command ke bina) load hoti hai.
#[test]
fn inverted_index_command_parses_and_is_optional() {
    let l = lang();
    let kind = |text: &str| match l.parse(text).unwrap() {
        Op::CreateIndex { table, kind, .. } => (table, kind),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        kind("kw_make kw_inv c"),
        ("c".into(), IndexKind::Inverted { path: None })
    );
    let (_, k) = kind("kw_make kw_inv c . meta.tags");
    let IndexKind::Inverted { path: Some(p) } = &k else {
        panic!("{k:?}")
    };
    assert_eq!(p.text("."), "meta.tags");
    assert!(l.parse("kw_make kw_inv c . kw_arg").is_err());
    assert!(l.parse("kw_make kw_inv c .").is_err());
    let op = l.parse("kw_make kw_inv c . a[0].b").unwrap();
    let bytes = serde_json::to_vec(&op).unwrap();
    assert_eq!(serde_json::from_slice::<Op>(&bytes).unwrap(), op);

    let start = LANG.find("[commands.create_inverted_index]").unwrap();
    let end = LANG.find("[commands.create_hnsw]").unwrap();
    let old = format!("{}{}", &LANG[..start], &LANG[end..]);
    let l = Language::from_toml(&old).unwrap();
    assert!(l.parse("kw_make kw_inv c").is_err());
    assert!(l.parse("kw_make kw_idx t . a").is_ok());
    // `path` slot sirf inverted index par, aur inverted `col` nahi leta
    for (from, to) in [
        ("index = \"inverted\"", "index = \"secondary\""),
        ("[ . <path:path> ]", ". <col:ident>"),
    ] {
        assert!(
            Language::from_toml(&LANG.replace(from, to)).is_err(),
            "{to}"
        );
    }
}
