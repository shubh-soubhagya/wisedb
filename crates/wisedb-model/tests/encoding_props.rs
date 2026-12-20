//! Day 15 checkpoint: `a < b` (Datum) <=> `enc(a) < enc(b)` (bytes). Plus roundtrip, composite, Desc, hostile input.

use proptest::prelude::*;
use wisedb_model::encoding::decode_datum_desc;
use wisedb_model::keys::prefix_end;
use wisedb_model::{
    decode_datum, decode_key, encode_datum, encode_key, encode_key_datum, Datum, SortOrder,
};

fn keyable() -> impl Strategy<Value = Datum> {
    prop_oneof![
        Just(Datum::Null),
        any::<bool>().prop_map(Datum::Bool),
        any::<i64>().prop_map(Datum::Int),
        prop_oneof![
            any::<f64>(),
            Just(f64::NAN),
            Just(-0.0),
            Just(0.0),
            Just(f64::INFINITY)
        ]
        .prop_map(Datum::Float),
        // Zero bytes aur chhote alphabet: prefix/escape edge cases zyada hit hon.
        proptest::collection::vec(
            prop_oneof![Just(0u8), Just(1), Just(0xFF), any::<u8>()],
            0..6
        )
        .prop_map(Datum::Bytes),
        "[a\u{0}b]{0,5}".prop_map(Datum::Text),
        any::<String>().prop_map(Datum::Text),
    ]
}

fn enc(d: &Datum, o: SortOrder) -> Vec<u8> {
    let mut v = Vec::new();
    encode_key_datum(&mut v, d, o).unwrap();
    v
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    // THE checkpoint.
    #[test]
    fn order_is_preserved(a in keyable(), b in keyable()) {
        prop_assert_eq!(a.cmp(&b), enc(&a, SortOrder::Asc).cmp(&enc(&b, SortOrder::Asc)));
    }

    #[test]
    fn desc_reverses_order(a in keyable(), b in keyable()) {
        prop_assert_eq!(b.cmp(&a), enc(&a, SortOrder::Desc).cmp(&enc(&b, SortOrder::Desc)));
    }

    // Composite key tuple-order se mel khaye (koi encoding "bleed" na kare).
    #[test]
    fn composite_matches_vec_order(
        a in proptest::collection::vec(keyable(), 0..4),
        b in proptest::collection::vec(keyable(), 0..4),
    ) {
        prop_assert_eq!(a.cmp(&b), encode_key(&a).unwrap().cmp(&encode_key(&b).unwrap()));
    }

    #[test]
    fn key_roundtrip(a in proptest::collection::vec(keyable(), 0..5)) {
        let back = decode_key(&encode_key(&a).unwrap()).unwrap();
        prop_assert_eq!(a, back);
    }

    #[test]
    fn desc_roundtrip(a in keyable()) {
        let bytes = enc(&a, SortOrder::Desc);
        let mut s = &bytes[..];
        prop_assert_eq!(decode_datum_desc(&mut s).unwrap(), a);
        prop_assert!(s.is_empty());
    }

    // Json/Vector sahit sab value encode->decode roundtrip (key ke bina).
    #[test]
    fn value_roundtrip(v in proptest::collection::vec(any::<f32>().prop_filter("no nan", |f| !f.is_nan()), 0..8),
                       j in any::<i64>()) {
        for d in [Datum::Vector(v.clone()), Datum::Json(serde_json::json!({"a": j, "b": [1, 2]}))] {
            let mut out = Vec::new();
            encode_datum(&mut out, &d);
            let mut s = &out[..];
            prop_assert_eq!(decode_datum(&mut s).unwrap(), d);
            prop_assert!(s.is_empty());
        }
    }

    // Kharab/katey bytes par error ya Ok, kabhi panic nahi.
    #[test]
    fn hostile_input_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        let _ = decode_key(&bytes);
        let mut s = &bytes[..];
        let _ = decode_datum(&mut s);
    }

    #[test]
    fn truncated_is_error_or_prefix_safe(a in proptest::collection::vec(keyable(), 1..4), cut in 0usize..40) {
        let full = encode_key(&a).unwrap();
        let cut = cut.min(full.len());
        let _ = decode_key(&full[..cut]); // panic nahi
    }

    #[test]
    fn prefix_end_bounds_all_extensions(p in proptest::collection::vec(any::<u8>(), 1..6),
                                        ext in proptest::collection::vec(any::<u8>(), 0..6)) {
        let mut k = p.clone();
        k.extend(ext);
        match prefix_end(&p) {
            Some(end) => prop_assert!(k < end),
            None => prop_assert!(p.iter().all(|b| *b == 0xFF)),
        }
    }
}

#[test]
fn json_and_vector_are_not_keyable() {
    assert!(encode_key(&[Datum::Json(serde_json::json!(1))]).is_err());
    assert!(encode_key(&[Datum::Vector(vec![1.0])]).is_err());
}

#[test]
fn nan_is_canonical_and_zero_signs_differ_consistently() {
    let n1 = Datum::Float(f64::NAN);
    let n2 = Datum::Float(-f64::NAN);
    assert_eq!(enc(&n1, SortOrder::Asc), enc(&n2, SortOrder::Asc));
    assert!(enc(&Datum::Float(-0.0), SortOrder::Asc) < enc(&Datum::Float(0.0), SortOrder::Asc));
}

#[test]
fn bogus_vector_length_does_not_allocate() {
    // tag 0x07, len = u32::MAX, koi data nahi.
    let bytes = [0x07, 0xFF, 0xFF, 0xFF, 0xFF];
    let mut s = &bytes[..];
    assert!(decode_datum(&mut s).is_err());
}
