//! Day 37: prepare + bind. Values kabhi lex/parse nahi hoti.

use wisedb_lang::{Language, Op, PreparedCache};
use wisedb_model::Datum;

fn lang() -> Language {
    Language::from_toml(include_str!("../../../lang/test.lang.toml")).unwrap()
}

fn text(s: &str) -> Datum {
    Datum::Text(s.into())
}

// Bind ka nateeja wahi Op jo seedha likhne par banta; params bayein se dayein, statements ke paar.
#[test]
fn bound_statements_equal_the_literal_ones() {
    let l = lang();
    let p = l
        .prepare("kw_put t ( id, v ) kw_rows (kw_arg, kw_arg), (kw_arg, 'x'); kw_get kw_all kw_from t kw_when id == kw_arg kw_cap kw_arg")
        .unwrap();
    assert_eq!((p.param_count(), p.statement_count()), (5, 2));
    let ops = l
        .bind(
            &p,
            &[
                Datum::Int(1),
                text("a"),
                Datum::Int(2),
                Datum::Int(1),
                Datum::Int(10),
            ],
        )
        .unwrap();
    let want = l
        .parse_script("kw_put t ( id, v ) kw_rows (1, 'a'), (2, 'x'); kw_get kw_all kw_from t kw_when id == 1 kw_cap 10")
        .unwrap();
    assert_eq!(ops, want);
}

// Injection: value mein quote, statement ka ant aur command ke words: sirf data.
#[test]
fn a_hostile_value_stays_a_value() {
    let l = lang();
    let p = l.prepare("kw_put t ( id, v ) kw_rows (1, kw_arg)").unwrap();
    let evil = "'); kw_del kw_from t kw_when id == 1; --";
    let ops = l.bind(&p, &[text(evil)]).unwrap();
    assert_eq!(ops.len(), 1);
    let Op::Insert { rows, .. } = &ops[0] else {
        panic!("{ops:?}");
    };
    assert_eq!(rows[0][1], text(evil));
}

// Vector param seedha binary; vector slot mein dusri kism mana.
#[test]
fn vectors_bind_without_text() {
    let l = lang();
    let parsed = l.parse("kw_near 3 kw_in t . emb kw_to [1.0, 2.0]");
    let Ok(want) = parsed else {
        // Test language mein nearest ka dhancha alag ho to yahin fail hona chahiye.
        panic!("{parsed:?}");
    };
    let p = l
        .prepare("kw_near kw_arg kw_in t . emb kw_to kw_arg")
        .unwrap();
    let ops = l
        .bind(&p, &[Datum::Int(3), Datum::Vector(vec![1.0, 2.0])])
        .unwrap();
    assert_eq!(ops, vec![want]);
    let err = l.bind(&p, &[Datum::Int(3), text("[1,2]")]).unwrap_err();
    assert!(err.to_string().contains("vector param"), "{err}");
    let err = l
        .bind(&p, &[text("3"), Datum::Vector(vec![1.0])])
        .unwrap_err();
    assert!(err.to_string().contains("int param"), "{err}");
}

// Ginti, NaN, aam parse mein marker, aur naam ki jagah marker: sab error.
#[test]
fn wrong_counts_and_misplaced_markers_are_errors() {
    let l = lang();
    let p = l.prepare("kw_put t ( id ) kw_rows (kw_arg)").unwrap();
    assert!(l.bind(&p, &[]).is_err());
    assert!(l.bind(&p, &[Datum::Int(1), Datum::Int(2)]).is_err());
    assert!(l.bind(&p, &[Datum::Float(f64::NAN)]).is_err());
    assert!(l.bind(&p, &[Datum::Vector(vec![f32::INFINITY])]).is_err());
    assert!(l.parse("kw_put t ( id ) kw_rows (kw_arg)").is_err());
    assert!(l.prepare("kw_get kw_all kw_from kw_arg").is_err());
    assert!(l
        .prepare("kw_make kw_tbl t ( v t_vec ( kw_arg ) ) kw_key ( v )")
        .is_err());
}

// Cache: sabse purana *use* hua hatta hai, id dohraati nahi.
#[test]
fn prepared_cache_evicts_the_least_recently_used() {
    let l = lang();
    let p = l.prepare("kw_get kw_all kw_from t").unwrap();
    let mut c = PreparedCache::default();
    let a = c.insert(p.clone(), 2);
    let b = c.insert(p.clone(), 2);
    assert!(c.get(a).is_some()); // a taaza
    let d = c.insert(p, 2);
    assert!(c.get(b).is_none());
    assert!(c.get(a).is_some() && c.get(d).is_some());
    assert!(a < b && b < d);
    assert_eq!(c.len(), 2);
}

// Marker language ke kisi token se takraye to language load hi nahi hoti.
#[test]
fn a_clashing_marker_is_rejected() {
    let base = include_str!("../../../lang/test.lang.toml");
    for bad in ["==", "(", ";", "kw_get", "a b"] {
        let toml = base.replace("param = \"kw_arg\"", &format!("param = \"{bad}\""));
        assert!(Language::from_toml(&toml).is_err(), "{bad}");
    }
    let toml = base.replace("param = \"kw_arg\"", "");
    let l = Language::from_toml(&toml).unwrap();
    assert!(l.prepare("kw_put t ( id ) kw_rows (kw_arg)").is_err());
}
