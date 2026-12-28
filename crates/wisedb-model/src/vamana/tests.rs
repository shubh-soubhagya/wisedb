//! Graph, disk file aur uski search ke tests (database wale `tests/ann_disk.rs` mein).

use std::collections::HashSet;
use std::path::Path;

use super::*;
use crate::hnsw::FlatIndex;

const METRICS: [Metric; 3] = [Metric::L2, Metric::Cosine, Metric::Dot];

// Guchhon mein bikhre vectors; lambaiyan alag-alag (dot ke liye).
fn data(n: usize, dim: usize, seed: u64) -> Vec<Vec<f32>> {
    let noise = |s: u64, d: usize| {
        let mut z = (s ^ (d as u64) << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / 16_777_216.0 - 0.5
    };
    (0..n as u64)
        .map(|i| {
            (0..dim)
                .map(|d| 2.0 * noise(7_000 + i % 30, d) + noise(seed + i, d))
                .collect()
        })
        .collect()
}

fn flat(rows: &[Vec<f32>], metric: Metric) -> FlatIndex {
    let mut flat = FlatIndex::new(rows[0].len(), metric);
    for (i, v) in rows.iter().enumerate() {
        flat.insert(i as u64, v.clone()).unwrap();
    }
    flat
}

fn work(stop: &AtomicBool, threads: usize) -> Work<'_> {
    Work { threads, stop }
}

fn params() -> VamanaParams {
    VamanaParams {
        r: 16,
        l: 40,
        ..VamanaParams::default()
    }
}

fn target(dir: &Path) -> DiskTarget {
    DiskTarget {
        dir: dir.to_path_buf(),
        index_id: 7,
        number: 42,
    }
}

// Disk index; `memory` se shards tay hote hain.
fn disk(dir: &Path, rows: &[Vec<f32>], metric: Metric, memory: usize) -> (DiskIndex, usize) {
    let mut b = DiskBuilder::new(target(dir), rows[0].len(), metric, params()).unwrap();
    b.set_memory(memory);
    rows.iter().for_each(|v| b.push(v).unwrap());
    let shards = b.shards();
    let stop = AtomicBool::new(false);
    let index = b
        .finish(&work(&stop, 1), &DiskOptions::default())
        .unwrap()
        .unwrap();
    (index, shards)
}

fn search(ix: &DiskIndex, q: &[f32], k: usize, l: usize) -> Vec<(u64, f32)> {
    let s = DiskSearch { k, l, beam: 4 };
    ix.search(q, &s, None, &mut DiskStats::default()).unwrap()
}

// recall@10, aur har distance brute force wala hi.
fn recall(flat: &FlatIndex, queries: &[Vec<f32>], find: impl Fn(&[f32]) -> Vec<(u64, f32)>) -> f64 {
    let mut found = 0;
    for q in queries {
        let want = flat.search(q, 10, None).unwrap();
        let ids: HashSet<u64> = want.iter().map(|x| x.0).collect();
        let got = find(q);
        assert_eq!(got.len(), 10);
        assert!(got.is_sorted_by(|a, b| (a.1, a.0) < (b.1, b.0)));
        found += got.iter().filter(|x| ids.contains(&x.0)).count();
    }
    found as f64 / (queries.len() * 10) as f64
}

#[test]
fn both_graph_kinds_are_connected_and_find_the_neighbours() {
    let (rows, queries) = (data(2_000, 16, 1), data(50, 16, 900_000));
    for metric in METRICS {
        let flat = flat(&rows, metric);
        for (p, threads) in [(params(), 1), (params(), 4), (VamanaParams::nsg(16, 40), 1)] {
            let g = Vamana::build(16, metric, p, rows.len(), |i| &rows[i], threads).unwrap();
            assert_eq!(g.reachable(), rows.len(), "{metric:?} {p:?}");
            for n in 0..rows.len() as u32 {
                let list = g.graph.get(n);
                let unique: HashSet<&u32> = list.iter().collect();
                assert!(list.len() <= p.r && unique.len() == list.len() && !list.contains(&n));
            }
            let r = recall(&flat, &queries, |q| {
                g.search(q, 10, 64, &mut SearchStats::default()).unwrap()
            });
            assert!(r > 0.95, "{metric:?} {p:?}: {r}");
        }
    }
}

