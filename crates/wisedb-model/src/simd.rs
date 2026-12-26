//! Distance kernels (Day 59): `std::arch` se AVX2+FMA, AVX-512F, NEON, aur har CPU par chalne wala portable fallback.
//!
//! CPU ki pehchaan **ek baar** hoti hai ([`detect`]); uske baad seedha function pointer call. Har kernel do slices mein
//! se chhote wali lambai tak hi chalta hai (safe: bahar kabhi nahi padhta).
//!
//! SIMD aur portable ke nateeje bit-dar-bit same nahi hote (jodne ka kram alag), farq ~1e-6 relative. Ek hi process
//! mein hamesha ek hi kernel chalta hai, isliye ordering consistent rehti hai.
//!
//! Day 62: compressed codes ke do integer kernels (`l2sq_u8`, `bit_dot`). Ye poore integers hain, isliye har CPU par
//! jawab **bilkul** same hai.

use std::sync::OnceLock;

/// Kaunsa kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 8-lane loop jise compiler khud vectorize karta hai (har CPU).
    Portable,
    /// x86_64 AVX2 + FMA (8 floats ek saath).
    Avx2,
    /// x86_64 AVX-512F (16 floats ek saath).
    Avx512,
    /// aarch64 NEON (4 floats ek saath).
    Neon,
}

/// Code ke bits vs query ke 4 bit-planes: [`Kernels::bit_dot`].
pub type BitDot = fn(&[u8], &[[u64; 4]]) -> (u32, u32);

/// Ek CPU feature set ke kernels.
#[derive(Clone, Copy, Debug)]
pub struct Kernels {
    /// Kaunsa hai.
    pub kind: Kind,
    /// Squared L2 distance (sqrt nahi).
    pub l2sq: fn(&[f32], &[f32]) -> f32,
    /// Dot product.
    pub dot: fn(&[f32], &[f32]) -> f32,
    /// Squared L2 distance do `u8` codes ka (Sq8). 65,535 dims tak `u32` mein samata hai (255^2 * 65535 < 2^32).
    pub l2sq_u8: fn(&[u8], &[u8]) -> u32,
    /// Binary code aur 4-bit query (har 64 bits ke 4 bit-planes) ka dot: `(code ke 1 bits, un bits par query ka jod)`.
    pub bit_dot: BitDot,
}

// Portable: 8 alag accumulators, compiler inhe SIMD lanes mein badal deta hai.
const LANES: usize = 8;

fn l2sq_portable(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let (ca, ta) = a.as_chunks::<LANES>();
    let (cb, tb) = b.as_chunks::<LANES>();
    let mut acc = [0f32; LANES];
    for (x, y) in ca.iter().zip(cb) {
        for i in 0..LANES {
            let d = x[i] - y[i];
            acc[i] += d * d;
        }
    }
    let mut sum: f32 = acc.iter().sum();
    for (x, y) in ta.iter().zip(tb) {
        let d = x - y;
        sum += d * d;
    }
    sum
}

fn dot_portable(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let (ca, ta) = a.as_chunks::<LANES>();
    let (cb, tb) = b.as_chunks::<LANES>();
    let mut acc = [0f32; LANES];
    for (x, y) in ca.iter().zip(cb) {
        for i in 0..LANES {
            acc[i] += x[i] * y[i];
        }
    }
    let mut sum: f32 = acc.iter().sum();
    for (x, y) in ta.iter().zip(tb) {
        sum += x * y;
    }
    sum
}

fn l2sq_u8_portable(a: &[u8], b: &[u8]) -> u32 {
    a.iter().zip(b).fold(0u32, |sum, (&x, &y)| {
        let d = u32::from(x.abs_diff(y));
        sum.wrapping_add(d * d) // dims ki seema mein overflow hota hi nahi
    })
}

