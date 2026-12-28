//! k-means: IVF ke centroids seekhna.
//!
//! - **Shuruaat:** k-means++ (door wale points ke centroid banne ki sambhavna zyada), sample ke ek hisse par. Ek chakkar
//!   mein kai centroids chune jaate hain (ab tak ke 1/8), taaki doori nikaalna threads mein bant sake.
//! - **Chakkar:** pehle chakkar mein har point sab centroids se milta hai. Uske baad bahut centroids hon to sirf apne
//!   pichhle centroid ke [`NEAR`] padosiyon se: point ek chakkar mein door nahi koodta, aur kharcha kai guna kam.
//! - **Khaali cluster:** sabse bade cluster ka sabse door wala point uska naya centroid (bada cluster do mein bant jaata
//!   hai).
//! - **Cosine:** vectors unit length, aur har chakkar ke baad centroid bhi (spherical k-means).
//!
//! Nateeja sirf data aur seed par nirbhar hai, threads ki ginti par nahi: har jod points ke kram mein hota hai.

use crate::hnsw_store::Aligned;
use crate::quant::Work;
use crate::simd::Kernels;

// Zyada se zyada itne chakkar.
const ROUNDS: usize = 25;
// Centroids ka average khisakna (squared) average error ke itne hisse se kam: ruk jao.
const EPSILON: f64 = 1e-4;
// k-means++ itne points per centroid par.
const INIT_PER_CENTROID: usize = 16;
// Itne se zyada centroids par doosre chakkar se sirf padosi dekho, itne.
const NEAR_FROM: usize = 256;
const NEAR: usize = 48;
// Ek tukde mein points / centroids: centroids ka tukda CPU cache mein rahe.
const POINTS: usize = 256;
const CENTROIDS: usize = 64;
// Mini-batch: ek chakkar mein itne points (ya 8 per centroid, jo bada).
const MINI_BATCH: usize = 10_000;

/// Point ka centroid aur us tak squared L2.
pub(crate) type Owner = (u32, f32);

/// k-means ki settings.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KMeans {
    /// Kitne centroids (points ki alag values kam hon to utne hi bante hain).
    pub(crate) k: usize,
    pub(crate) seed: u64,
    /// Centroids unit length (cosine).
    pub(crate) spherical: bool,
    /// Har chakkar mein sample ka ek hissa hi.
    pub(crate) mini_batch: bool,
    pub(crate) kernels: &'static Kernels,
}

// splitmix64.
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    // [0, 1)
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// `0..n` mein se `want` (ya kam hon to saare), poore kram mein bikhre: har barabar tukde se ek, uske andar kahin bhi.
/// Seedhe barabar kadam nahi: data mein dohraav ho (jaise id ke hisaab se guchhe) to kuch guchhe chhoot hi jaate.
pub(crate) fn spread(n: usize, want: usize, seed: u64) -> Vec<usize> {
    let want = want.min(n);
    let mut rng = Rng(seed ^ 0x5A5A);
    (0..want)
        .map(|i| {
            let (from, to) = (i * n / want, (i + 1) * n / want);
            from + (rng.next() % (to - from).max(1) as u64) as usize
        })
        .collect()
}

/// Unit length karo (zero vector waisa hi).
pub(crate) fn normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
}

/// `points` mein `first` se aage ke `out.len()` points ka sabse paas wala centroid (barabari par chhota number).
pub(crate) fn nearest(
    kernels: &Kernels,
    centroids: &Aligned,
    points: &Aligned,
    first: usize,
    out: &mut [Owner],
) {
    out.fill((0, f32::INFINITY));
    let k = centroids.len();
    for from in (0..k).step_by(CENTROIDS) {
        for (i, best) in out.iter_mut().enumerate() {
            let p = points.get(first + i);
            for c in from..k.min(from + CENTROIDS) {
                let d = (kernels.l2sq)(p, centroids.get(c));
                if d < best.1 {
                    *best = (c as u32, d);
                }
            }
        }
    }
}