// Ek thread + wahi seed = wahi graph; dheela prune zyada links rakhta hai.
#[test]
fn one_thread_builds_the_same_graph_and_alpha_keeps_more_links() {
    let rows = data(1_200, 12, 3);
    let make = |p| Vamana::build(12, Metric::L2, p, rows.len(), |i| &rows[i], 1).unwrap();
    let (a, b) = (make(params()), make(params()));
    for n in 0..rows.len() as u32 {
        assert_eq!(a.graph.get(n), b.graph.get(n));
    }
    let tight = make(VamanaParams {
        alpha: 1.0,
        ..params()
    });
    assert!(a.mean_degree() > tight.mean_degree() * 1.1);
}

// Chune hue padosiyon mein se koi bhi doosre ko "dhakta" nahi, aur sabse paas wala hamesha rehta hai.
#[test]
fn prune_drops_exactly_the_covered_nodes() {
    let mut points = Aligned::new(1);
    // Node 0 = khud; 1 paas; 2 usi taraf thoda aage (1 se dhaka); 3 doosri taraf; 4 usi taraf bahut door.
    for x in [0.0, 1.0, 1.5, -2.0, 20.0] {
        points.push(&[x]);
    }
    let kernels = crate::simd::detect();
    let all = || {
        let d = |n: usize| points.get(n)[0] * points.get(n)[0];
        (1..5).map(|n| (d(n), n as u32)).rev().collect::<Vec<_>>()
    };
    let run = |alpha, r| {
        let (mut c, mut chosen) = (all(), Vec::new());
        c.push(c[0]); // dohraav
        build::prune(&points, kernels, &mut c, alpha, r, &mut chosen);
        c.iter().map(|x| x.1).collect::<Vec<_>>()
    };
    assert_eq!(run(1.0, 4), [1, 3]);
    assert_eq!(run(1.0, 1), [1]);
    // 4 tak 1 se doori^2 361, khud se 400: 361 * 1.2 > 400, to alpha 1.2 par link bachta hai. 2: 0.25 * 1.2 < 2.25, phir bhi dhaka.
    assert_eq!(run(1.2, 4), [1, 3, 4]);
}

#[test]
fn a_disk_index_answers_like_brute_force_in_every_metric() {
    let (rows, queries) = (data(1_500, 20, 5), data(30, 20, 800_000));
    for metric in METRICS {
        let flat = flat(&rows, metric);
        // Do memory seemayein: ek saath, aur shards mein.
        for memory in [usize::MAX, 300_000] {
            let dir = tempfile::tempdir().unwrap();
            let (ix, shards) = disk(dir.path(), &rows, metric, memory);
            assert_eq!(shards > 2, memory < usize::MAX, "{shards}");
            // Har shard ka apna medoid entry: ek hi se shuru karein to door wale shard tak raasta lamba.
            assert_eq!(ix.entry_count() > 2, shards > 2, "{}", ix.entry_count());
            let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
            assert_eq!(left.len(), 1, "temporary files bachi: {left:?}");
            let r = recall(&flat, &queries, |q| search(&ix, q, 10, 100));
            assert!(r > 0.95, "{metric:?} shards {shards}: {r}");
            // Distance PQ ka andaaza nahi, asli.
            for q in &queries {
                for (id, d) in search(&ix, q, 10, 30) {
                    let want = crate::vector::distance(metric, q, &rows[id as usize]);
                    assert_eq!(d.to_bits(), want.to_bits());
                }
            }
        }
    }
}

// Ek sector mein kai nodes, theek ek, aur ek node kai sectors mein.
#[test]
fn nodes_of_every_size_fit_their_blocks() {
    for (dim, block, per) in [
        (8, 4096, 40),
        (960, 4096, 1),
        (1006, 4096, 1),
        (1007, 8192, 1),
        (1536, 8192, 1),
    ] {
        let layout = disk::Layout::new(dim, 16);
        assert_eq!((layout.block, layout.per), (block, per), "{dim}");
        let rows = data(150, dim, 11);
        let dir = tempfile::tempdir().unwrap();
        let (ix, _) = disk(dir.path(), &rows, Metric::L2, usize::MAX);
        assert_eq!(ix.block(), (block, per));
        for (i, v) in rows.iter().enumerate().step_by(37) {
            assert_eq!(search(&ix, v, 1, 50)[0], (i as u64, 0.0), "{dim}");
        }
    }
}

