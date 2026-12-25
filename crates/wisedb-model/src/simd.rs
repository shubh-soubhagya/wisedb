//! Distance kernels (Day 59): `std::arch` se AVX2+FMA, AVX-512F, NEON, aur har CPU par chalne wala portable fallback.
//!
//! CPU ki pehchaan **ek baar** hoti hai ([`detect`]); uske baad seedha function pointer call. Har kernel do slices mein
//! se chhote wali lambai tak hi chalta hai (safe: bahar kabhi nahi padhta).
//!
//! SIMD aur portable ke nateeje bit-dar-bit same nahi hote (jodne ka kram alag), farq ~1e-6 relative. Ek hi process
//! mein hamesha ek hi kernel chalta hai, isliye ordering consistent rehti hai.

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

/// Ek CPU feature set ke do kernels.
#[derive(Clone, Copy, Debug)]
pub struct Kernels {
    /// Kaunsa hai.
    pub kind: Kind,
    /// Squared L2 distance (sqrt nahi).
    pub l2sq: fn(&[f32], &[f32]) -> f32,
    /// Dot product.
    pub dot: fn(&[f32], &[f32]) -> f32,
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

static PORTABLE: Kernels = Kernels {
    kind: Kind::Portable,
    l2sq: l2sq_portable,
    dot: dot_portable,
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

    // Ye safe wrappers sirf `super::kernels` deta hai, aur wo pehle CPU feature check karta hai.
    pub(super) fn l2sq_avx2(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: `kernels(Kind::Avx2)` ne avx2 + fma detect kiye bina ye pointer nahi diya.
        unsafe { l2sq_avx2_impl(a, b) }
    }
    pub(super) fn dot_avx2(a: &[f32], b: &[f32]) -> f32 {
        // SAFETY: upar jaisa.
        unsafe { dot_avx2_impl(a, b) }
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
};

#[cfg(target_arch = "x86_64")]
static AVX512: Kernels = Kernels {
    kind: Kind::Avx512,
    l2sq: x86::l2sq_avx512,
    dot: x86::dot_avx512,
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
};

/// Is CPU par `kind` chal sakta ho to uske kernels, warna `None`.
pub fn kernels(kind: Kind) -> Option<&'static Kernels> {
    match kind {
        Kind::Portable => Some(&PORTABLE),
        #[cfg(target_arch = "x86_64")]
        Kind::Avx2 => (std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma"))
        .then_some(&AVX2),
        #[cfg(target_arch = "x86_64")]
        Kind::Avx512 => std::arch::is_x86_feature_detected!("avx512f").then_some(&AVX512),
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
