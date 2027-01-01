//! Fused operations and half conversions. Keep scalar high lanes from
//! operand one and round directly to the destination format.
use super::vector::V;
use super::*;
const INVALID: u32 = 1;
const DENORMAL: u32 = 2;
const OVERFLOW: u32 = 8;
const UNDERFLOW: u32 = 16;
const INEXACT: u32 = 32;

pub(super) fn expand(x: u16, status: &mut u32) -> u32 {
    let sign = (x as u32 & 0x8000) << 16;
    let exp = (x >> 10) & 31;
    let frac = u32::from(x & 1023);
    sign | match exp {
        0 if frac == 0 => 0,
        0 => {
            let shift = frac.leading_zeros() - 21;
            ((113 - shift) << 23) | ((frac << shift) & 1023) << 13
        }
        31 if frac != 0 => {
            if frac & 512 == 0 {
                *status |= INVALID
            }
            0x7fc0_0000 | (frac << 13)
        }
        31 => 0x7f80_0000,
        _ => ((u32::from(exp) + 112) << 23) | (frac << 13),
    }
}
pub(super) fn narrow(x: u32, mode: u32, status: &mut u32) -> u16 {
    let sign = ((x >> 16) & 0x8000) as u16;
    let e = ((x >> 23) & 255) as i32;
    let frac = x & 0x7fffff;
    if e == 255 {
        if frac == 0 {
            return sign | 0x7c00;
        }
        if frac & 0x400000 == 0 {
            *status |= INVALID
        }
        return sign | 0x7e00 | (frac >> 13) as u16;
    }
    if e == 0 {
        if frac == 0 || *status & 64 != 0 {
            return sign;
        }
        *status |= DENORMAL;
    }
    let away = match mode {
        1 => sign != 0,
        2 => sign == 0,
        _ => false,
    };
    let mantissa = if e == 0 { frac } else { 0x800000 | frac };
    // For values smaller than the smallest half subnormal the sticky bit
    // still matters in directed modes. Clamping keeps all shifts in range.
    let shift = (126 - e).clamp(13, 25);
    let mut magnitude = if e < 113 {
        mantissa >> shift
    } else {
        (((e - 112) as u32) << 10) | (frac >> 13)
    };
    let loss = mantissa & ((1 << shift) - 1);
    let half = 1 << (shift - 1);
    if loss != 0 {
        *status |= INEXACT;
        if away || mode == 0 && (loss > half || loss == half && magnitude & 1 != 0) {
            magnitude += 1
        }
        // F16C tests tininess after rounding to 11 significant bits with
        // an unbounded exponent. Just below 2^-14 that step is half a
        // subnormal ULP. Rounding directly on the subnormal grid can
        // give a normal result that must still raise underflow.
        let tiny_limit = if away {
            0x387f_e001
        } else if mode == 0 {
            0x387f_f000
        } else {
            0x3880_0000
        };
        if (x & 0x7fff_ffff) < tiny_limit {
            *status |= UNDERFLOW
        }
    }
    if magnitude >= 0x7c00 {
        *status |= OVERFLOW | INEXACT;
        return sign | if mode == 0 || away { 0x7c00 } else { 0x7bff };
    }
    sign | magnitude as u16
}

pub(super) fn form(op: Mnemonic, lane: usize) -> Option<(u32, bool, bool)> {
    use Mnemonic::*;
    Some(match op {
        Vfmadd132pd | Vfmadd132ps | Vfmadd132sd | Vfmadd132ss => (132, false, false),
        Vfmadd213pd | Vfmadd213ps | Vfmadd213sd | Vfmadd213ss => (213, false, false),
        Vfmadd231pd | Vfmadd231ps | Vfmadd231sd | Vfmadd231ss => (231, false, false),
        Vfmsub132pd | Vfmsub132ps | Vfmsub132sd | Vfmsub132ss => (132, false, true),
        Vfmsub213pd | Vfmsub213ps | Vfmsub213sd | Vfmsub213ss => (213, false, true),
        Vfmsub231pd | Vfmsub231ps | Vfmsub231sd | Vfmsub231ss => (231, false, true),
        Vfnmadd132pd | Vfnmadd132ps | Vfnmadd132sd | Vfnmadd132ss => (132, true, false),
        Vfnmadd213pd | Vfnmadd213ps | Vfnmadd213sd | Vfnmadd213ss => (213, true, false),
        Vfnmadd231pd | Vfnmadd231ps | Vfnmadd231sd | Vfnmadd231ss => (231, true, false),
        Vfnmsub132pd | Vfnmsub132ps | Vfnmsub132sd | Vfnmsub132ss => (132, true, true),
        Vfnmsub213pd | Vfnmsub213ps | Vfnmsub213sd | Vfnmsub213ss => (213, true, true),
        Vfnmsub231pd | Vfnmsub231ps | Vfnmsub231sd | Vfnmsub231ss => (231, true, true),
        Vfmaddsub132pd | Vfmaddsub132ps => (132, false, lane.is_multiple_of(2)),
        Vfmaddsub213pd | Vfmaddsub213ps => (213, false, lane.is_multiple_of(2)),
        Vfmaddsub231pd | Vfmaddsub231ps => (231, false, lane.is_multiple_of(2)),
        Vfmsubadd132pd | Vfmsubadd132ps => (132, false, !lane.is_multiple_of(2)),
        Vfmsubadd213pd | Vfmsubadd213ps => (213, false, !lane.is_multiple_of(2)),
        Vfmsubadd231pd | Vfmsubadd231ps => (231, false, !lane.is_multiple_of(2)),
        _ => return None,
    })
}

