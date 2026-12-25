//! HNSW tests: recall vs FlatIndex, invariants, delete/update/filter, determinism, exactness on tiny graphs.

use std::collections::HashSet;

use proptest::prelude::*;
use wisedb_model::{FlatIndex, Hnsw, HnswParams, Metric};

// Chhota deterministic generator (tests ko `rand` ki zaroorat nahi).
struct Lcg(u64);
impl Lcg {
    fn f(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32 / 16_777_216.0) - 0.5
    }
    fn vec(&mut self, dim: usize) -> Vec<f32> {
        (0..dim).map(|_| self.f()).collect()
    }
}

// Debug build mein (workspace `cargo test`) graph banana dheema hai: chhota size. `--release` par poora.
fn scale(n: usize) -> usize {
    if cfg!(debug_assertions) {
        n / 4
    } else {
        n
    }
}

fn recall(metric: Metric, n: usize, dim: usize, ef: usize) -> f64 {
    let mut rng = Lcg(42);
    let mut h = Hnsw::new(dim, metric, HnswParams::default()).unwrap();
    let mut flat = FlatIndex::new(dim, metric);
    for id in 0..n as u64 {
        let v = rng.vec(dim);
        h.insert(id, v.clone()).unwrap();
        flat.insert(id, v).unwrap();
    }
    h.check_invariants().unwrap();
    let (mut hit, mut total) = (0, 0);
    for _ in 0..50 {
        let q = rng.vec(dim);
        let truth: HashSet<u64> = flat
            .search(&q, 10, None)
            .unwrap()
            .into_iter()
            .map(|(i, _)| i)
            .collect();
        let got = h.search(&q, 10, ef, None).unwrap();
        assert_eq!(got.len(), 10);
        hit += got.iter().filter(|(i, _)| truth.contains(i)).count();
        total += 10;
    }
    hit as f64 / total as f64
}

#[test]
fn recall_at_10_is_high_for_all_metrics() {
    for metric in [Metric::L2, Metric::Cosine, Metric::Dot] {
        let r = recall(metric, scale(3000), 32, 64);
        println!("{metric:?} recall@10 = {r:.3}");
        // Dot (unnormalised) HNSW ke liye mushkil metric hai; L2/Cosine par 0.9+ chahiye.
        let floor = if metric == Metric::Dot { 0.6 } else { 0.9 };
        assert!(r >= floor, "{metric:?} recall {r}");
    }
}

#[test]
fn larger_ef_does_not_reduce_recall() {
    let low = recall(Metric::L2, scale(2000), 32, 10);
    let high = recall(Metric::L2, scale(2000), 32, 128);
    assert!(high >= low, "ef=128 ({high}) < ef=10 ({low})");
    assert!(high > 0.95);
}

#[test]
fn empty_single_and_k_edges() {
    let mut h = Hnsw::new(2, Metric::L2, HnswParams::default()).unwrap();
    assert!(h.search(&[0.0, 0.0], 5, 10, None).unwrap().is_empty());
    h.insert(7, vec![1.0, 1.0]).unwrap();
    assert_eq!(h.search(&[0.0, 0.0], 5, 10, None).unwrap().len(), 1); // k > n
    assert!(h.search(&[0.0, 0.0], 0, 10, None).unwrap().is_empty());
    assert!(h.search(&[0.0], 1, 10, None).is_err()); // dim
    assert!(h.search(&[f32::NAN, 0.0], 1, 10, None).is_err());
    assert!(h.insert(8, vec![f32::INFINITY, 0.0]).is_err());
    assert!(h.insert(8, vec![1.0]).is_err());
    assert!(Hnsw::new(0, Metric::L2, HnswParams::default()).is_err());
    assert!(Hnsw::new(
        2,
        Metric::L2,
        HnswParams {
            m: 1,
            ..HnswParams::default()
        }
    )
    .is_err());
}

#[test]
fn delete_update_and_reinsert() {
    let mut rng = Lcg(1);
    let mut h = Hnsw::new(8, Metric::L2, HnswParams::default()).unwrap();
    let mut vs = Vec::new();
    for id in 0..200u64 {
        let v = rng.vec(8);
        h.insert(id, v.clone()).unwrap();
        vs.push(v);
    }
    // Nearest khud hai; delete ke baad nahi aana chahiye.
    let q = vs[50].clone();
    assert_eq!(h.search(&q, 1, 64, None).unwrap()[0].0, 50);
    assert!(h.delete(50));
    assert!(!h.delete(50));
    assert!(!h.contains(50));
    assert_eq!(h.len(), 199);
    assert!(h
        .search(&q, 10, 64, None)
        .unwrap()
        .iter()
        .all(|(i, _)| *i != 50));
    // Update: id 60 ko q ke paas le aao.
    h.insert(60, q.clone()).unwrap();
    assert_eq!(h.len(), 199);
    let top = h.search(&q, 1, 64, None).unwrap()[0];
    assert_eq!((top.0, top.1), (60, 0.0));
    // Delete hue id wapas insert.
    h.insert(50, q.clone()).unwrap();
    assert_eq!(h.len(), 200);
    h.check_invariants().unwrap();
}