/// [`nearest`], saare points par, threads mein baant kar. `false` = roka gaya.
pub(crate) fn assign(
    kernels: &Kernels,
    centroids: &Aligned,
    points: &Aligned,
    out: &mut [Owner],
    work: &Work<'_>,
) -> bool {
    work.each(out.chunks_mut(POINTS).enumerate(), |(i, out)| {
        nearest(kernels, centroids, points, i * POINTS, out);
    })
}

impl KMeans {
    /// `sample` (khaali nahi) ke centroids. `None` = `work.stop` se roka gaya.
    pub(crate) fn train(&self, sample: &Aligned, work: &Work<'_>) -> Option<Aligned> {
        let n = sample.len();
        let mut centroids = self.init(sample, work)?;
        let k = centroids.len();
        let mut owners: Vec<Owner> = vec![(0, 0.0); n];
        // Mini-batch: ab tak har centroid ko kitne points mile.
        let mut seen = vec![0u64; k];
        let batch = MINI_BATCH.max(8 * k);
        let mini = self.mini_batch && batch < n;
        let mut near: Vec<Vec<u32>> = Vec::new();
        for round in 0..ROUNDS {
            let picked;
            let (points, owners) = if mini {
                let mut some = Aligned::new(sample.dim());
                some.reserve_exact(batch);
                for i in spread(n, batch, self.seed.wrapping_add(1 + round as u64)) {
                    some.push(sample.get(i));
                }
                picked = some;
                (&picked, &mut owners[..batch])
            } else {
                (sample, &mut owners[..])
            };
            let done = if mini || round == 0 || k <= NEAR_FROM {
                assign(self.kernels, &centroids, points, owners, work)
            } else {
                // Padosiyon ki list purani ho to bhi theek: bas thode kam achhe ummeedwar. Isliye har baar nahi.
                if round.is_power_of_two() {
                    near = self.neighbours(&centroids, work)?;
                }
                self.reassign(&centroids, &near, points, owners, work)
            };
            if !done {
                return None;
            }
            let error: f64 = owners.iter().map(|o| f64::from(o.1)).sum();
            let counts = mini.then_some(&mut seen);
            let moved = self.update(&mut centroids, points, owners, counts, work)?;
            if moved / k as f64 <= EPSILON * error / owners.len() as f64 {
                break;
            }
        }
        Some(centroids)
    }

    // k-means++: agla centroid `D^2` (ab tak ke sabse paas wale centroid se doori) ke anupaat mein.
    fn init(&self, sample: &Aligned, work: &Work<'_>) -> Option<Aligned> {
        let n = sample.len();
        let k = self.k.clamp(1, n.max(1));
        let picked = spread(n, k * INIT_PER_CENTROID, self.seed);
        let m = picked.len();
        let mut rng = Rng(self.seed);
        let mut centroids = Aligned::new(sample.dim());
        centroids.reserve_exact(k);
        let mut far = vec![f32::INFINITY; m];
        centroids.push(sample.get(picked[(rng.unit() * m as f64) as usize]));
        let mut done = 0; // itne centroids tak `far` taaza
        while centroids.len() < k {
            let fresh = done..centroids.len();
            done = centroids.len();
            let chosen = &centroids;
            let ok = work.each(far.chunks_mut(POINTS).enumerate(), |(i, far)| {
                for from in fresh.clone().step_by(CENTROIDS) {
                    for (j, far) in far.iter_mut().enumerate() {
                        let p = sample.get(picked[i * POINTS + j]);
                        for c in from..fresh.end.min(from + CENTROIDS) {
                            *far = far.min((self.kernels.l2sq)(p, chosen.get(c)));
                        }
                    }
                }
            });
            if !ok {
                return None;
            }
            // Pehle tukda, phir uske andar: har chunaav par poora sample nahi chalna.
            let sum = |far: &[f32]| far.iter().map(|&d| f64::from(d)).sum::<f64>();
            let mut sums: Vec<f64> = far.chunks(POINTS).map(sum).collect();
            for _ in 0..(done / 8 + 1).min(k - done) {
                let total: f64 = sums.iter().sum();
                if total <= 0.0 {
                    break;
                }
                let mut left = rng.unit() * total;
                let part = sums
                    .iter()
                    .position(|&s| {
                        left -= s;
                        left < 0.0
                    })
                    .or_else(|| sums.iter().rposition(|&s| s > 0.0));
                let Some(part) = part else { break };
                left += sums[part];
                let range = part * POINTS..m.min((part + 1) * POINTS);
                let inside = &mut far[range.clone()];
                let one = inside
                    .iter()
                    .position(|&d| {
                        left -= f64::from(d);
                        left < 0.0 && d > 0.0
                    })
                    .or_else(|| inside.iter().rposition(|&d| d > 0.0));
                let Some(one) = one else { break };
                centroids.push(sample.get(picked[range.start + one]));
                inside[one] = 0.0; // isi chakkar mein dobara nahi
                sums[part] = sum(inside);
            }
            if centroids.len() == done {
                break; // saare points kisi na kisi centroid par hi hain: alag values itni hi thi
            }
        }
        Some(centroids)
    }

