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
        if magnitude < 1024 {
            *status |= UNDERFLOW
        }
    }
    if magnitude >= 0x7c00 {
        *status |= OVERFLOW | INEXACT;
        return sign | if mode == 0 || away { 0x7c00 } else { 0x7bff };
    }
    sign | magnitude as u16
}

fn form(op: Mnemonic, lane: usize) -> Option<(u32, bool, bool)> {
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
    let mut saved = 0u32;
    let mut after = 0u32;
    let control = (*status & 0xffc0) | 0x1f80;
    // SAFETY: save the handler's MXCSR. Mask traps while calculating so
    // exceptions can be tested against the guest masks before commit.
    unsafe {
        std::arch::asm!("stmxcsr [{}]","ldmxcsr [{}]",in(reg)&mut saved,in(reg)&control,options(nostack))
    };
    for i in 0..n {
        let (order, neg, sub) = form(op, i).expect("checked FMA form");
        macro_rules! evaluate {
            ($float:ty,$get:ident,$put:ident) => {{
                let d = <$float>::from_bits(dst.$get(i));
                let b = <$float>::from_bits(b.$get(i));
                let c = <$float>::from_bits(c.$get(i));
                let (x, y, z) = match order {
                    132 => (d, c, b),
                    213 => (b, d, c),
                    _ => (b, c, d),
                };
                let x = if neg { -x } else { x };
                let z = if sub { -z } else { z };
                dst.$put(i, x.mul_add(y, z).to_bits());
            }};
        }
        if size == 4 {
            evaluate!(f32, d, put_d)
        } else {
            evaluate!(f64, q, put_q)
        }
    }
    // SAFETY: restore exactly the original control word.
    unsafe {
        std::arch::asm!("stmxcsr [{}]","ldmxcsr [{}]",in(reg)&mut after,in(reg)&saved,options(nostack))
    };
    *status |= after & 63;
    Some(dst)
}