// `popcnt` wala kernel bhi yahi loop hai: `count_ones` CPU feature chalu hone par ek instruction ban jaata hai.
#[inline(always)]
fn bit_dot_loop(code: &[u8], planes: &[[u64; 4]]) -> (u32, u32) {
    let (mut ones, mut sum) = (0u32, 0u32);
    for (bytes, plane) in code.as_chunks::<8>().0.iter().zip(planes) {
        let bits = u64::from_le_bytes(*bytes);
        ones += bits.count_ones();
        for (j, p) in plane.iter().enumerate() {
            sum += (bits & p).count_ones() << j;
        }
    }
    (ones, sum)
}

fn bit_dot_portable(code: &[u8], planes: &[[u64; 4]]) -> (u32, u32) {
    bit_dot_loop(code, planes)
}

static PORTABLE: Kernels = Kernels {
    kind: Kind::Portable,
    l2sq: l2sq_portable,
    dot: dot_portable,
    l2sq_u8: l2sq_u8_portable,
    bit_dot: bit_dot_portable,
};

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;

    // 8 floats ke register ka jod.
    // SAFETY: sirf AVX2 wale kernels ke andar se bulate hain.
    #[target_feature(enable = "avx2")]
    unsafe fn hsum256(v: __m256) -> f32 {
        let hi = _mm256_extractf128_ps(v, 1);
        let x = _mm_add_ps(_mm256_castps256_ps128(v), hi); // 4 lanes
        let x = _mm_add_ps(x, _mm_movehl_ps(x, x)); // 2 lanes
        let x = _mm_add_ss(x, _mm_shuffle_ps(x, x, 1)); // 1 lane
        _mm_cvtss_f32(x)
    }

    // SAFETY: caller AVX2 + FMA ki maujoodgi check kar chuka ho.
    #[target_feature(enable = "avx2,fma")]
    unsafe fn l2sq_avx2_impl(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let mut i = 0;
        // 4 accumulators: FMA ki latency chhupti hai.
        let mut s = [_mm256_setzero_ps(); 4];
        while i + 32 <= n {
            for (j, acc) in s.iter_mut().enumerate() {
                // SAFETY: i + j * 8 + 8 <= i + 32 <= n, dono slices kam se kam n lambe.
                let d = unsafe {
                    _mm256_sub_ps(
                        _mm256_loadu_ps(pa.add(i + j * 8)),
                        _mm256_loadu_ps(pb.add(i + j * 8)),
                    )
                };
                *acc = _mm256_fmadd_ps(d, d, *acc);
            }
            i += 32;
        }
        let mut total = _mm256_add_ps(_mm256_add_ps(s[0], s[1]), _mm256_add_ps(s[2], s[3]));
        while i + 8 <= n {
            // SAFETY: i + 8 <= n.
            let d =
                unsafe { _mm256_sub_ps(_mm256_loadu_ps(pa.add(i)), _mm256_loadu_ps(pb.add(i))) };
            total = _mm256_fmadd_ps(d, d, total);
            i += 8;
        }
        // SAFETY: AVX2 is function mein chalu hai.
        let mut sum = unsafe { hsum256(total) };
        for (x, y) in a[i..n].iter().zip(&b[i..n]) {
            sum += (x - y) * (x - y);
        }
        sum
    }

    // SAFETY: caller AVX2 + FMA ki maujoodgi check kar chuka ho.
    #[target_feature(enable = "avx2,fma")]
    unsafe fn dot_avx2_impl(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let mut i = 0;
        let mut s = [_mm256_setzero_ps(); 4];
        while i + 32 <= n {
            for (j, acc) in s.iter_mut().enumerate() {
                // SAFETY: i + j * 8 + 8 <= i + 32 <= n.
                let (x, y) = unsafe {
                    (
                        _mm256_loadu_ps(pa.add(i + j * 8)),
                        _mm256_loadu_ps(pb.add(i + j * 8)),
                    )
                };
                *acc = _mm256_fmadd_ps(x, y, *acc);
            }
            i += 32;
        }
        let mut total = _mm256_add_ps(_mm256_add_ps(s[0], s[1]), _mm256_add_ps(s[2], s[3]));
        while i + 8 <= n {
            // SAFETY: i + 8 <= n.
            let (x, y) = unsafe { (_mm256_loadu_ps(pa.add(i)), _mm256_loadu_ps(pb.add(i))) };
            total = _mm256_fmadd_ps(x, y, total);
            i += 8;
        }
        // SAFETY: AVX2 is function mein chalu hai.
        let mut sum = unsafe { hsum256(total) };
        for (x, y) in a[i..n].iter().zip(&b[i..n]) {
            sum += x * y;
        }
        sum
    }

    // SAFETY: caller AVX-512F ki maujoodgi check kar chuka ho.
    #[target_feature(enable = "avx512f")]
    unsafe fn l2sq_avx512_impl(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let mut total = _mm512_setzero_ps();
        let mut i = 0;
        while i + 16 <= n {
            // SAFETY: i + 16 <= n.
            let d =
                unsafe { _mm512_sub_ps(_mm512_loadu_ps(pa.add(i)), _mm512_loadu_ps(pb.add(i))) };
            total = _mm512_fmadd_ps(d, d, total);
            i += 16;
        }
        if i < n {
            // Bacha hua hissa: mask se sirf utne hi lanes padhte hain.
            let mask = (1u16 << (n - i)) - 1;
            // SAFETY: mask ke bahar wale lanes memory se padhe hi nahi jaate.
            let d = unsafe {
                _mm512_sub_ps(
                    _mm512_maskz_loadu_ps(mask, pa.add(i)),
                    _mm512_maskz_loadu_ps(mask, pb.add(i)),
                )
            };
            total = _mm512_fmadd_ps(d, d, total);
        }
        _mm512_reduce_add_ps(total)
    }

    // SAFETY: caller AVX-512F ki maujoodgi check kar chuka ho.
    #[target_feature(enable = "avx512f")]
    unsafe fn dot_avx512_impl(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let mut total = _mm512_setzero_ps();
        let mut i = 0;
        while i + 16 <= n {
            // SAFETY: i + 16 <= n.
            let (x, y) = unsafe { (_mm512_loadu_ps(pa.add(i)), _mm512_loadu_ps(pb.add(i))) };
            total = _mm512_fmadd_ps(x, y, total);
            i += 16;
        }
        if i < n {
            let mask = (1u16 << (n - i)) - 1;
            // SAFETY: mask ke bahar wale lanes memory se padhe hi nahi jaate.
            let (x, y) = unsafe {
                (
                    _mm512_maskz_loadu_ps(mask, pa.add(i)),
                    _mm512_maskz_loadu_ps(mask, pb.add(i)),
                )
            };
            total = _mm512_fmadd_ps(x, y, total);
        }
        _mm512_reduce_add_ps(total)
    }

    // SAFETY: caller AVX2 ki maujoodgi check kar chuka ho.
    #[target_feature(enable = "avx2")]
    unsafe fn l2sq_u8_avx2_impl(a: &[u8], b: &[u8]) -> u32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let zero = _mm256_setzero_si256();
        let mut total = zero;
        let mut i = 0;
        while i + 32 <= n {
            // SAFETY: i + 32 <= n, dono slices kam se kam n lambe.
            let (x, y) = unsafe {
                (
                    _mm256_loadu_si256(pa.add(i).cast()),
                    _mm256_loadu_si256(pb.add(i).cast()),
                )
            };
            // |x - y|: saturating minus ki ek disha hamesha 0 hoti hai.
            let d = _mm256_or_si256(_mm256_subs_epu8(x, y), _mm256_subs_epu8(y, x));
            // u8 -> u16 (kram lane ke andar badalta hai, jod ke liye farq nahi), phir square aur jode mein jod.
            let (lo, hi) = (_mm256_unpacklo_epi8(d, zero), _mm256_unpackhi_epi8(d, zero));
            total = _mm256_add_epi32(total, _mm256_madd_epi16(lo, lo));
            total = _mm256_add_epi32(total, _mm256_madd_epi16(hi, hi));
            i += 32;
        }
        let mut lanes = [0u32; 8];
        // SAFETY: `lanes` theek 32 bytes ka hai.
        unsafe { _mm256_storeu_si256(lanes.as_mut_ptr().cast(), total) };
        let sum = lanes.iter().fold(0u32, |s, &x| s.wrapping_add(x));
        sum.wrapping_add(super::l2sq_u8_portable(&a[i..n], &b[i..n]))
    }

    // SAFETY: caller POPCNT ki maujoodgi check kar chuka ho.
    #[target_feature(enable = "popcnt")]
    unsafe fn bit_dot_popcnt_impl(code: &[u8], planes: &[[u64; 4]]) -> (u32, u32) {
        super::bit_dot_loop(code, planes)
    }

    // Ye safe wrappers sirf `super::kernels` deta hai, aur wo pehle CPU feature check karta hai.
    pub(super) fn l2sq_avx2(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: `kernels(Kind::Avx2)` ne avx2 + fma detect kiye bina ye pointer nahi diya.
        unsafe { l2sq_avx2_impl(a, b) }
    }
    pub(super) fn dot_avx2(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: upar jaisa.
        unsafe { dot_avx2_impl(a, b) }
    }
    pub(super) fn l2sq_u8_avx2(a: &[u8], b: &[u8]) -> u32 {
        // SAFETY: `kernels` Avx2 aur Avx512 dono ke liye avx2 detect karta hai.
        unsafe { l2sq_u8_avx2_impl(a, b) }
    }
    pub(super) fn bit_dot_popcnt(code: &[u8], planes: &[[u64; 4]]) -> (u32, u32) {
        // SAFETY: `kernels` Avx2 aur Avx512 dono ke liye popcnt detect karta hai.
        unsafe { bit_dot_popcnt_impl(code, planes) }
    }
    pub(super) fn l2sq_avx512(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: `kernels(Kind::Avx512)` ne avx512f detect kiye bina ye pointer nahi diya.
        unsafe { l2sq_avx512_impl(a, b) }
    }
    pub(super) fn dot_avx512(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: upar jaisa.
        unsafe { dot_avx512_impl(a, b) }
    }
}