// An exact binary64 product needs at most 106 bits. Align the leading bit
// at 125, leaving room for carry above and guard, round and sticky below.
// Large exponent gaps cannot cause deep cancellation, so one sticky bit
// retains all the information needed when the smaller term is shifted out.
fn align(value: u128, exponent: i32, common: i32) -> u128 {
    if value == 0 {
        return 0;
    }
    let shift = 125 + exponent - common;
    if shift >= 0 {
        value << shift
    } else {
        let n = (-shift).min(127);
        (value >> n) | u128::from(value & ((1u128 << n) - 1) != 0)
    }
}

// Compute the fused result as bits. In particular, the Windows software CRT
// can pass through a signaling NaN and lose the sign of a rounded zero.
fn multiply_add<const M: u32, const E: u32>(
    args: [u64; 3],
    negate: bool,
    subtract: bool,
    status: &mut u32,
) -> u64 {
    let sign = 1u64 << (M + E);
    let unit = 1u64 << M;
    let quiet = unit >> 1;
    let infinity = ((1u64 << E) - 1) << M;
    let bias = (1i32 << (E - 1)) - 1;
    let mode = (*status >> 13) & 3;
    let nan = |v: u64| v & (sign - 1) > infinity;
    if let Some(payload) = args.into_iter().find(|&v| nan(v)) {
        if args.into_iter().any(|v| nan(v) && v & quiet == 0) {
            *status |= INVALID;
        }
        return payload | quiet;
    }

    let [x, y, z] = args;
    let prod_sign = (x ^ y ^ if negate { sign } else { 0 }) & sign;
    let add_sign = (z ^ if subtract { sign } else { 0 }) & sign;
    let [x, y, z] = args.map(|v| {
        let mag = v & (sign - 1);
        if mag < unit && *status & 64 != 0 {
            0
        } else {
            mag
        }
    });
    let infinite_product = x == infinity || y == infinity;
    if infinite_product && (x == 0 || y == 0 || (z == infinity && prod_sign != add_sign)) {
        *status |= INVALID;
        return sign | infinity | quiet;
    }
    if [x, y, z].into_iter().any(|v| v != 0 && v < unit) {
        *status |= DENORMAL;
    }
    if infinite_product {
        return prod_sign | infinity;
    }
    if z == infinity {
        return add_sign | infinity;
    }

    // Decode each finite magnitude as an integer times a power of two.
    let unpack = |v: u64| {
        let e = (v >> M) as i32;
        let sig = (v & (unit - 1)) | if e == 0 { 0 } else { unit };
        (u128::from(sig), e.max(1) - bias - M as i32)
    };
    let (a, ea) = unpack(x);
    let (b, eb) = unpack(y);
    let (c, ec) = unpack(z);
    let product = a * b;
    let ep = ea + eb;
    let high = |v: u128, e: i32| {
        if v == 0 {
            i32::MIN
        } else {
            e + 127 - v.leading_zeros() as i32
        }
    };
    let common = high(product, ep).max(high(c, ec));
    let p = align(product, ep, common);
    let q = align(c, ec, common);
    let (sum, polarity) = if prod_sign == add_sign {
        (p + q, prod_sign)
    } else if p == q {
        // Exact cancellation has a negative sign only for round-down.
        return if mode == 1 { sign } else { 0 };
    } else if p > q {
        (p - q, prod_sign)
    } else {
        (q - p, add_sign)
    };
    if sum == 0 {
        return polarity;
    }

    // Round only once, extending the discarded portion for subnormals.
    let exponent = high(sum, common - 125);
    let min_exp = 1 - bias;
    let away = (mode == 1 && polarity != 0) || (mode == 2 && polarity == 0);
    let overflow = |status: &mut u32| {
        *status |= OVERFLOW | INEXACT;
        polarity
            | if mode == 0 || away {
                infinity
            } else {
                infinity - 1
            }
    };
    if exponent > bias {
        return overflow(status);
    }
    let normalized = align(sum, common - 125, exponent);
    // At 127 the whole term is below half a unit, but still contributes
    // to directed rounding and the inexact flag.
    let shift = (125 - M + (min_exp - exponent).max(0) as u32).min(127);
    let round = |bits: u32| {
        let kept = (normalized >> bits) as u64;
        let rem = normalized & ((1u128 << bits) - 1);
        let half = 1u128 << (bits - 1);
        let nearest = rem > half || (rem == half && kept & 1 != 0);
        let up = (away && rem != 0) || (mode == 0 && nearest);
        (kept + u64::from(up), rem != 0)
    };
    // x86 tests tininess after rounding to the destination precision with
    // an unbounded exponent. A value just below the normal range can carry
    // into it here, before the final subnormal shift.
    let tiny = exponent < min_exp && (exponent < min_exp - 1 || round(125 - M).0 < 2 * unit);
    let (rounded, inexact) = round(shift);
    let magnitude = (((exponent - min_exp).max(0) as u64) << M) + rounded;
    if inexact {
        *status |= INEXACT;
        if magnitude >= infinity {
            return overflow(status);
        }
        if tiny {
            *status |= UNDERFLOW;
        }
    }
    if tiny && *status & (1 << 15) != 0 {
        *status |= UNDERFLOW | INEXACT;
        return polarity;
    }
    polarity | magnitude
}

