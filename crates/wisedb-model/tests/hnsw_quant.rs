//! Day 62: quantized graph (codes par raasta) + rerank. DB wala hissa `ann_quant.rs` mein.

use wisedb_model::vector::distance;
use wisedb_model::{Hnsw, HnswOptions, HnswParams, Metric, Quantization, Reorder};

const DIM: usize = 48;
const KINDS: [Quantization; 3] = [Quantization::Sq8, Quantization::Pq, Quantization::Binary];

fn noise(seed: u64) -> impl FnMut() -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
    move || {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((x >> 40) as f32 / 16_777_216.0) - 0.5
    }
}

// 40 guchhon wala data (asli embeddings jaisa), lambai alag-alag taaki dot aur cosine alag jawab dein.
fn vector(seed: u64) -> Vec<f32> {
    let (mut center, mut own) = (noise(seed % 40 + 9_000), noise(seed + 77));
    let scale = 1.0 + (seed % 7) as f32 * 0.1;
    (0..DIM)
        .map(|_| (center() + 0.4 * own() + 0.2) * scale)
        .collect()
}

fn build(metric: Metric, n: u64) -> Hnsw {
    let mut g = Hnsw::new(DIM, metric, HnswParams::default()).unwrap();
    g.insert_bulk((0..n).map(|i| (i, vector(i))).collect(), 1)
        .unwrap();
    g
}

// `take` candidates graph se, asli vectors se rerank, exact top-10 se milao.
fn recall(g: &Hnsw, metric: Metric, n: u64, take: usize) -> f64 {
    let mut found = 0;
    for q in 0..40 {
        let q = vector(1_000_000 + q);
        let top = |ids: &mut dyn Iterator<Item = u64>| {
            let mut all: Vec<(f32, u64)> =
                ids.map(|i| (distance(metric, &q, &vector(i)), i)).collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            all.truncate(10);
            all
        };
        let truth = top(&mut (0..n));
        let hits = g.search(&q, take, 80, None).unwrap();
        let got = top(&mut hits.iter().map(|h| h.0));
        found += got.iter().filter(|x| truth.contains(x)).count();
    }
    found as f64 / 400.0
}

#[test]
fn rerank_recovers_recall_for_every_metric_and_quantizer() {
    std::thread::scope(|scope| {
        for metric in [Metric::L2, Metric::Cosine, Metric::Dot] {
            scope.spawn(move || rerank_recovers(metric));
        }
    });
}

fn rerank_recovers(metric: Metric) {
    const N: u64 = 2_000;
    let full = recall(&build(metric, N), metric, N, 10);
    for kind in KINDS {
        // Aadhe vectors compress hone ke baad jude: inserts codes par padosi chunte hain.
        let mut g = build(metric, N / 2);
        let before = g.memory_bytes();
        g.quantize(kind, 3).unwrap();
        assert_eq!(g.quantization(), kind);
        if kind != Quantization::Pq {
            assert!(g.memory_bytes() < before, "{kind:?}");
        }
        for i in N / 2..N {
            g.insert(i, vector(i)).unwrap();
        }
        g.check_invariants().unwrap();
        let raw = recall(&g, metric, N, 10);
        let reranked = recall(&g, metric, N, kind.candidates(10, 80));
        println!("{metric:?} {kind:?}: full {full:.3} raw {raw:.3} rerank {reranked:.3}");
        let loss = if kind == Quantization::Binary {
            0.12
        } else {
            0.03
        };
        assert!(
            reranked >= full - loss,
            "{metric:?} {kind:?}: {reranked} vs {full}"
        );
        assert!(reranked >= raw);
    }
}

// Zero vectors ka cosine distance 1 hai: codes par bhi unhe paas wala na maana jaaye.
#[test]
fn zero_vectors_do_not_crowd_out_cosine_results() {
    for kind in KINDS {
        let mut g = Hnsw::new(DIM, Metric::Cosine, HnswParams::default()).unwrap();
        for i in 0..1_200u64 {
            let v = if i % 4 == 0 {
                vec![0.0; DIM]
            } else {
                vector(i)
            };
            g.insert(i, v).unwrap();
        }
        g.quantize(kind, 2).unwrap();
        let hits = g.search(&vector(5), 40, 200, None).unwrap();
        assert!(hits.iter().all(|h| h.0 % 4 != 0), "{kind:?}: {hits:?}");
    }
}