#[cfg(target_arch = "x86_64")]
static AVX2: Kernels = Kernels {
    kind: Kind::Avx2,
    l2sq: x86::l2sq_avx2,
    dot: x86::dot_avx2,
    l2sq_u8: x86::l2sq_u8_avx2,
    bit_dot: x86::bit_dot_popcnt,
};

#[cfg(target_arch = "x86_64")]
static AVX512: Kernels = Kernels {
    kind: Kind::Avx512,
    l2sq: x86::l2sq_avx512,
    dot: x86::dot_avx512,
    // Integer kernels AVX2 wale hi: har AVX-512 CPU par AVX2 hai, aur ye yahan sach mein test hote hain.
    l2sq_u8: x86::l2sq_u8_avx2,
    bit_dot: x86::bit_dot_popcnt,
};

#[cfg(target_arch = "aarch64")]
mod arm {
    use std::arch::aarch64::*;

    // SAFETY: NEON har aarch64 CPU par hota hai; load slices ke andar hi rehte hain.
    #[target_feature(enable = "neon")]
    unsafe fn l2sq_neon_impl(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let mut total = vdupq_n_f32(0.0);
        let mut i = 0;
        while i + 4 <= n {
            // SAFETY: i + 4 <= n.
            let d =
                unsafe { vsubq_f32(vld1q_f32(a.as_ptr().add(i)), vld1q_f32(b.as_ptr().add(i))) };
            total = vfmaq_f32(total, d, d);
            i += 4;
        }
        let mut sum = vaddvq_f32(total);
        for (x, y) in a[i..n].iter().zip(&b[i..n]) {
            sum += (x - y) * (x - y);
        }
        sum
    }

