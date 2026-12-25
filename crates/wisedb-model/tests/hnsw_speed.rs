//! Day 59: kernels sahi hisaab dete hain, aur speed flags jawab nahi badalte.

use proptest::prelude::*;
use wisedb_model::simd::{kernels, Kind};
use wisedb_model::{FlatIndex, Hnsw, HnswOptions, HnswParams, Metric, SearchStats};

// Deterministic vectors, `[-0.5, 0.5)` mein.
fn vector(dim: usize, seed: u64) -> Vec<f32> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
    (0..dim)
        .map(|_| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((x >> 40) as f32 / 16_777_216.0) - 0.5
        })
        .collect()
}

fn build(metric: Metric, dim: usize, n: u64, options: HnswOptions) -> Hnsw {
    let mut g = Hnsw::with_options(dim, metric, HnswParams::default(), options).expect("new");
    for i in 0..n {
        g.insert(i, vector(dim, i)).expect("insert");
    }
    g
}

fn ids(g: &Hnsw, q: &[f32], k: usize, ef: usize) -> Vec<u64> {
    let hits = g.search(q, k, ef, None).expect("search");
    hits.into_iter().map(|h| h.0).collect()
}

fn recall(g: &Hnsw, metric: Metric, dim: usize, n: u64) -> f64 {
    let mut flat = FlatIndex::new(dim, metric);
    for i in 0..n {
        flat.insert(i, vector(dim, i)).expect("insert");
    }
    let mut found = 0;
    for q in 0..50u64 {
        let query = vector(dim, 1_000_000 + q);
        let truth: Vec<u64> = flat
            .search(&query, 10, None)
            .expect("flat")
            .into_iter()
            .map(|h| h.0)
            .collect();
        found += ids(g, &query, 10, 100)
            .iter()
            .filter(|i| truth.contains(i))
            .count();
    }
    found as f64 / 500.0
}

proptest! {
    // Har kernel (jo is CPU par hai) seedhe loop se 1e-4 relative ke andar. Lambai 0..200: saare tail raaste.
    #[test]
    fn kernels_match_naive(pairs in prop::collection::vec((-100f32..100.0, -100f32..100.0), 0..200)) {
        let a: Vec<f32> = pairs.iter().map(|p| p.0).collect();
        let b: Vec<f32> = pairs.iter().map(|p| p.1).collect();
        let l2: f64 = pairs.iter().map(|p| (f64::from(p.0) - f64::from(p.1)).powi(2)).sum();
        let dot: f64 = pairs.iter().map(|p| f64::from(p.0) * f64::from(p.1)).sum();
        // Dot mein cancel ho sakta hai: farq ko terms ke jod se naapo.
        let scale: f64 = pairs.iter().map(|p| (f64::from(p.0) * f64::from(p.1)).abs()).sum();
        for kind in [Kind::Portable, Kind::Avx2, Kind::Avx512, Kind::Neon] {
            let Some(k) = kernels(kind) else { continue };
            let got = f64::from((k.l2sq)(&a, &b));
            prop_assert!((got - l2).abs() <= 1e-4 * l2.max(1.0), "{kind:?} l2 {got} vs {l2}");
            let got = f64::from((k.dot)(&a, &b));
            prop_assert!((got - dot).abs() <= 1e-4 * scale.max(1.0), "{kind:?} dot {got} vs {dot}");
        }
    }
}

#[test]
fn unequal_lengths_stop_at_the_shorter_one() {
    let a = vec![1.0f32; 100];
    let b = vec![3.0f32; 37];
    for kind in [Kind::Portable, Kind::Avx2, Kind::Avx512, Kind::Neon] {
        let Some(k) = kernels(kind) else { continue };
        assert_eq!((k.l2sq)(&a, &b), 37.0 * 4.0, "{kind:?}");
        assert_eq!((k.dot)(&b, &a), 37.0 * 3.0, "{kind:?}");
    }
}

// Layout, pool, prefetch aur sorted queue sirf speed hain: graph, jawab aur counters bilkul same.
#[test]
fn speed_flags_do_not_change_answers() {
    let base = HnswOptions::legacy();
    let old = build(Metric::L2, 20, 1_500, base);
    let variants = [
        HnswOptions {
            flat_vectors: true,
            ..base
        },
        HnswOptions {
            flat_links: true,
            ..base
        },
        HnswOptions {
            visited_pool: true,
            ..base
        },
        HnswOptions {
            prefetch: true,
            ..base
        },
        HnswOptions {
            sorted_queue: true,
            ..base
        },
        HnswOptions {
            simd: false,
            ..HnswOptions::default()
        },
    ];
    for options in variants {
        let new = build(Metric::L2, 20, 1_500, options);
        new.check_invariants().expect("invariants");
        for q in 0..30u64 {
            let query = vector(20, 500_000 + q);
            for ef in [10, 64, 200] {
                let (mut a, mut b) = (SearchStats::default(), SearchStats::default());
                let x = old
                    .search_with_stats(&query, 10, ef, None, &mut a)
                    .expect("old");
                let y = new
                    .search_with_stats(&query, 10, ef, None, &mut b)
                    .expect("new");
                assert_eq!(x, y, "{options:?} ef={ef}");
                assert_eq!(a, b, "{options:?} ef={ef}");
            }
        }
    }
}

#[test]
fn default_options_keep_recall_for_every_metric() {
    for metric in [Metric::L2, Metric::Cosine, Metric::Dot] {
        let new = recall(
            &build(metric, 24, 2_000, HnswOptions::default()),
            metric,
            24,
            2_000,
        );
        let old = recall(
            &build(metric, 24, 2_000, HnswOptions::legacy()),
            metric,
            24,
            2_000,
        );
        assert!(new >= old - 0.02, "{metric:?}: {new} vs {old}");
        assert!(new > 0.8, "{metric:?}: {new}");
    }
}

