use super::*;
use crate::hnsw::FlatIndex;

const METRICS: [Metric; 3] = [Metric::L2, Metric::Cosine, Metric::Dot];
const DIM: usize = 12;

// `groups` guchhon mein bikhre vectors; `shift` se poora data khisak jaata hai.
fn vector(seed: u64, groups: u64, shift: f32) -> Vec<f32> {
    let noise = |s: u64, d: usize| {
        let mut z = (s ^ (d as u64) << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / 16_777_216.0 - 0.5
    };
    (0..DIM)
        .map(|d| 6.0 * noise(7_000 + seed % groups, d) + noise(seed + 90_000, d) + shift)
        .collect()
}

fn build(metric: Metric, n: u64, groups: u64, nlist: usize) -> Ivf {
    let params = IvfParams {
        nlist,
        ..IvfParams::default()
    };
    let mut ivf = Ivf::new(DIM, metric, params).unwrap();
    let items = (0..n).map(|i| (i, vector(i, groups, 0.0))).collect();
    ivf.insert_bulk(items, 4).unwrap();
    ivf.check_invariants().unwrap();
    ivf
}

fn bits(hits: Vec<(u64, f32)>) -> Vec<(u64, u32)> {
    hits.into_iter().map(|(id, d)| (id, d.to_bits())).collect()
}

fn same_as_flat(ivf: &Ivf, flat: &FlatIndex, why: &str) {
    ivf.check_invariants().unwrap();
    assert_eq!(ivf.len(), flat.len(), "{why}");
    let even = |id: u64| id.is_multiple_of(2);
    let filters: [Option<&dyn Fn(u64) -> bool>; 2] = [None, Some(&even)];
    for q in 0..15 {
        // Kuch queries data se bahut badi / chhoti.
        let scale = [1.0, 1e4, 1e-4][q % 3];
        let q: Vec<f32> = vector(500_000 + q as u64, 40, 0.0)
            .iter()
            .map(|x| x * scale)
            .collect();
        for f in filters {
            let got = ivf.search(&q, 10, ivf.nlist(), f).unwrap();
            assert_eq!(bits(got), bits(flat.search(&q, 10, f).unwrap()), "{why}");
        }
    }
}

// Saari lists dekhi to brute force ka hi jawab, distance ke aakhri bit tak: har metric, update / delete / dohraye gaye
// vectors / zero vector ke saath, aur compaction, split ke baad bhi.
#[test]
fn probing_every_list_equals_brute_force() {
    for metric in METRICS {
        let mut ivf = build(metric, 1_500, 40, 37);
        assert_eq!(ivf.nlist(), 37);
        let mut flat = FlatIndex::new(DIM, metric);
        for i in 0..1_500 {
            flat.insert(i, vector(i, 40, 0.0)).unwrap();
        }
        same_as_flat(&ivf, &flat, "bulk");
        for i in 0..400u64 {
            let v = match i % 16 {
                0 => vector(3, 40, 0.0), // 25 ek jaise vectors: barabari
                1 => vec![0.0; DIM],
                _ => vector(i + 77_777, 40, 0.0),
            };
            ivf.insert(i * 5, &v).unwrap();
            flat.insert(i * 5, v).unwrap();
        }
        for i in 0..300 {
            assert_eq!(ivf.delete(i * 3), flat.delete(i * 3));
        }
        same_as_flat(&ivf, &flat, "update + delete");
        assert!(ivf.dead() >= 600);
        for l in 0..ivf.nlist() {
            if let Some(work) = ivf.plan_compact(l) {
                ivf.install(work);
            }
        }
        assert!(ivf.dead() * 10 <= ivf.nodes(), "tombstones hat gaye");
        same_as_flat(&ivf, &flat, "compaction");
        for _ in 0..5 {
            assert!(ivf.split_largest());
        }
        assert_eq!(ivf.nlist(), 37);
        same_as_flat(&ivf, &flat, "split");
    }
}

#[test]
fn ties_are_all_returned_when_asked() {
    let mut ivf = Ivf::new(1, Metric::L2, IvfParams::default()).unwrap();
    for (id, x) in [(9, 1.0), (8, 1.0), (7, 1.0), (6, 0.5), (5, 2.0), (4, 1.0)] {
        ivf.insert(id, &[x]).unwrap();
    }
    let ids = |k, ties| -> Vec<u64> {
        let mut st = SearchStats::default();
        let hits = ivf.probe(&[0.0], k, 9, None, ties, &mut st).unwrap();
        hits.into_iter().map(|h| h.0).collect()
    };
    assert_eq!(ids(2, false), [6, 4]);
    assert_eq!(ids(2, true), [6, 4, 7, 8, 9]);
    assert_eq!(ids(1, true), [6]);
    assert_eq!(ids(5, true), [6, 4, 7, 8, 9]);
    assert_eq!(ids(50, true), [6, 4, 7, 8, 9, 5]);
}

#[test]
fn a_new_vector_is_found_with_one_probe() {
    for metric in [Metric::L2, Metric::Cosine] {
        let mut ivf = build(metric, 2_000, 60, 0);
        assert_eq!(ivf.nlist(), default_nlist(2_000));
        for i in 0..200u64 {
            let v = vector(i + 40_000, 60, 0.0);
            ivf.insert(10_000 + i, &v).unwrap();
            assert_eq!(ivf.search(&v, 1, 1, None).unwrap()[0].0, 10_000 + i);
        }
        assert!(ivf.delete(10_000));
        assert!(!ivf.delete(10_000));
        let gone = ivf.search(&vector(40_000, 60, 0.0), 5, 1, None).unwrap();
        assert!(gone.iter().all(|h| h.0 != 10_000));
    }
}

#[test]
fn the_same_data_and_seed_give_the_same_index() {
    let state = |ivf: &Ivf| -> (Vec<Vec<f32>>, Vec<(u64, bool)>) {
        let centroids = (0..ivf.nlist()).map(|c| ivf.centroids.get(c).to_vec());
        (centroids.collect(), ivf.rows().collect())
    };
    let one = |threads, seed| {
        let params = IvfParams {
            nlist: 50,
            seed,
            ..IvfParams::default()
        };
        let mut ivf = Ivf::new(DIM, Metric::L2, params).unwrap();
        let items = (0..6_000).map(|i| (i, vector(i, 30, 0.0))).collect();
        ivf.insert_bulk(items, threads).unwrap();
        state(&ivf)
    };
    assert_eq!(one(1, 7), one(6, 7), "threads ki ginti se farq nahi");
    assert_ne!(one(1, 7), one(1, 8));
}

#[test]
fn bad_input_changes_nothing() {
    assert!(Ivf::new(0, Metric::L2, IvfParams::default()).is_err());
    let mut ivf = build(Metric::L2, 100, 5, 4);
    let nan = vec![f32::NAN; DIM];
    assert!(ivf.insert(1, &nan).is_err());
    assert!(ivf.insert(1, &[1.0]).is_err());
    let mixed = vec![(200, vector(1, 5, 0.0)), (201, nan.clone())];
    assert!(ivf.insert_bulk(mixed, 2).is_err());
    assert!(ivf.search(&nan, 1, 1, None).is_err());
    assert_eq!(ivf.len(), 100);
    ivf.check_invariants().unwrap();
    assert!(ivf.search(&[0.0; DIM], 0, 1, None).unwrap().is_empty());
    let empty = Ivf::new(DIM, Metric::L2, IvfParams::default()).unwrap();
    assert!(empty.search(&[0.0; DIM], 3, 9, None).unwrap().is_empty());
}

// Teeno had: do guna data, centroids se door ka data, aur ek hi list mein bharta data. Aam (usi tarah ka) data nahi.
#[test]
fn drift_asks_for_a_retrain() {
    let grown = |n: u64, make: &dyn Fn(u64) -> Vec<f32>| {
        let mut ivf = build(Metric::L2, 5_000, 40, 64);
        assert!(!ivf.metrics().needs_retrain);
        for i in 0..n {
            ivf.insert(100_000 + i, &make(i)).unwrap();
        }
        ivf.metrics()
    };
    let usual = |i| vector(i + 200_000, 40, 0.0);
    let m = grown(4_900, &usual);
    assert!(!m.needs_retrain, "{m:?}");
    assert!(m.error_ratio < 1.1 && m.growth > 1.9, "{m:?}");
    assert!(grown(5_000, &usual).needs_retrain);
    let m = grown(1_100, &|i| vector(i, 40, 8.0));
    assert!(m.error_ratio > ERROR_LIMIT && m.needs_retrain, "{m:?}");
    // 20% se kam naya data: abhi nahi, chahe kaisa bhi ho.
    assert!(!grown(900, &|i| vector(i, 40, 8.0)).needs_retrain);
    let m = grown(1_500, &|i| vector(i * 40, 40, 0.0));
    assert!(m.imbalance > 3.0 && m.needs_retrain, "{m:?}");
}

const ERROR_LIMIT: f64 = 1.3;

// Tedhi lists: split se imbalance ghat-ta hai, `nlist` wahi, aur jo sudhar na sake use maan liya jaata hai.
#[test]
fn splitting_repairs_unbalanced_lists() {
    let mut ivf = build(Metric::L2, 5_000, 40, 64);
    for i in 0..1_500 {
        ivf.insert(100_000 + i, &vector(i * 40, 40, 0.0)).unwrap();
    }
    assert!(ivf.is_unbalanced());
    let before = ivf.metrics().imbalance;
    for _ in 0..64 {
        if ivf.is_unbalanced() {
            assert!(ivf.split_largest());
        }
    }
    ivf.check_invariants().unwrap();
    assert!(!ivf.is_unbalanced() && !ivf.needs_retrain());
    assert!(ivf.metrics().imbalance < before * 0.7);
    // Saare vectors ek jaise: baant hi nahi sakte.
    let mut flat = build(Metric::L2, 2_000, 40, 16);
    for i in 0..3_000 {
        flat.insert(i, &[1.0; DIM]).unwrap();
    }
    assert!(!flat.split_largest());
    flat.accept_imbalance();
    assert!(!flat.is_unbalanced());
}

// Chuna hua `nprobe` target recall deta hai (sach mein naap kar), aur usse kaafi chhota nahi deta.
#[test]
fn tuned_nprobe_reaches_the_target() {
    for metric in METRICS {
        // Guchhe kam, lists zyada: ek guchha kai lists mein, isliye ek probe kaafi nahi.
        let ivf = build(metric, 8_000, 12, 200);
        let recall = |nprobe: usize| {
            let mut found = 0;
            for q in 0..200u64 {
                let q = vector(q * 40, 12, 0.0);
                let want = ivf.search(&q, 10, ivf.nlist(), None).unwrap();
                let got = ivf.search(&q, 10, nprobe, None).unwrap();
                found += got.iter().filter(|h| want.contains(h)).count();
            }
            found as f64 / 2_000.0
        };
        let n = ivf.tune_nprobe(0.9, 10, 200, 4);
        assert_eq!(n, ivf.tune_nprobe(0.9, 10, 200, 1));
        let got = recall(n);
        assert!(n > 1 && got >= 0.87, "{metric:?}: nprobe {n}, recall {got}");
        assert!(recall(n / 2) < got);
        assert!(ivf.tune_nprobe(1.0, 10, 200, 4) > n);
    }
}
