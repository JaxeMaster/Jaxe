//! F16C on registers and captured memory operands through the same full-state bridge as FMA. The
//! descriptor is built at load time. Half conversions use integer math
//! so neither FTZ nor the host compiler can introduce double rounding.
use super::fp;
use iced_x86::{Code::*, Instruction, OpKind};

pub(super) const TAG: u32 = 1 << 24;
const NARROW: u32 = 1 << 8;
const WIDE: u32 = 1 << 9;

pub(super) fn describe(i: &Instruction) -> Option<u32> {
    if !(0..2).all(|n| i.op_kind(n) == OpKind::Register && i.op_register(n).number() < 16) {
        return None;
    }
    let kind = match i.code() {
        VEX_Vcvtph2ps_xmm_xmmm64 => 0,
        VEX_Vcvtph2ps_ymm_xmmm128 => WIDE,
        VEX_Vcvtps2ph_xmmm64_xmm_imm8 => NARROW,
        VEX_Vcvtps2ph_xmmm128_ymm_imm8 => NARROW | WIDE,
        _ => return None,
    };
    let rounding = if kind & NARROW != 0 {
        u32::from(i.immediate8() & 7)
    } else {
        0
    };
    Some(
        TAG | kind
            | i.op0_register().number() as u32
            | (i.op1_register().number() as u32) << 4
            | rounding << 10,
    )
}

pub(super) fn convert(regs: &mut [[u32; 8]; 16], op: u32) {
    let source = regs[((op >> 4) & 15) as usize];
    let mut result = [0u32; 8];
    let n = if op & WIDE == 0 { 4 } else { 8 };
    let mut saved = 0u32;
    // SAFETY: the AVX bridge is live on this thread. MXCSR is four bytes.
    unsafe { std::arch::asm!("stmxcsr [{}]",in(reg)&mut saved,options(nostack,preserves_flags)) };
    let mut state = saved & !63;
    if op & NARROW != 0 {
        let mode = if op & (4 << 10) != 0 {
            (saved >> 13) & 3
        } else {
            (op >> 10) & 3
        };
        for j in 0..n {
            let half = fp::narrow(source[j], mode, &mut state);
            result[j / 2] |= u32::from(half) << (16 * (j & 1));
        }
    } else {
        for j in 0..n {
            let half = (source[j / 2] >> (16 * (j & 1))) as u16;
            result[j] = fp::expand(half, &mut state);
        }
    }
    let raised = state & 63;
    if raised != 0 {
        let unmasked = raised & !(saved >> 7);
        if unmasked != 0 {
            signal(unmasked);
        }
        let updated = saved | raised;
        // SAFETY: preserve control and all preexisting sticky bits. Only
        // low exception status bits from this operation are added.
        unsafe { std::arch::asm!("ldmxcsr [{}]",in(reg)&updated,options(nostack,preserves_flags)) };
    }
    regs[(op & 15) as usize] = result;
}

// Loading MXCSR alone never delivers an enabled exception. Use a scalar
// operation with the corresponding exception before committing any lane.
// Ordinary masked controls never take this cold path.
#[cold]
fn signal(unmasked: u32) {
    let (a, b) = match unmasked.trailing_zeros() {
        0 => (0x7f80_0001, 1.0), // invalid: signaling NaN
        1 => (1, 1.0),           // denormal input, DAZ clear
        3 => (f32::MAX.to_bits(), 2.0),
        4 => (f32::MIN_POSITIVE.to_bits(), f32::MIN_POSITIVE),
        _ => (0x3f80_0001, f32::from_bits(0x3f80_0001)), // inexact
    };
    // SAFETY: SSE is available on every x64 host. Use the calling
    // thread's exception masks, with no memory operands.
    unsafe {
        std::arch::asm!("mulss {a},{b}",a=inout(xmm_reg) f32::from_bits(a)=>_,b=in(xmm_reg)b,options(nostack,preserves_flags))
    };
}