// Call the same arithmetic as the exception handler from a translated
// instruction. Here the live thread owns MXCSR instead of a saved CONTEXT.
pub(super) fn translated<const M: u32, const E: u32>(
    args: [u64; 3],
    negate: bool,
    subtract: bool,
) -> u64 {
    let mut status = 0u32;
    // SAFETY: MXCSR is present on x86-64. Only the sticky flags change.
    unsafe {
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut status, options(nostack, preserves_flags))
    };
    let result = multiply_add::<M, E>(args, negate, subtract, &mut status);
    // SAFETY: the control bits came from this thread.
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &status, options(nostack, preserves_flags)) };
    result
}

pub(super) fn fused(ins: &Instruction, mut dst: V, b: V, c: V, status: &mut u32) -> Option<V> {
    let op = ins.mnemonic();
    form(op, 0)?;
    let size = ins.memory_size().element_size();
    if !matches!(size, 4 | 8) {
        return None;
    }
    let n = ins.memory_size().size() / size;
    if !(1..=32 / size).contains(&n) {
        return None;
    }
    for i in 0..n {
        let (order, neg, sub) = form(op, i).expect("checked FMA form");
        let inputs = |d: u64, b: u64, c: u64| match order {
            132 => [d, c, b],
            213 => [b, d, c],
            _ => [b, c, d],
        };
        if size == 4 {
            let args = inputs(dst.d(i).into(), b.d(i).into(), c.d(i).into());
            dst.put_d(i, multiply_add::<23, 8>(args, neg, sub, status) as u32);
        } else {
            let args = inputs(dst.q(i), b.q(i), c.q(i));
            dst.put_q(i, multiply_add::<52, 11>(args, neg, sub, status));
        }
    }
    Some(dst)
}

#[test]
fn software_fma_quiets_signaling_nan_and_retains_negative_underflow() {
    let mut status = 0x1f80;
    let nan = multiply_add::<23, 8>(
        [0x4256_312e, 0xbfae_1837, 0x7f81_11ab],
        false,
        false,
        &mut status,
    );
    assert_eq!((nan, status), (0x7fc1_11ab, 0x1f80 | INVALID));
    let zero = multiply_add::<23, 8>([1, 0xbf00_0000, 0], false, false, &mut status);
    assert_eq!(zero, 0x8000_0000);
    assert_eq!(status, 0x1f80 | INVALID | DENORMAL | UNDERFLOW | INEXACT);
}