#[test]
fn reads_cache_beam_and_filter_are_counted_and_respected() {
    let rows = data(3_000, 32, 21);
    let dir = tempfile::tempdir().unwrap();
    drop(disk(dir.path(), &rows, Metric::L2, usize::MAX)); // `keep` nahi: file bhi gayi
    assert!(!target(dir.path()).path().exists());
    let (ix, _) = disk(dir.path(), &rows, Metric::L2, usize::MAX);
    ix.set_keep(true);
    drop(ix);
    let q = &data(1, 32, 77_000)[0];
    let ask = |cache, direct, beam, filter: Option<&dyn Fn(u64) -> bool>| {
        let options = DiskOptions {
            direct,
            cache_nodes: Some(cache),
        };
        let ix = DiskIndex::open(&target(dir.path()), &options).unwrap();
        let mut st = DiskStats::default();
        let s = DiskSearch { k: 10, l: 50, beam };
        (ix.search(q, &s, filter, &mut st).unwrap(), st)
    };
    let (cold, a) = ask(0, false, 1, None);
    assert_eq!(
        (a.cache_hits, a.reads, a.bytes),
        (0, a.rounds, a.reads * 4096)
    );
    assert!(a.reads >= 50, "har candidate ek read: {a:?}");
    // OS cache ke bina wahi jawab.
    assert_eq!(ask(0, true, 1, None), (cold.clone(), a));
    // Chauda beam: kam kadam.
    let (_, wide) = ask(0, false, 8, None);
    assert!(wide.rounds * 3 < a.rounds && wide.reads + 20 > a.reads);
    // Garam nodes: wahi jawab, kam reads; sab garam ho to ek bhi nahi.
    let (hot, b) = ask(100, false, 1, None);
    assert_eq!(hot, cold);
    assert!(b.cache_hits > 0 && b.cache_hits + b.reads == a.reads);
    assert_eq!(ask(3_000, false, 1, None).1.reads, 0);
    // Filter wahi ids mana karta hai jo bina filter aati hain (data guchhon mein hai, "sirf even" kuch saabit nahi karta).
    let banned: HashSet<u64> = cold.iter().map(|x| x.0).collect();
    let other = |id: u64| !banned.contains(&id);
    let (some, _) = ask(0, false, 1, Some(&other));
    assert!(some.len() == 10 && some.iter().all(|x| other(x.0)));
}

// Kahin bhi ek bit palte ya file kate: ya to khulne / search par error, ya bilkul wahi jawab (jo hissa padha hi nahi gaya).
#[test]
fn a_damaged_file_gives_an_error_never_a_wrong_answer() {
    let rows = data(600, 24, 31);
    let dir = tempfile::tempdir().unwrap();
    let (ix, _) = disk(dir.path(), &rows, Metric::L2, usize::MAX);
    ix.set_keep(true);
    let queries = data(5, 24, 500_000);
    let answers = |ix: &DiskIndex| -> Result<Vec<Vec<(u64, f32)>>> {
        let s = DiskSearch {
            k: 5,
            l: 600, // har node padho
            beam: 4,
        };
        let one = |q: &Vec<f32>| ix.search(q, &s, None, &mut DiskStats::default());
        queries.iter().map(one).collect()
    };
    let want = answers(&ix).unwrap();
    drop(ix);
    let path = target(dir.path()).path();
    let good = std::fs::read(&path).unwrap();
    let check = |bytes: &[u8], why: &str| {
        std::fs::write(&path, bytes).unwrap();
        let opened = DiskIndex::open(&target(dir.path()), &DiskOptions::default());
        let got = opened.and_then(|ix| answers(&ix));
        assert!(got.is_err(), "{why}: kharabi pakdi nahi gayi");
    };
    for at in (0..good.len()).step_by(997).chain([8, 9, good.len() - 1]) {
        let mut b = good.clone();
        b[at] ^= 0x04;
        check(&b, &format!("byte {at}"));
    }
    for len in [0, 100, 4096, good.len() / 2, good.len() - 1] {
        check(&good[..len], &format!("{len} bytes"));
    }
    check(&[&good[..], &[0]].concat(), "ek byte zyada");
    // Do sahi blocks ki adla-badli: crc apni jagah bhi jaanchta hai.
    let mut b = good.clone();
    let (x, y) = b[4096..].split_at_mut(4096);
    x.swap_with_slice(&mut y[..4096]);
    check(&b, "blocks badle");
    std::fs::write(&path, &good).unwrap();
    let ix = DiskIndex::open(&target(dir.path()), &DiskOptions::default()).unwrap();
    assert_eq!(answers(&ix).unwrap(), want);
    // Doosre index ya number ke naam se.
    let other = DiskTarget {
        index_id: 8,
        ..target(dir.path())
    };
    std::fs::copy(&path, other.path()).unwrap();
    assert!(DiskIndex::open(&other, &DiskOptions::default()).is_err());
}