    // SAFETY: upar jaisa.
    #[target_feature(enable = "neon")]
    unsafe fn dot_neon_impl(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let mut total = vdupq_n_f32(0.0);
        let mut i = 0;
        while i + 4 <= n {
            // SAFETY: i + 4 <= n.
            let (x, y) = unsafe { (vld1q_f32(a.as_ptr().add(i)), vld1q_f32(b.as_ptr().add(i))) };
            total = vfmaq_f32(total, x, y);
            i += 4;
        }
        let mut sum = vaddvq_f32(total);
        for (x, y) in a[i..n].iter().zip(&b[i..n]) {
            sum += x * y;
        }
        sum
    }

    // SAFETY: upar jaisa.
    #[target_feature(enable = "neon")]
    unsafe fn l2sq_u8_neon_impl(a: &[u8], b: &[u8]) -> u32 {
        let n = a.len().min(b.len());
        let mut total = vdupq_n_u32(0);
        let mut i = 0;
        while i + 16 <= n {
            // SAFETY: i + 16 <= n.
            let d = unsafe { vabdq_u8(vld1q_u8(a.as_ptr().add(i)), vld1q_u8(b.as_ptr().add(i))) };
            total = vpadalq_u16(total, vmull_u8(vget_low_u8(d), vget_low_u8(d)));
            total = vpadalq_u16(total, vmull_high_u8(d, d));
            i += 16;
        }
        vaddvq_u32(total).wrapping_add(super::l2sq_u8_portable(&a[i..n], &b[i..n]))
    }