// Run the one instruction directly, with traps masked. All paths restore
// the host control word before leaving the asm block.
#[cfg(test)]
#[test]
fn fused_results_and_flags_match_native_with_masked_traps() {
    if !std::is_x86_feature_detected!("fma") {
        return;
    }
    macro_rules! compare {
        ($op:literal, $prefix:expr, $float:ty, $bits:ty, $put:ident, $get:ident, $inputs:expr) => {{
            let ins = Decoder::new(64, &[0xc4, 0xe2, $prefix, 0xb9, 0xc2], DecoderOptions::NONE)
                .decode();
            for [x, y, z] in $inputs {
                for flags in 0..16 {
                    let control = 0x1f80 | ((flags & 3) << 13) | ((flags & 4) << 4) | ((flags & 8) << 12);
                    let mut saved = 0u32;
                    let mut native = 0u32;
                    let mut result = <$float>::from_bits(z);
                    // SAFETY: hardware FMA was checked above, and all four
                    // bytes of each MXCSR operand are valid for this block.
                    unsafe {
                        std::arch::asm!(
                            "stmxcsr [{saved}]",
                            "ldmxcsr [{control}]",
                            $op,
                            "stmxcsr [{native}]",
                            "ldmxcsr [{saved}]",
                            saved = in(reg) &mut saved,
                            control = in(reg) &control,
                            native = in(reg) &mut native,
                            inout("xmm0") result,
                            in("xmm1") <$float>::from_bits(x),
                            in("xmm2") <$float>::from_bits(y),
                            options(nostack)
                        );
                    }
                    let mut status = control;
                    let lane = |v: $bits| {
                        let mut value = V::default();
                        value.$put(0, v);
                        value
                    };
                    let actual = fused(&ins, lane(z), lane(x), lane(y), &mut status).unwrap();
                    assert_eq!((actual.$get(0), status), (result.to_bits(), native),
                        "{}: {x:x} * {y:x} + {z:x}, control {control:x}", $op);
                }
            }
        }};
    }
    let mut seed = 0x87bf_34b1_f2b0_8d6fu64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        seed
    };
    // Tiny products, cancellation, infinities, competing NaNs and overflow.
    let single = [
        [1u32, 0xbf00_0000, 0],
        [0x4256_312e, 0xbfae_1837, 0x7f81_11ab],
        [0x3f80_0001, 0x3f7f_fffe, 0xbf80_0000],
        [0x3f80_0000, 0xbf80_0000, 0x3f80_0000],
        [0x7f80_0000, 0, 0],
        [0x8000_0000, 0x3f80_0000, 0x8000_0000],
        [0x0080_0000, 0x3f7f_ffff, 0],
        [0x0080_0000, 0x3f7f_fffe, 0],
        [0x8080_0000, 0x3300_0000, 0x0080_0000],
        [0x8080_0000, 0x3280_0000, 0x0080_0000],
        [0x7f80_0000, 1, 0xff80_0000],
        [1, 0, 0x7f80_0000],
        [0x7fc0_0001, 0x7f80_0002, 0xffc0_0003],
        [0x7f80_0001, 0x7fc0_0002, 0xff80_0003],
        [0x7f80_0000, 0, 0x7fc0_0001],
        [0x7f7f_ffff, 0x3f80_0000, 1],
        [0x3f00_0000, 0x3380_0000, 0x3f80_0000],
    ];
    compare!(
        "vfmadd231ss xmm0, xmm1, xmm2",
        0x71,
        f32,
        u32,
        put_d,
        d,
        single
            .into_iter()
            .chain((0..1024).map(|_| std::array::from_fn(|_| next() as u32)))
    );
    let double = [
        [1u64, 0xbfe0_0000_0000_0000, 0],
        [0x7ff0_0000_0000_0123, 0, 0],
        [0xfff8_0000_0000_0123, 0x7ff0_0000_0000_0124, 0],
        [0x0010_0000_0000_0000, 0x3fef_ffff_ffff_ffff, 0],
        [
            0x3ff0_0000_0000_0001,
            0x3fef_ffff_ffff_fffe,
            0xbff0_0000_0000_0000,
        ],
    ];
    compare!(
        "vfmadd231sd xmm0, xmm1, xmm2",
        0xf1,
        f64,
        u64,
        put_q,
        q,
        double
            .into_iter()
            .chain((0..1024).map(|_| std::array::from_fn(|_| next())))
    );
}
