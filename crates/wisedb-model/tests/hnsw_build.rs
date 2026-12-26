//! Day 60: parallel build, reorder, ef auto-tune aur early termination.

use wisedb_model::{FlatIndex, Hnsw, HnswOptions, HnswParams, Metric, Reorder, SearchStats};

const DIM: usize = 16;

// Guchhe wale deterministic vectors (asli embeddings jaisa).
fn vector(seed: u64) -> Vec<f32> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
    let mut next = move || {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (x >> 40) as f32 / 16_777_216.0 - 0.5
    };
    (0..DIM).map(|_| next() + next()).collect()
}

fn empty() -> Hnsw {
    Hnsw::new(DIM, Metric::L2, HnswParams::default()).expect("new")
}

fn items(n: u64) -> Vec<(u64, Vec<f32>)> {
    (0..n).map(|i| (i, vector(i))).collect()
}

// recall@10, `skip` wale (deleted) ids ke bina.
fn recall(g: &Hnsw, n: u64, ef: usize, skip: impl Fn(u64) -> bool) -> f64 {
    let mut flat = FlatIndex::new(DIM, Metric::L2);
    for (i, v) in items(n) {
        if !skip(i) {
            flat.insert(i, v).expect("insert");
        }
    }
    let mut found = 0;
    for q in 0..100u64 {
        let query = vector(5_000_000 + q);
        let truth: Vec<u64> = flat
            .search(&query, 10, None)
            .expect("flat")
            .into_iter()
            .map(|h| h.0)
            .collect();
        let got = g.search(&query, 10, ef, None).expect("search");
        found += got.iter().filter(|h| truth.contains(&h.0)).count();
    }
    found as f64 / 1000.0
}

fn answers(g: &Hnsw, ef: usize) -> Vec<Vec<(u64, f32)>> {
    (0..50u64)
        .map(|q| {
            g.search(&vector(9_000_000 + q), 10, ef, None)
                .expect("search")
        })
        .collect()
}

#[test]
fn parallel_build_is_as_good_as_sequential() {
    let mut seq = empty();
    seq.insert_bulk(items(6_000), 1).expect("bulk");
    let mut par = empty();
    par.insert_bulk(items(6_000), 8).expect("bulk");
    par.check_invariants().expect("invariants");
    assert_eq!(par.len(), 6_000);
    let (a, b) = (
        recall(&seq, 6_000, 40, |_| false),
        recall(&par, 6_000, 40, |_| false),
    );
    assert!(b > a - 0.02 && b > 0.85, "seq {a} par {b}");
    // Har vector khud ko dhoondh leta hai (koi node graph se kata nahi).
    let lost = (0..6_000u64)
        .filter(|&i| par.search(&vector(i), 1, 64, None).expect("search")[0].0 != i)
        .count();
    assert!(lost <= 6, "{lost} nodes nahi mile");
}

#[test]
fn single_thread_bulk_is_the_same_graph_as_one_by_one_inserts() {
    let mut one = empty();
    for (i, v) in items(2_000) {
        one.insert(i, v).expect("insert");
    }
    let mut bulk = empty();
    bulk.insert_bulk(items(2_000), 1).expect("bulk");
    assert_eq!(answers(&one, 30), answers(&bulk, 30));
}

#[test]
fn bulk_on_a_filled_graph_with_updates_and_a_bad_vector() {
    let mut g = empty();
    g.insert_bulk(items(1_500), 4).expect("first");
    // Galat vector beech mein: kuch bhi nahi judta.
    let mut bad = vec![(1_500, vector(1_500)), (1_501, vec![0.0; 3])];
    assert!(g.insert_bulk(bad.clone(), 4).is_err());
    assert_eq!(g.len(), 1_500);
    // Id 7 dobara (batch mein do baar bhi): aakhri wala jeetta hai.
    bad = items(3_000).split_off(1_500);
    bad.push((7, vector(111_111)));
    bad.push((7, vector(222_222)));
    g.insert_bulk(bad, 4).expect("second");
    g.check_invariants().expect("invariants");
    assert_eq!(g.len(), 3_000);
    let hit = g.search(&vector(222_222), 1, 64, None).expect("search");
    assert_eq!(hit[0], (7, 0.0));
}

#[test]
fn reorder_keeps_answers_and_brings_neighbours_closer() {
    for kind in [Reorder::Bfs, Reorder::Rcm] {
        let mut g = empty();
        g.insert_bulk(items(3_000), 1).expect("bulk");
        for i in (0..3_000).step_by(7) {
            g.delete(i);
        }
        let (before, gap) = (answers(&g, 100), g.mean_link_gap());
        g.reorder(kind);
        g.check_invariants().expect("invariants");
        assert_eq!(answers(&g, 100), before, "{kind:?}");
        assert!(
            g.mean_link_gap() < gap * 0.95,
            "{kind:?}: {gap} -> {}",
            g.mean_link_gap()
        );
        assert!(!g.contains(7) && g.contains(8));
        assert!(recall(&g, 3_000, 64, |i| i % 7 == 0) > 0.9);
        // Reorder ke baad insert aur delete chalte hain.
        g.insert(9_999, vector(9_999)).expect("insert");
        assert_eq!(
            g.search(&vector(9_999), 1, 64, None).expect("search")[0].0,
            9_999
        );
        // Delete sahi node par lage (external id -> naya node).
        assert!(g.delete(8));
        let near = g.search(&vector(8), 5, 64, None).expect("search");
        assert!(near.iter().all(|h| h.0 != 8), "{near:?}");
    }
    empty().reorder(Reorder::Rcm); // khaali graph
}