#[test]
fn deletes_filters_updates_and_reorder_work_on_codes() {
    for kind in KINDS {
        let mut g = build(Metric::L2, 1_500);
        g.quantize(kind, 2).unwrap();
        assert!(g.delete(7));
        g.insert(8, vector(500_000)).unwrap(); // update
        let ask = |g: &Hnsw| -> Vec<Vec<(u64, f32)>> {
            (0..20)
                .map(|q| g.search(&vector(q), 40, 200, None).unwrap())
                .collect()
        };
        let before = ask(&g);
        assert!(before[7].iter().all(|h| h.0 != 7));
        assert!(before[9].iter().any(|h| h.0 == 9));
        let near = g.search(&vector(500_000), 1, 100, None).unwrap();
        assert_eq!(near[0].0, 8, "{kind:?}");
        let odd = |id: u64| id % 2 == 1;
        let hits = g.search(&vector(3), 10, 100, Some(&odd)).unwrap();
        assert!(hits.len() == 10 && hits.iter().all(|h| odd(h.0)));
        g.reorder(Reorder::Bfs);
        g.check_invariants().unwrap();
        // Codes nodes ke saath hile: kisi id ka distance nahi badla.
        for (a, b) in before.iter().zip(ask(&g)) {
            for hit in &b[..5] {
                let old = a.iter().find(|h| h.0 == hit.0).expect("wahi nateeja");
                assert_eq!(old.1, hit.1, "{kind:?}");
            }
        }
    }
}

#[test]
fn operations_that_need_f32_are_refused() {
    let mut empty = Hnsw::new(4, Metric::L2, HnswParams::default()).unwrap();
    assert!(empty.quantize(Quantization::Sq8, 1).is_err());
    let mut g = build(Metric::L2, 200);
    g.quantize(Quantization::None, 1).unwrap();
    assert_eq!(g.quantization(), Quantization::None);
    assert!(g.tune_ef(0.9, 10, 20).is_some());
    g.quantize(Quantization::Sq8, 1).unwrap();
    assert!(g.quantize(Quantization::Sq8, 1).is_err());
    assert!(g.relayout(HnswOptions::default()).is_err());
    assert_eq!(g.tune_ef(0.9, 10, 20), None);
    // Bulk insert phir bhi chalta hai (ek-ek karke).
    g.insert_bulk(vec![(900, vector(900)), (901, vector(901))], 4)
        .unwrap();
    g.check_invariants().unwrap();
    assert!(g.contains(901));
    let raw = HnswOptions::legacy();
    let mut g = Hnsw::with_options(4, Metric::Cosine, HnswParams::default(), raw).unwrap();
    g.insert(1, vec![1.0; 4]).unwrap();
    assert!(g.quantize(Quantization::Sq8, 1).is_err());
}

// Query data se bahut badi / chhoti ho sakti hai (dot mein aam; L2 mein door ki query). Codec ka range data se seekha
// hai: query ko usi range mein thoosne par uski jaankari kho jaati, aur rerank wo candidates wapas nahi la sakta.
#[test]
fn queries_on_another_scale_than_the_data_keep_their_recall() {
    let data: Vec<Vec<f32>> = (0..2_000).map(vector).collect();
    std::thread::scope(|scope| {
        for metric in [Metric::Dot, Metric::L2] {
            for kind in KINDS {
                let data = &data;
                scope.spawn(move || scales_keep_recall(metric, kind, data));
            }
        }
    });
}