#[test]
fn a_stopped_build_leaves_no_files() {
    let rows = data(1_500, 8, 41);
    for memory in [usize::MAX, 100_000] {
        let dir = tempfile::tempdir().unwrap();
        let mut b = DiskBuilder::new(target(dir.path()), 8, Metric::L2, params()).unwrap();
        b.set_memory(memory);
        rows.iter().for_each(|v| b.push(v).unwrap());
        let stop = AtomicBool::new(true);
        let made = b.finish(&work(&stop, 2), &DiskOptions::default()).unwrap();
        assert!(made.is_none());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

// Sab vectors ek jaise, ek hi vector, zero vectors, bahut bade number: panic nahi, aur poore jawab.
#[test]
fn odd_data_does_not_break_the_build() {
    let same = vec![vec![1.0f32; 6]; 700];
    let zero = vec![vec![0.0f32; 6]; 300];
    let huge: Vec<Vec<f32>> = data(300, 6, 51)
        .into_iter()
        .map(|v| v.iter().map(|x| x * 1e30).collect())
        .collect();
    for rows in [same, zero, huge, vec![vec![3.0; 6]]] {
        for metric in METRICS {
            let dir = tempfile::tempdir().unwrap();
            let (ix, _) = disk(dir.path(), &rows, metric, usize::MAX);
            let got = search(&ix, &rows[0], 5, rows.len());
            assert_eq!(got.len(), 5.min(rows.len()), "{metric:?}");
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let bad = |r, l, alpha| VamanaParams {
        r,
        l,
        alpha,
        ..params()
    };
    for p in [
        bad(1, 10, 1.2),
        bad(8, 0, 1.2),
        bad(8, 10, 0.5),
        bad(8, 10, f32::NAN),
    ] {
        assert!(DiskBuilder::new(target(dir.path()), 4, Metric::L2, p).is_err());
    }
}

// Database ki parat hataaye hue ids aur kam nateeje khud sambhal leti hai, isliye ye seedha `DiskAnn` par.
#[test]
fn deletes_and_new_vectors_show_up_in_a_probe() {
    let rows = data(1_501, 16, 5);
    let dir = tempfile::tempdir().unwrap();
    let mut ix = DiskAnn::new(16, Metric::L2, Some(16), 1).unwrap();
    ix.set_home(dir.path(), 7);
    for (i, v) in rows[..1_500].iter().enumerate() {
        ix.push_unlinked(i as u64, v).unwrap();
    }
    let stop = AtomicBool::new(false);
    assert!(ix.link(&work(&stop, 1)).unwrap());
    assert_eq!(ix.metrics().on_disk, 1_500);
    let ids = |ix: &DiskAnn, q: &[f32]| -> Vec<u64> {
        let found = ix.probe(q, 5, 40, None).unwrap().unwrap();
        found.iter().map(|x| x.0).collect()
    };
    assert_eq!(ids(&ix, &rows[3])[0], 3);
    assert!(ix.delete(3) && !ix.delete(3));
    let after = ids(&ix, &rows[3]);
    assert!(after.len() == 5 && !after.contains(&3), "{after:?}");
    ix.fresh_mut().insert(1_500, rows[1_500].clone()).unwrap();
    assert_eq!(ids(&ix, &rows[1_500])[0], 1_500);
}