#[test]
fn delete_everything_then_reuse() {
    let mut rng = Lcg(5);
    let mut h = Hnsw::new(4, Metric::Cosine, HnswParams::default()).unwrap();
    for id in 0..50u64 {
        h.insert(id, rng.vec(4)).unwrap();
    }
    for id in 0..50u64 {
        assert!(h.delete(id));
    }
    assert!(h.is_empty());
    assert!(h.search(&rng.vec(4), 5, 32, None).unwrap().is_empty());
    h.insert(100, rng.vec(4)).unwrap();
    assert_eq!(h.search(&rng.vec(4), 5, 32, None).unwrap().len(), 1);
}

#[test]
fn filter_restricts_results() {
    let mut rng = Lcg(9);
    let mut h = Hnsw::new(16, Metric::L2, HnswParams::default()).unwrap();
    let mut flat = FlatIndex::new(16, Metric::L2);
    for id in 0..1000u64 {
        let v = rng.vec(16);
        h.insert(id, v.clone()).unwrap();
        flat.insert(id, v).unwrap();
    }
    let even = |id: u64| id.is_multiple_of(2);
    let q = rng.vec(16);
    let got = h.search(&q, 10, 100, Some(&even)).unwrap();
    assert_eq!(got.len(), 10);
    assert!(got.iter().all(|(i, _)| i.is_multiple_of(2)));
    let truth: HashSet<u64> = flat
        .search(&q, 10, Some(&even))
        .unwrap()
        .into_iter()
        .map(|(i, _)| i)
        .collect();
    let hits = got.iter().filter(|(i, _)| truth.contains(i)).count();
    assert!(hits >= 8, "filtered recall {hits}/10");
    // Filter kuch na maane: khaali, panic nahi.
    assert!(h.search(&q, 10, 100, Some(&|_| false)).unwrap().is_empty());
}

#[test]
fn same_seed_same_graph_different_seed_may_differ() {
    let build = |seed| {
        let mut rng = Lcg(3);
        let mut h = Hnsw::new(
            8,
            Metric::L2,
            HnswParams {
                seed,
                ..HnswParams::default()
            },
        )
        .unwrap();
        for id in 0..300u64 {
            h.insert(id, rng.vec(8)).unwrap();
        }
        let q = vec![0.1; 8];
        h.search(&q, 10, 32, None).unwrap()
    };
    assert_eq!(build(1), build(1));
}

#[test]
fn duplicate_vectors_are_fine() {
    let mut h = Hnsw::new(3, Metric::L2, HnswParams::default()).unwrap();
    for id in 0..100u64 {
        h.insert(id, vec![1.0, 2.0, 3.0]).unwrap();
    }
    h.check_invariants().unwrap();
    let got = h.search(&[1.0, 2.0, 3.0], 5, 32, None).unwrap();
    assert_eq!(got.len(), 5);
    assert!(got.iter().all(|(_, d)| *d == 0.0));
    // Barabari par chhota id pehle.
    let ids: Vec<u64> = got.iter().map(|(i, _)| *i).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted);
}

