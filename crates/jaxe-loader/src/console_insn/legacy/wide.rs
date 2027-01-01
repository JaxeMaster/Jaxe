//! Single-precision FMA for AVX hosts without FMA3.
//!
//! The product of two finite binary32 values is exact in binary64, even
//! at either extreme of the exponent range. Directed rounding twice in
//! the same direction is safe. For nearest-even, a rounded binary64 sum
//! can land on a binary32 midpoint. Recover the side of the midpoint
//! before narrowing. Explicit AVX instructions honor the caller's MXCSR.
use std::arch::asm;

static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
pub(super) fn enabled() -> bool {
    *ON.get_or_init(|| {
        super::functions::blocks()
            && std::is_x86_feature_detected!("avx")
            && !std::env::var("JAXE_LEGACY_WIDE_FMA").is_ok_and(|s| s.trim() == "0")
    })
}

// Never initialize settings from an exception handler.
pub(super) fn active() -> bool {
    ON.get() == Some(&true)
}

const LOW: u64 = (1 << 29) - 1;
const HALF: u64 = 1 << 28;
const MIN_NORMAL: u64 = 897 << 52;

#[cold]
fn midpoint(product: f64, addend: f64, sum: f64) -> f64 {
    let mag = sum.to_bits() & (u64::MAX >> 1);
    if mag < MIN_NORMAL {
        // Subnormals are on a fixed grid of 2^-149. The halfway bit
        // moves one position left for every exponent below -126.
        let shift = 897 - (mag >> 52);
        if shift > 24 || mag & ((LOW << shift) | ((1 << shift) - 1)) != HALF << shift {
            return sum;
        }
    }
    let (a, b) = if product.abs() >= addend.abs() {
        (product, addend)
    } else {
        (addend, product)
    };
    let residual: f64;
    // SAFETY: this path runs inside the AVX-only translation. For round
    // to nearest, FastTwoSum gives the exact residual. In a directed mode
    // either adjacent double narrows the same way as the midpoint.
    unsafe {
        asm!(
            "vsubsd {r}, {sum}, {a}","vsubsd {r}, {b}, {r}",
            r=out(xmm_reg) residual, sum=in(xmm_reg) sum, a=in(xmm_reg) a, b=in(xmm_reg) b,
            options(nostack,nomem,preserves_flags)
        )
    };
    if residual == 0.0 {
        return sum;
    }
    let bits = sum.to_bits();
    f64::from_bits(if residual.is_sign_negative() == sum.is_sign_negative() {
        bits + 1
    } else {
        bits - 1
    })
}

#[inline]
pub(super) fn lane(args: [u32; 3], neg: u32, sub: u32, wide: bool) -> u32 {
    // Preserve the original sign and payload for NaNs, even in a negated form.
    if !wide || args.iter().any(|v| v & 0x7fff_ffff >= 0x7f80_0000) {
        return super::fp::translated::<23, 8>(args.map(u64::from), neg != 0, sub != 0) as u32;
    }
    let [x, y, z] = [args[0] ^ neg, args[1], args[2] ^ sub].map(f32::from_bits);
    let (product, addend, sum): (f64, f64, f64);
    // SAFETY: only called from the AVX path. Widen before either operation.
    unsafe {
        asm!(
            "vcvtss2sd {p}, {x}, {x}",
            "vcvtss2sd {s}, {y}, {y}",
            "vcvtss2sd {a}, {z}, {z}",
            "vmulsd {p}, {p}, {s}",
            "vaddsd {s}, {p}, {a}",
            x=in(xmm_reg) x,y=in(xmm_reg) y,z=in(xmm_reg) z,
            p=out(xmm_reg) product,a=out(xmm_reg) addend,s=out(xmm_reg) sum,
            options(nostack,nomem,preserves_flags)
        )
    };
    let bits = sum.to_bits();
    let mag = bits & (u64::MAX >> 1);
    let adjusted = if bits & LOW == HALF || mag < MIN_NORMAL && mag != 0 {
        midpoint(product, addend, sum)
    } else {
        sum
    };
    let result: f32;
    // SAFETY: round once to the target width, including FTZ and signed zero.
    unsafe {
        asm!("vcvtsd2ss {r}, {v}, {v}",r=lateout(xmm_reg) result,v=in(xmm_reg) adjusted,options(nostack,nomem,preserves_flags))
    };
    result.to_bits()
}