    // Har centroid ke sabse paas ke `NEAR` centroids (khud samet).
    fn neighbours(&self, centroids: &Aligned, work: &Work<'_>) -> Option<Vec<Vec<u32>>> {
        let k = centroids.len();
        let mut near: Vec<Vec<u32>> = vec![Vec::new(); k];
        let done = work.each(near.iter_mut().enumerate(), |(a, out)| {
            let mut all: Vec<(f32, u32)> = (0..k)
                .map(|b| {
                    let d = (self.kernels.l2sq)(centroids.get(a), centroids.get(b));
                    (d, b as u32)
                })
                .collect();
            let order = |x: &(f32, u32), y: &(f32, u32)| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1));
            if k > NEAR {
                all.select_nth_unstable_by(NEAR - 1, order);
                all.truncate(NEAR);
            }
            all.sort_unstable_by(order);
            *out = all.into_iter().map(|x| x.1).collect();
        });
        done.then_some(near)
    }

    // Sirf apne pichhle centroid aur uske padosiyon mein se chuno.
    fn reassign(
        &self,
        centroids: &Aligned,
        near: &[Vec<u32>],
        points: &Aligned,
        owners: &mut [Owner],
        work: &Work<'_>,
    ) -> bool {
        work.each(owners.chunks_mut(POINTS).enumerate(), |(i, owners)| {
            for (j, owner) in owners.iter_mut().enumerate() {
                let p = points.get(i * POINTS + j);
                let old = owner.0;
                *owner = (old, (self.kernels.l2sq)(p, centroids.get(old as usize)));
                for &c in &near[old as usize] {
                    let d = (self.kernels.l2sq)(p, centroids.get(c as usize));
                    if d < owner.1 {
                        *owner = (c, d);
                    }
                }
            }
        })
    }

    // Centroids ko apne points ke average par le jaao. Lautata hai kul khisakna (squared). `seen` = mini-batch: purane
    // chakkaron ke points ka vajan bhi.
    fn update(
        &self,
        centroids: &mut Aligned,
        points: &Aligned,
        owners: &[Owner],
        seen: Option<&mut Vec<u64>>,
        work: &Work<'_>,
    ) -> Option<f64> {
        let (k, dim) = (centroids.len(), points.dim());
        // Points centroid ke hisaab se (counting sort): har centroid ka jod ek hi thread par, points ke kram mein.
        let mut starts = vec![0usize; k + 1];
        owners.iter().for_each(|o| starts[o.0 as usize + 1] += 1);
        (0..k).for_each(|c| starts[c + 1] += starts[c]);
        let mut fill = starts.clone();
        let mut members = vec![0u32; owners.len()];
        for (i, o) in owners.iter().enumerate() {
            members[fill[o.0 as usize]] = i as u32;
            fill[o.0 as usize] += 1;
        }
        let of = |c: usize| &members[starts[c]..starts[c + 1]];
        let mut fresh = vec![0f32; k * dim];
        let old: &Aligned = centroids;
        let weights = seen.as_ref().map(|s| s.as_slice());
        let done = work.each(fresh.chunks_mut(dim).enumerate(), |(c, out)| {
            let before = weights.map_or(0, |w| w[c]);
            let mut sum: Vec<f64> = old
                .get(c)
                .iter()
                .map(|&x| f64::from(x) * before as f64)
                .collect();
            for &i in of(c) {
                let p = points.get(i as usize);
                sum.iter_mut().zip(p).for_each(|(s, &x)| *s += f64::from(x));
            }
            let count = before + of(c).len() as u64;
            if count == 0 {
                out.copy_from_slice(old.get(c));
                return;
            }
            for (out, s) in out.iter_mut().zip(sum) {
                *out = (s / count as f64) as f32;
            }
            if self.spherical {
                normalize(out);
            }
        });
        if !done {
            return None;
        }
        let mut sizes: Vec<usize> = (0..k).map(|c| of(c).len()).collect();
        if let Some(seen) = seen {
            seen.iter_mut()
                .zip(&sizes)
                .for_each(|(s, &n)| *s += n as u64);
            // Ek batch mein koi point na milna aam baat hai: khaali wahi jise kabhi kuch na mila.
            for (size, &s) in sizes.iter_mut().zip(seen.iter()) {
                *size = if s == 0 { 0 } else { (*size).max(1) };
            }
        }
        let mut taken: Vec<u32> = Vec::new();
        for empty in (0..k).filter(|&c| sizes[c] == 0).collect::<Vec<_>>() {
            // Sabse bade cluster ka wo point jo uske centroid se sabse door hai (beech wala naye average par hi baith sakta
            // hai: tab cluster khaali ka khaali).
            let Some(big) = (0..k).max_by_key(|&c| (sizes[c], std::cmp::Reverse(c))) else {
                break;
            };
            let far = |i: &u32| owners[*i as usize].1;
            let mut best: Option<u32> = None;
            for &i in of(big) {
                if far(&i) > best.map_or(0.0, |b| far(&b)) && !taken.contains(&i) {
                    best = Some(i);
                }
            }
            let Some(p) = best else {
                break; // sabse bada cluster hi ek point par hai: baantne ko kuch nahi
            };
            taken.push(p);
            fresh[empty * dim..(empty + 1) * dim].copy_from_slice(points.get(p as usize));
            sizes[empty] = sizes[big] / 2;
            sizes[big] -= sizes[empty];
            if sizes[empty] == 0 {
                break;
            }
        }
        let mut moved = 0.0;
        for (c, new) in fresh.chunks(dim).enumerate() {
            moved += f64::from((self.kernels.l2sq)(centroids.get(c), new));
            centroids.set(c, new);
        }
        Some(moved)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::simd;

    fn points(n: usize, dim: usize, groups: usize) -> Aligned {
        let mut rng = Rng(11);
        let centers: Vec<f32> = (0..groups * dim).map(|_| rng.unit() as f32 * 9.0).collect();
        let mut out = Aligned::new(dim);
        for i in 0..n {
            let c = i % groups;
            let v: Vec<f32> = (0..dim)
                .map(|d| centers[c * dim + d] + rng.unit() as f32)
                .collect();
            out.push(&v);
        }
        out
    }

    fn train(data: &Aligned, k: usize, threads: usize, change: fn(&mut KMeans)) -> Vec<Vec<f32>> {
        let mut opts = KMeans {
            k,
            seed: 5,
            spherical: false,
            mini_batch: false,
            kernels: simd::detect(),
        };
        change(&mut opts);
        let stop = AtomicBool::new(false);
        let work = Work {
            threads,
            stop: &stop,
        };
        let c = opts.train(data, &work).unwrap();
        (0..c.len()).map(|i| c.get(i).to_vec()).collect()
    }

    fn error(data: &Aligned, centroids: &[Vec<f32>]) -> f64 {
        (0..data.len())
            .map(|i| {
                let d = |c: &Vec<f32>| (simd::detect().l2sq)(c, data.get(i));
                f64::from(centroids.iter().map(d).fold(f32::INFINITY, f32::min))
            })
            .sum::<f64>()
            / data.len() as f64
    }

    // Threads ki ginti se kuch nahi badalta; seed se badalta hai. Padosi wala raasta (k > 256) bhi.
    #[test]
    fn same_seed_same_centroids_on_any_number_of_threads() {
        let data = points(6_000, 7, 40);
        for k in [30, 400] {
            let one = train(&data, k, 1, |_| {});
            assert_eq!(one.len(), k);
            assert_eq!(one, train(&data, k, 5, |_| {}));
            assert_ne!(one, train(&data, k, 1, |o| o.seed = 6));
        }
        let mini = |o: &mut KMeans| o.mini_batch = true;
        let data = points(25_000, 3, 9);
        assert_eq!(train(&data, 9, 1, mini), train(&data, 9, 4, mini));
    }

    // Har guchha apna centroid paata hai: error guchhe ke andar ke bikhraav (dim / 12) jitna.
    #[test]
    fn finds_the_real_groups() {
        let data = points(25_000, 6, 20);
        for change in [|_: &mut KMeans| {}, |o: &mut KMeans| o.mini_batch = true] {
            // Thode zyada centroids: theek 20 par koi bhi k-means kabhi do guchhe jod deta hai.
            let found = error(&data, &train(&data, 28, 4, change));
            assert!(found < 0.5 * 1.2, "{found}");
        }
    }

    // Padosi wala shortcut poore k-means se bas thoda peeche.
    #[test]
    fn the_neighbour_shortcut_is_about_as_good_as_full_rounds() {
        let data = points(8_000, 8, 300);
        let short = error(&data, &train(&data, 300, 4, |_| {}));
        let full = error(&data, &train(&data, 256, 4, |_| {}));
        assert!(
            short < full,
            "zyada centroids, kam error: {short} vs {full}"
        );
    }

    #[test]
    fn duplicates_and_tiny_samples_give_fewer_centroids() {
        let mut same = Aligned::new(2);
        (0..50).for_each(|i| same.push(&[f32::from(i % 3u8), 1.0]));
        let mut got = train(&same, 10, 2, |_| {});
        got.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(got, [[0.0, 1.0], [1.0, 1.0], [2.0, 1.0]]);
        let mut one = Aligned::new(2);
        one.push(&[4.0, 3.0]);
        assert_eq!(train(&one, 8, 2, |o| o.spherical = true), [[0.8, 0.6]]);
    }

    // Do centroids ek hi point ke paas: khaali wale ko bade cluster ka point milta hai.
    #[test]
    fn an_empty_cluster_takes_a_point_of_the_biggest_one() {
        let mut data = Aligned::new(1);
        (0..10u8).for_each(|i| data.push(&[f32::from(i)]));
        let mut centroids = Aligned::new(1);
        [4.0, 100.0, 9.0].iter().for_each(|&c| centroids.push(&[c]));
        let kernels = simd::detect();
        let stop = AtomicBool::new(false);
        let work = Work {
            threads: 1,
            stop: &stop,
        };
        let mut owners = vec![(0, 0.0); 10];
        assert!(assign(kernels, &centroids, &data, &mut owners, &work));
        let opts = KMeans {
            k: 3,
            seed: 1,
            spherical: false,
            mini_batch: false,
            kernels,
        };
        opts.update(&mut centroids, &data, &owners, None, &work)
            .unwrap();
        let now = centroids.get(1)[0];
        assert!((0.0..=6.0).contains(&now), "{now}");
        assert!(assign(kernels, &centroids, &data, &mut owners, &work));
        assert!((0..3).all(|c| owners.iter().any(|o| o.0 == c)));
    }

    #[test]
    fn stop_ends_the_training() {
        let data = points(500, 4, 5);
        let stop = AtomicBool::new(true);
        let work = Work {
            threads: 2,
            stop: &stop,
        };
        let opts = KMeans {
            k: 5,
            seed: 1,
            spherical: false,
            mini_batch: false,
            kernels: simd::detect(),
        };
        assert!(opts.train(&data, &work).is_none());
    }
}