#[test]
fn cosine_normalized_keeps_distances_and_zero_vector_rule() {
    let mut g = Hnsw::new(3, Metric::Cosine, HnswParams::default()).expect("new");
    g.insert(1, vec![10.0, 0.0, 0.0]).expect("insert"); // lambai se farq nahi
    g.insert(2, vec![0.0, 0.5, 0.0]).expect("insert");
    g.insert(3, vec![0.0, 0.0, 0.0]).expect("insert"); // zero vector
    let hits = g.search(&[2.0, 0.0, 0.0], 3, 10, None).expect("search");
    assert_eq!(hits[0].0, 1);
    assert!(hits[0].1.abs() < 1e-6, "{hits:?}");
    // 2 aur 3 dono distance 1.0 (seedha kon / zero).
    assert!(
        (hits[1].1 - 1.0).abs() < 1e-6 && (hits[2].1 - 1.0).abs() < 1e-6,
        "{hits:?}"
    );
    // Zero query: sab 1.0.
    let zero = g.search(&[0.0; 3], 3, 10, None).expect("search");
    assert!(zero.iter().all(|h| h.1 == 1.0), "{zero:?}");
}

#[test]
fn flat_layout_pads_without_changing_the_vector() {
    // dim 17: padding 32 tak. Distance sirf asli 17 values se.
    let mut g = Hnsw::new(17, Metric::L2, HnswParams::default()).expect("new");
    g.insert(7, vec![1.0; 17]).expect("insert");
    let hits = g.search(&[0.0; 17], 1, 10, None).expect("search");
    assert_eq!(hits, vec![(7, 17.0f32.sqrt())]);
}

// u16 epoch ghoomne par purane stamps naye jaise na dikhein.
#[test]
fn visited_epoch_wrap_is_safe() {
    // Do door-door guchhe; build alag thread par taaki is thread ka epoch 0 se shuru ho.
    let g = std::thread::spawn(|| {
        let mut g = Hnsw::new(4, Metric::L2, HnswParams::default()).expect("new");
        for i in 0..400u64 {
            let mut v = vector(4, i);
            if i % 2 == 1 {
                v[0] += 100.0;
            }
            g.insert(i, v).expect("insert");
        }
        g
    })
    .join()
    .expect("build");
    let (near, far) = (vec![0.0; 4], vec![100.0, 0.0, 0.0, 0.0]);
    let first = ids(&g, &near, 10, 20); // epoch 1: pehle guchhe par stamp
                                        // Epoch 2..=65535 sirf doosre guchhe par.
    for _ in 0..u16::MAX - 1 {
        g.search(&far, 1, 1, None).expect("search");
    }
    // Ab epoch wapas 1 par.
    assert_eq!(ids(&g, &near, 10, 20), first);
}

#[cfg(feature = "vec-f16")]
#[test]
fn f16_storage_halves_memory_and_keeps_recall() {
    let f16 = HnswOptions {
        f16: true,
        ..HnswOptions::default()
    };
    let half = build(Metric::L2, 64, 2_000, f16);
    let full = build(Metric::L2, 64, 2_000, HnswOptions::default());
    assert!(half.memory_bytes() + 2_000 * 100 < full.memory_bytes());
    assert!(recall(&half, Metric::L2, 64, 2_000) > recall(&full, Metric::L2, 64, 2_000) - 0.03);
}

#[cfg(not(feature = "vec-f16"))]
#[test]
fn f16_without_feature_is_an_error() {
    let f16 = HnswOptions {
        f16: true,
        ..HnswOptions::default()
    };
    assert!(Hnsw::with_options(4, Metric::L2, HnswParams::default(), f16).is_err());
}

// Benchmark ka A/B isi par tika hai: relayout se graph aur jawab nahi badalte.
#[test]
fn relayout_keeps_graph_and_answers() {
    let mut base = build(Metric::L2, 20, 1_500, HnswOptions::default());
    base.delete(3);
    base.delete(700);
    // Kernel wahi rakho (portable alag last bit deta hai): sirf layout / pool / prefetch badlein.
    let nested = HnswOptions {
        simd: true,
        ..HnswOptions::legacy()
    };
    for options in [nested, HnswOptions::default()] {
        let copy = base.relayout(options).expect("relayout");
        copy.check_invariants().expect("invariants");
        assert_eq!(copy.len(), base.len());
        assert!(!copy.contains(3));
        for q in 0..30u64 {
            let query = vector(20, 700_000 + q);
            let (mut a, mut b) = (SearchStats::default(), SearchStats::default());
            let x = base
                .search_with_stats(&query, 10, 80, None, &mut a)
                .expect("base");
            let y = copy
                .search_with_stats(&query, 10, 80, None, &mut b)
                .expect("copy");
            assert_eq!(x, y, "{options:?}");
            assert_eq!(a, b, "{options:?}");
        }
    }
}

#[test]
fn relayout_cosine_normalizes_but_cannot_undo_it() {
    let raw = HnswOptions {
        normalize_cosine: false,
        ..HnswOptions::default()
    };
    let base = build(Metric::Cosine, 24, 1_000, raw);
    let normalized = base.relayout(HnswOptions::default()).expect("normalize");
    let q = vector(24, 42);
    assert_eq!(ids(&base, &q, 10, 100), ids(&normalized, &q, 10, 100));
    assert!(normalized.relayout(raw).is_err());
}