// Widen four lanes in parallel. Gather only the low 32 bits of each
// sum for the midpoint test. A lane below the normal range or unordered
// also takes the scalar path. Exact zero needs no correction.
#[target_feature(enable = "avx")]
pub(super) unsafe fn four(
    x: &[u32],
    y: &[u32],
    z: &[u32],
    dst: &mut [u32],
    neg: u32,
    signs: [u32; 2],
) {
    use std::arch::x86_64::*;
    assert!(x.len() >= 4 && y.len() >= 4 && z.len() >= 4 && dst.len() >= 4);
    // Widening even a discarded NaN lane can set a flag the fused
    // instruction would suppress. Test the raw bits before conversion.
    let nonfinite = |v: &[u32]| v[..4].iter().any(|b| b & 0x7f80_0000 == 0x7f80_0000);
    if nonfinite(x) || nonfinite(y) || nonfinite(z) {
        for j in 0..4 {
            dst[j] = lane([x[j], y[j], z[j]], neg, signs[j & 1], true);
        }
        return;
    }
    let flips = [signs[0], signs[1], signs[0], signs[1]];
    let mask = [neg; 4];
    let bad: u32;
    let sum: __m256d;
    // SAFETY: unaligned 16-byte reads within the checked slices. No
    // integer operation is wider than XMM. AVX supports four doubles.
    unsafe {
        asm!(
            "vmovups xmm0,[{x}]",
            "vxorps xmm0,xmm0,[{mask}]",
            "vcvtps2pd ymm0,xmm0",
            "vcvtps2pd ymm1,[{y}]",
            "vmulpd ymm0,ymm0,ymm1",
            "vmovups xmm1,[{z}]",
            "vxorps xmm1,xmm1,[{flips}]",
            "vcvtps2pd ymm1,xmm1",
            "vaddpd {s},ymm0,ymm1",
            "vextractf128 xmm1,{s},1",
            "vshufps xmm0,{s:x},xmm1,0x88",
            "vshufps xmm1,{s:x},xmm1,0xdd",
            "vpslld xmm0,xmm0,3",
            "vpcmpeqd xmm2,xmm2,xmm2",
            "vpslld xmm3,xmm2,31",
            "vpcmpeqd xmm0,xmm0,xmm3",
            // h is the magnitude's high dword. (h - 1) modulo 2^31
            // is small for tiny nonzero results. Check NaNs separately.
            "vpsrld xmm3,xmm2,1",
            "vpand xmm1,xmm1,xmm3",
            "vpaddd xmm1,xmm1,xmm2",
            "vpand xmm1,xmm1,xmm3",
            "vpcmpgtd xmm1,xmm4,xmm1",
            "vpor xmm0,xmm0,xmm1",
            "vmovmskps {bad:e},xmm0",
            "vcmpunordpd ymm1,{s},{s}",
            "vmovmskpd {nan:e},ymm1",
            "or {bad:e},{nan:e}",
            x=in(reg)x.as_ptr(),y=in(reg)y.as_ptr(),z=in(reg)z.as_ptr(),
            mask=in(reg)mask.as_ptr(),flips=in(reg)flips.as_ptr(),
            s=out(ymm_reg)sum,bad=out(reg)bad,nan=out(reg)_,
            out("ymm0") _,out("ymm1") _,out("xmm2") _,out("xmm3") _,
            in("xmm4")_mm_set1_epi32((897<<20)-1),
            options(nostack,readonly)
        )
    };
    // The widened sums of the other lanes are still valid. Mask out
    // exceptional lanes *before* narrowing: even a discarded conversion
    // could set sticky MXCSR bits. Keep the all-exceptional path scalar.
    if bad == 0 {
        // SAFETY: the four destination lanes are writable. Respect MXCSR.
        unsafe {
            asm!("vcvtpd2ps xmm0,{s}","vmovups [{d}],xmm0",s=in(ymm_reg) sum,d=in(reg)dst.as_mut_ptr(),out("xmm0") _,options(nostack,preserves_flags))
        };
        return;
    }
    let mut pending = bad & 15;
    if pending != 15 {
        let keep = _mm256_set_epi64x(
            if pending & 8 == 0 { -1 } else { 0 },
            if pending & 4 == 0 { -1 } else { 0 },
            if pending & 2 == 0 { -1 } else { 0 },
            if pending & 1 == 0 { -1 } else { 0 },
        );
        let safe = _mm256_and_pd(sum, _mm256_castsi256_pd(keep));
        // SAFETY: the same four writable lanes. Use MXCSR even if the
        // compiler assumes default rounding for ordinary Rust casts.
        unsafe {
            asm!("vcvtpd2ps xmm0,{s}","vmovups [{d}],xmm0",s=in(ymm_reg) safe,d=in(reg)dst.as_mut_ptr(),out("xmm0") _,options(nostack,preserves_flags))
        };
    }
    while pending != 0 {
        let j = pending.trailing_zeros() as usize;
        pending &= pending - 1;
        dst[j] = lane([x[j], y[j], z[j]], neg, signs[j & 1], true);
    }
}