fn small() -> impl Strategy<Value = f32> {
    (-4i32..5).prop_map(|x| x as f32)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    // n <= m: har node sabse juda hai, to HNSW ko exact hona chahiye (deletes samet).
    #[test]
    fn tiny_graphs_are_exact(
        vecs in proptest::collection::vec([small(), small(), small()], 1..14),
        dels in proptest::collection::vec(0usize..14, 0..6),
        q in [small(), small(), small()],
        k in 1usize..20,
        metric in prop_oneof![Just(Metric::L2), Just(Metric::Cosine)],
    ) {
        let mut h = Hnsw::new(3, metric, HnswParams::default()).unwrap();
        let mut flat = FlatIndex::new(3, metric);
        for (i, v) in vecs.iter().enumerate() {
            h.insert(i as u64, v.to_vec()).unwrap();
            flat.insert(i as u64, v.to_vec()).unwrap();
        }
        for d in dels {
            prop_assert_eq!(h.delete(d as u64), flat.delete(d as u64));
        }
        prop_assert!(h.check_invariants().is_ok());
        prop_assert_eq!(h.len(), flat.len());
        let got = h.search(&q, k, 64, None).unwrap();
        let want = flat.search(&q, k, None).unwrap();
        // Distances 1-2 ULP alag ho sakte hain (HNSW normalize + SIMD se jodta hai), isliye barabari wale neighbours ka
        // kram bhi badal sakta hai: har jagah ka distance milao, aur har id ka asli distance bhi.
        prop_assert_eq!(got.len(), want.len());
        let mut seen = HashSet::new();
        for ((id, d), (_, wd)) in got.iter().zip(&want) {
            prop_assert!((d - wd).abs() <= 1e-5, "{} vs {}", d, wd);
            prop_assert!(seen.insert(*id) && flat.search(&q, 100, Some(&|x| x == *id)).unwrap().len() == 1);
            let own = wisedb_model::vector::distance(metric, &q, &vecs[*id as usize]);
            prop_assert!((d - own).abs() <= 1e-5, "id {}: {} vs {}", id, d, own);
        }
    }

    // Bade graph par: nateeje sorted, duplicate-free, live ids hi, <= k, distances sahi.
    #[test]
    fn results_are_well_formed(seed in any::<u64>(), n in 20usize..200, k in 1usize..15, ef in 1usize..50) {
        let mut rng = Lcg(seed);
        let mut h = Hnsw::new(6, Metric::L2, HnswParams { seed, ..HnswParams::default() }).unwrap();
        let mut vs = Vec::new();
        for id in 0..n as u64 { let v = rng.vec(6); h.insert(id, v.clone()).unwrap(); vs.push(v); }
        for id in (0..n as u64).step_by(3) { h.delete(id); }
        prop_assert!(h.check_invariants().is_ok());
        let q = rng.vec(6);
        let got = h.search(&q, k, ef, None).unwrap();
        prop_assert!(got.len() <= k);
        let mut seen = HashSet::new();
        for w in got.windows(2) { prop_assert!(w[0].1 <= w[1].1); }
        for (id, d) in &got {
            prop_assert!(seen.insert(*id));
            prop_assert!(!id.is_multiple_of(3), "deleted id {} aaya", id);
            let want = wisedb_model::vector::distance(Metric::L2, &q, &vs[*id as usize]);
            prop_assert!((d - want).abs() <= 1e-5 * want.max(1.0), "{} vs {}", d, want);
        }
    }
}

/// Recall kis cheez par nirbhar hai: data ki kism, `M`, `ef`. (Day 19: 100k uniform-random 128d par ef=64 par recall kam aaya.)
/// `cargo test -p wisedb-model --release --test hnsw -- --ignored --nocapture tuning`
#[test]
#[ignore]
fn tuning_recall_vs_ef_m_and_data() {
    const N: usize = 20_000;
    const D: usize = 128;
    let mut rng = Lcg(77);
    // Clustered: 100 kendra, har point = kendra + chhota shor (asli embeddings jaisa structure).
    let centers: Vec<Vec<f32>> = (0..100).map(|_| rng.vec(D)).collect();
    let clustered = |rng: &mut Lcg| {
        let c = &centers[(rng.f().abs() * 1e6) as usize % 100];
        c.iter().map(|x| x + rng.f() * 0.1).collect::<Vec<f32>>()
    };
    for (name, clustered_data) in [("uniform-random", false), ("clustered", true)] {
        let data: Vec<Vec<f32>> = (0..N)
            .map(|_| {
                if clustered_data {
                    clustered(&mut rng)
                } else {
                    rng.vec(D)
                }
            })
            .collect();
        let queries: Vec<Vec<f32>> = (0..50)
            .map(|_| {
                if clustered_data {
                    clustered(&mut rng)
                } else {
                    rng.vec(D)
                }
            })
            .collect();
        let mut flat = FlatIndex::new(D, Metric::L2);
        for (i, v) in data.iter().enumerate() {
            flat.insert(i as u64, v.clone()).unwrap();
        }
        let truth: Vec<HashSet<u64>> = queries
            .iter()
            .map(|q| {
                flat.search(q, 10, None)
                    .unwrap()
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect()
            })
            .collect();
        for m in [16usize, 32] {
            let t0 = std::time::Instant::now();
            let mut h = Hnsw::new(
                D,
                Metric::L2,
                HnswParams {
                    m,
                    ef_construction: 200,
                    seed: 1,
                },
            )
            .unwrap();
            for (i, v) in data.iter().enumerate() {
                h.insert(i as u64, v.clone()).unwrap();
            }
            let build = t0.elapsed();
            for ef in [64usize, 128, 256, 512] {
                let t = std::time::Instant::now();
                let mut hit = 0;
                for (q, tr) in queries.iter().zip(&truth) {
                    hit += h
                        .search(q, 10, ef, None)
                        .unwrap()
                        .iter()
                        .filter(|(i, _)| tr.contains(i))
                        .count();
                }
                println!(
                    "{name:15} M={m:2} ef={ef:3} recall@10={:.3} search={:?} (build {build:?})",
                    hit as f64 / 500.0,
                    t.elapsed() / 50
                );
            }
        }
    }
}