#[test]
fn auto_tuned_ef_reaches_the_target_on_other_queries() {
    // M chhota: recall ef par sach mein nirbhar ho.
    let params = HnswParams {
        m: 6,
        ef_construction: 60,
        ..HnswParams::default()
    };
    let mut g = Hnsw::new(DIM, Metric::L2, params).expect("new");
    g.insert_bulk(items(5_000), 1).expect("bulk");
    let low = g.tune_ef(0.80, 10, 200).unwrap();
    let high = g.tune_ef(0.98, 10, 200).unwrap();
    assert!(high > low, "low {low} high {high}");
    for (ef, target) in [(low, 0.80), (high, 0.98)] {
        // `recall` ke queries tune ke samples se alag hain.
        let got = recall(&g, 5_000, ef, |_| false);
        assert!(got >= target - 0.05, "ef {ef}: {got} < {target}");
    }
    // Zarurat se bahut bada ef nahi: aadhe par target chhoot-ta hai.
    assert!(recall(&g, 5_000, high / 2, |_| false) < 0.985);
    // Bahut chhota index: k hi kaafi.
    let mut tiny = empty();
    tiny.insert_bulk(items(5), 1).expect("bulk");
    assert_eq!(tiny.tune_ef(0.99, 10, 200), Some(10));
}

// `ef` recall@10 par chuna jaata hai; bade `k` wali query ko `ef_for_k` se bhi target milna chahiye.
#[test]
fn tuned_ef_scaled_for_large_k_still_reaches_the_target() {
    assert_eq!(Hnsw::ef_for_k(37, 1), 37);
    assert_eq!(Hnsw::ef_for_k(37, 10), 37);
    assert_eq!(Hnsw::ef_for_k(10, 11), 64); // floor
    assert_eq!(Hnsw::ef_for_k(37, 25), 93); // 92.5 upar ko
    assert_eq!(Hnsw::ef_for_k(100, 50), 500);
    assert_eq!(Hnsw::ef_for_k(4_000, 100), 4_096); // cap
    let params = HnswParams {
        m: 6,
        ef_construction: 60,
        ..HnswParams::default()
    };
    let mut g = Hnsw::new(DIM, Metric::L2, params).expect("new");
    g.insert_bulk(items(5_000), 1).expect("bulk");
    let ef = Hnsw::ef_for_k(g.tune_ef(0.90, 10, 200).unwrap(), 50);
    let mut flat = FlatIndex::new(DIM, Metric::L2);
    for (i, v) in items(5_000) {
        flat.insert(i, v).expect("insert");
    }
    let mut found = 0;
    for q in 0..100u64 {
        let query = vector(5_000_000 + q);
        let truth: Vec<u64> = flat
            .search(&query, 50, None)
            .expect("flat")
            .iter()
            .map(|h| h.0)
            .collect();
        let got = g.search(&query, 50, ef, None).expect("search");
        found += got.iter().filter(|h| truth.contains(&h.0)).count();
    }
    assert!(found as f64 / 5_000.0 >= 0.90, "ef {ef}: {found}/5000");
}

#[test]
fn early_termination_does_less_work() {
    let build = |patience| {
        let options = HnswOptions {
            patience,
            ..HnswOptions::default()
        };
        let mut g =
            Hnsw::with_options(DIM, Metric::L2, HnswParams::default(), options).expect("new");
        g.insert_bulk(items(4_000), 1).expect("bulk");
        g
    };
    let (off, huge, small) = (build(0), build(100_000), build(8));
    // Graph build par patience ka asar nahi, aur bahut bada patience = band.
    assert_eq!(answers(&off, 200), answers(&huge, 200));
    let work = |g: &Hnsw| {
        let mut st = SearchStats::default();
        for q in 0..50u64 {
            let got = g
                .search_with_stats(&vector(9_000_000 + q), 10, 200, None, &mut st)
                .expect("search");
            assert_eq!(got.len(), 10);
        }
        st.distance_computations
    };
    assert!(
        work(&small) * 3 < work(&off) * 2,
        "{} vs {}",
        work(&small),
        work(&off)
    );
    let r = recall(&small, 4_000, 200, |_| false);
    assert!(r > 0.8 && r <= recall(&off, 4_000, 200, |_| false), "{r}");
}