fn scales_keep_recall(metric: Metric, kind: Quantization, data: &[Vec<f32>]) {
    let mut g = build(metric, data.len() as u64);
    let queries = |scale: f32| {
        (0..40).map(move |q| -> Vec<f32> {
            let q = vector(1_000_000 + q);
            q.iter().map(|x| x * scale).collect()
        })
    };
    // `take` candidates, asli vectors se rerank, exact top-10 mein se kitne mile.
    let found = |g: &Hnsw, scale: f32, take: usize| -> usize {
        let one = |q: Vec<f32>| {
            let top = |ids: &mut dyn Iterator<Item = u64>| {
                let far = |i: u64| distance(metric, &q, &data[i as usize]);
                let mut all: Vec<(f32, u64)> = ids.map(|i| (far(i), i)).collect();
                all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                all.truncate(10);
                all
            };
            let truth = top(&mut (0..data.len() as u64));
            let hits = g.search(&q, take, 80, None).unwrap();
            if metric == Metric::Dot && kind == Quantization::Sq8 {
                // Andaaza asli query ke paimane par lautta hai.
                let (id, d) = hits[0];
                let real = distance(metric, &q, &data[id as usize]);
                assert!((d - real).abs() < real.abs() * 0.05, "{d} vs {real}");
            }
            let got = top(&mut hits.iter().map(|h| h.0));
            got.iter().filter(|x| truth.contains(x)).count()
        };
        queries(scale).map(one).sum()
    };
    let scales = [0.001, 1.0, 1_000.0];
    let exact = scales.map(|scale| found(&g, scale, 10));
    g.quantize(kind, 1).unwrap();
    for (scale, exact) in scales.into_iter().zip(exact) {
        let coded = found(&g, scale, kind.candidates(10, 80));
        println!("{metric:?} {kind:?} x{scale}: f32 {exact} coded {coded} / 400");
        let allowed = if kind == Quantization::Binary { 60 } else { 12 };
        assert!(
            coded + allowed >= exact,
            "{metric:?} {kind:?} x{scale}: {coded} vs {exact}"
        );
    }
}

// Dot mein query aur data alag-alag jagah ke ho sakte hain (jaise do alag models): yahan data ke saare components
// positive hain aur query ke aadhe negative. Sq8 ka range sirf data se hai, to query us mein kat kar galat ho jaati.
#[test]
fn dot_queries_outside_the_data_range_keep_their_recall() {
    let data: Vec<Vec<f32>> = (0..2_000)
        .map(|i| vector(i).iter().map(|x| x.abs()).collect())
        .collect();
    std::thread::scope(|scope| {
        for kind in KINDS {
            let data = &data;
            scope.spawn(move || {
                let mut g = Hnsw::new(DIM, Metric::Dot, HnswParams::default()).unwrap();
                let items = data.iter().cloned().enumerate();
                g.insert_bulk(items.map(|(i, v)| (i as u64, v)).collect(), 1)
                    .unwrap();
                let found = |g: &Hnsw, take: usize| -> usize {
                    let one = |q: u64| {
                        let q: Vec<f32> = vector(1_000_000 + q).iter().map(|x| x - 0.2).collect();
                        let top = |ids: &mut dyn Iterator<Item = u64>| {
                            let far = |i: u64| distance(Metric::Dot, &q, &data[i as usize]);
                            let mut all: Vec<(f32, u64)> = ids.map(|i| (far(i), i)).collect();
                            all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                            all.truncate(10);
                            all
                        };
                        let truth = top(&mut (0..data.len() as u64));
                        let hits = g.search(&q, take, 80, None).unwrap();
                        let got = top(&mut hits.iter().map(|h| h.0));
                        got.iter().filter(|x| truth.contains(x)).count()
                    };
                    (0..40).map(one).sum()
                };
                let exact = found(&g, 10);
                g.quantize(kind, 1).unwrap();
                let coded = found(&g, kind.candidates(10, 80));
                println!("{kind:?} alag range: f32 {exact} coded {coded} / 400");
                let allowed = if kind == Quantization::Binary { 60 } else { 12 };
                assert!(coded + allowed >= exact, "{kind:?}: {coded} vs {exact}");
            });
        }
    });
}