    pub(super) fn l2sq_u8_neon(a: &[u8], b: &[u8]) -> u32 {
        // SAFETY: aarch64 par NEON baseline hai.
        unsafe { l2sq_u8_neon_impl(a, b) }
    }
    pub(super) fn l2sq_neon(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: aarch64 par NEON baseline hai.
        unsafe { l2sq_neon_impl(a, b) }
    }
    pub(super) fn dot_neon(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: upar jaisa.
        unsafe { dot_neon_impl(a, b) }
    }
}

#[cfg(target_arch = "aarch64")]
static NEON: Kernels = Kernels {
    kind: Kind::Neon,
    l2sq: arm::l2sq_neon,
    dot: arm::dot_neon,
    l2sq_u8: arm::l2sq_u8_neon,
    bit_dot: bit_dot_portable, // aarch64 par `count_ones` pehle se NEON `cnt` hai
};

/// Is CPU par `kind` chal sakta ho to uske kernels, warna `None`.
pub fn kernels(kind: Kind) -> Option<&'static Kernels> {
    match kind {
        Kind::Portable => Some(&PORTABLE),
        #[cfg(target_arch = "x86_64")]
        Kind::Avx2 => (std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("popcnt"))
        .then_some(&AVX2),
        #[cfg(target_arch = "x86_64")]
        Kind::Avx512 => (std::arch::is_x86_feature_detected!("avx512f")
            && std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("popcnt"))
        .then_some(&AVX512),
        #[cfg(target_arch = "aarch64")]
        Kind::Neon => Some(&NEON),
        _ => None,
    }
}

/// Is CPU ka sabse tez kernel (pehli call par tay, phir yaad).
pub fn detect() -> &'static Kernels {
    static BEST: OnceLock<&'static Kernels> = OnceLock::new();
    BEST.get_or_init(|| {
        [Kind::Avx512, Kind::Avx2, Kind::Neon]
            .into_iter()
            .find_map(kernels)
            .unwrap_or(&PORTABLE)
    })
}

/// `p` se shuru hone wali cache lines ko pehle se cache mein mangwao (sirf ishaara; galat pointer se bhi fault nahi).
#[inline]
pub fn prefetch(p: *const u8) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: prefetch memory padhta nahi, sirf CPU ko ishaara hai; SSE har x86_64 par hai.
    unsafe {
        std::arch::x86_64::_mm_prefetch::<{ std::arch::x86_64::_MM_HINT_T0 }>(p.cast());
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: `prfm` hint instruction hai: register / memory nahi badalta, fault nahi karta.
    unsafe {
        std::arch::asm!("prfm pldl1keep, [{p}]", p = in(reg) p, options(nostack, readonly, preserves_flags));
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    let _ = p; // baaki CPU: kuch nahi
}
