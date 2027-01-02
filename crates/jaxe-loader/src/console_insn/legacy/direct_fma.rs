//! AVX1 single-precision FMA for the common finite case. One small routine
//! per operand/sign/width tuple. The input registers survive until all
//! lanes have passed the same rounding checks as wide::lane.
use iced_x86::{
    Code::*,
    Encoder, Instruction as Ins, MemoryOperand as Mem,
    Register::{self, *},
};

pub(super) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        super::wide::enabled()
            && !std::env::var("JAXE_LEGACY_DIRECT_FMA").is_ok_and(|s| s.trim() == "0")
    })
}

// Bit masks live in read-only storage for the lifetime of the generated
// calls. The low 29 bits must be compared as bits, even under DAZ. Set
// the exponent to 1023 before the comparison to avoid denormal operands.
#[repr(C, align(32))]
struct Masks {
    abs: [u64; 4],
    normal: [u64; 4],
    low: [u64; 4],
    bias: [u64; 4],
    halfway: [u64; 4],
    even: [u32; 4],
    odd: [u32; 4],
    both: [u32; 4],
    exponent: [u32; 4],
}
const SIGN: u32 = 1 << 31;
static MASKS: Masks = Masks {
    abs: [u64::MAX >> 1; 4],
    normal: [897 << 52; 4],
    low: [(1 << 29) - 1; 4],
    bias: [1023 << 52; 4],
    halfway: [(1023 << 52) | (1 << 28); 4],
    even: [SIGN, 0, SIGN, 0],
    odd: [0, SIGN, 0, SIGN],
    both: [SIGN; 4],
    exponent: [0x7f80_0000; 4],
};

fn xmm(n: usize) -> Register {
    Register::try_from(XMM0 as usize + n).unwrap()
}
fn ymm(n: usize) -> Register {
    Register::try_from(YMM0 as usize + n).unwrap()
}
fn stack(n: usize) -> Mem {
    Mem::with_base_displ(RSP, (32 * n) as i64)
}
fn mask(at: usize) -> Mem {
    Mem::with_base_displ(RCX, at as i64)
}

struct Writer(Encoder);
impl Writer {
    fn emit(&mut self, i: Ins) -> Option<()> {
        self.0.encode(&i, 0).ok()?;
        Some(())
    }
    fn flush(&mut self, bytes: &mut Vec<u8>) {
        bytes.extend(self.0.take_buffer());
    }
    fn slow_if_nonzero(&mut self, out: &mut Vec<u8>, exits: &mut Vec<usize>) {
        self.flush(out);
        // Writing ECX clears the upper half. JRCXZ skips the slow jump
        // for an empty mask and leaves integer flags intact.
        out.extend([0xe3, 5, 0xe9]);
        exits.push(out.len());
        out.extend([0; 4]);
    }
    fn restore(&mut self, saved: &[usize]) -> Option<()> {
        for (i, &n) in saved.iter().enumerate() {
            self.emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, ymm(n), stack(i)).ok()?)?;
        }
        self.emit(Ins::with2(Lea_r64_m, RSP, stack(saved.len())).ok()?)?;
        self.emit(Ins::with1(Pop_r64, RCX).ok()?)
    }
}

// Emit into a private buffer. On any failure discard it and use the
// existing full-state bridge. The caller appends that bridge entry at
// the end, immediately following the exceptional restore.
pub(super) fn compile(op: u32) -> Option<Vec<u8>> {
    use std::mem::offset_of;
    let field = |n: u32| ((op >> n) & 15) as usize;
    let [d, x, y, z, lanes] = [0, 4, 8, 12, 16].map(field);
    if !matches!(lanes, 1 | 4 | 8) {
        return Option::None;
    }
    let scalar = lanes == 1;
    let mut scratch = [0; 4];
    let mut unused = (0..16).filter(|n| ![d, x, y, z].contains(n));
    for n in &mut scratch {
        *n = unused.next()?;
    }
    let [s, t, u, low] = scratch;
    let saved = &scratch[..if lanes == 8 { 4 } else { 3 }];
    let mut w = Writer(Encoder::new(64));
    let mut out = Vec::with_capacity(320);
    let mut exits = Vec::with_capacity(4);
    // PUSH/LEA, vector instructions, JRCXZ, POP and RET leave integer
    // flags intact. No ABI call or guest memory access on the hot path.
    w.emit(Ins::with1(Push_r64, RCX).ok()?)?;
    w.emit(
        Ins::with2(
            Lea_r64_m,
            RSP,
            Mem::with_base_displ(RSP, -32 * (saved.len() as i64)),
        )
        .ok()?,
    )?;
    for (i, &n) in saved.iter().enumerate() {
        w.emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(i), ymm(n)).ok()?)?;
    }
    let add_mask = match (op >> 21) & 3 {
        1 => Some(offset_of!(Masks, even)),
        2 => Some(offset_of!(Masks, odd)),
        3 => Some(offset_of!(Masks, both)),
        _ => Option::None,
    };
    for high in [false, true] {
        if high && lanes != 8 {
            break;
        }
        w.emit(Ins::with2(Mov_r64_imm64, RCX, std::ptr::addr_of!(MASKS) as u64).ok()?)?;
        // A quiet NaN can suppress invalid from 0 * infinity or a
        // denormal flag from another operand. Classify as integers
        // before any conversion or multiply can set those sticky bits.
        // The largest masked exponent is all ones if any input is special.
        let exp = mask(offset_of!(Masks, exponent));
        for (tmp, input) in [(s, x), (t, y), (u, z)] {
            let source = if high {
                w.emit(
                    Ins::with3(
                        VEX_Vextractf128_xmmm128_ymm_imm8,
                        xmm(tmp),
                        ymm(input),
                        1u32,
                    )
                    .ok()?,
                )?;
                xmm(tmp)
            } else {
                xmm(input)
            };
            w.emit(Ins::with3(VEX_Vpand_xmm_xmm_xmmm128, xmm(tmp), source, exp).ok()?)?;
        }
        for tmp in [t, u] {
            w.emit(Ins::with3(VEX_Vpmaxud_xmm_xmm_xmmm128, xmm(s), xmm(s), xmm(tmp)).ok()?)?;
        }
        w.emit(Ins::with3(VEX_Vpcmpeqd_xmm_xmm_xmmm128, xmm(s), xmm(s), exp).ok()?)?;
        let bits = if scalar {
            VEX_Vmovd_rm32_xmm
        } else {
            VEX_Vmovmskps_r32_xmm
        };
        w.emit(Ins::with2(bits, ECX, xmm(s)).ok()?)?;
        w.slow_if_nonzero(&mut out, &mut exits);
        w.emit(Ins::with2(Mov_r64_imm64, RCX, std::ptr::addr_of!(MASKS) as u64).ok()?)?;
        for (tmp, input, flip) in [
            (
                s,
                x,
                (op & (1 << 20) != 0).then_some(offset_of!(Masks, both)),
            ),
            (t, y, Option::None),
            (u, z, add_mask),
        ] {
            let mut source = xmm(input);
            if high {
                w.emit(
                    Ins::with3(
                        VEX_Vextractf128_xmmm128_ymm_imm8,
                        xmm(tmp),
                        ymm(input),
                        1u32,
                    )
                    .ok()?,
                )?;
                source = xmm(tmp);
            }
            if let Some(at) = flip {
                w.emit(Ins::with3(VEX_Vxorps_xmm_xmm_xmmm128, xmm(tmp), source, mask(at)).ok()?)?;
                source = xmm(tmp);
            }
            if scalar {
                w.emit(Ins::with3(VEX_Vcvtss2sd_xmm_xmm_xmmm32, xmm(tmp), source, source).ok()?)?;
            } else {
                w.emit(Ins::with2(VEX_Vcvtps2pd_ymm_xmmm128, ymm(tmp), source).ok()?)?;
            }
        }
        let (sum, a, b) = if scalar {
            w.emit(Ins::with3(VEX_Vmulsd_xmm_xmm_xmmm64, xmm(s), xmm(s), xmm(t)).ok()?)?;
            w.emit(Ins::with3(VEX_Vaddsd_xmm_xmm_xmmm64, xmm(s), xmm(s), xmm(u)).ok()?)?;
            (xmm(s), xmm(t), xmm(u))
        } else {
            w.emit(Ins::with3(VEX_Vmulpd_ymm_ymm_ymmm256, ymm(s), ymm(s), ymm(t)).ok()?)?;
            w.emit(Ins::with3(VEX_Vaddpd_ymm_ymm_ymmm256, ymm(s), ymm(s), ymm(u)).ok()?)?;
            (ymm(s), ymm(t), ymm(u))
        };
        let and = if scalar {
            VEX_Vandpd_xmm_xmm_xmmm128
        } else {
            VEX_Vandpd_ymm_ymm_ymmm256
        };
        let or = if scalar {
            VEX_Vorpd_xmm_xmm_xmmm128
        } else {
            VEX_Vorpd_ymm_ymm_ymmm256
        };
        let xor = if scalar {
            VEX_Vxorpd_xmm_xmm_xmmm128
        } else {
            VEX_Vxorpd_ymm_ymm_ymmm256
        };
        let cmp = if scalar {
            VEX_Vcmpsd_xmm_xmm_xmmm64_imm8
        } else {
            VEX_Vcmppd_ymm_ymm_ymmm256_imm8
        };
        // Nonzero tiny sums and unordered results go to the precise
        // helper. Both comparisons are quiet. Preserve exact ±0.
        w.emit(Ins::with3(and, a, sum, mask(offset_of!(Masks, abs))).ok()?)?;
        w.emit(Ins::with3(xor, b, b, b).ok()?)?;
        w.emit(Ins::with4(cmp, b, a, b, 4u32).ok()?)?; // NEQ_UQ
        w.emit(Ins::with4(cmp, a, a, mask(offset_of!(Masks, normal)), 25u32).ok()?)?; // NGE_UQ
        w.emit(Ins::with3(and, b, b, a).ok()?)?;
        w.emit(Ins::with3(and, a, sum, mask(offset_of!(Masks, low))).ok()?)?;
        w.emit(Ins::with3(or, a, a, mask(offset_of!(Masks, bias))).ok()?)?;
        w.emit(Ins::with4(cmp, a, a, mask(offset_of!(Masks, halfway)), 0u32).ok()?)?;
        w.emit(Ins::with3(or, b, b, a).ok()?)?;
        let bits = if scalar {
            VEX_Vmovd_rm32_xmm
        } else {
            VEX_Vmovmskpd_r32_ymm
        };
        w.emit(Ins::with2(bits, ECX, b).ok()?)?;
        w.slow_if_nonzero(&mut out, &mut exits);
        if scalar {
            w.emit(Ins::with3(VEX_Vcvtsd2ss_xmm_xmm_xmmm64, xmm(d), xmm(d), sum).ok()?)?;
        } else {
            let part = if lanes == 4 {
                d
            } else if high {
                s
            } else {
                low
            };
            w.emit(Ins::with2(VEX_Vcvtpd2ps_xmm_ymmm256, xmm(part), sum).ok()?)?;
            if high {
                w.emit(
                    Ins::with4(
                        VEX_Vinsertf128_ymm_ymm_xmmm128_imm8,
                        ymm(d),
                        ymm(low),
                        xmm(part),
                        1u32,
                    )
                    .ok()?,
                )?;
            }
        }
    }
    w.restore(saved)?;
    w.emit(Ins::with(Retnq))?;
    w.flush(&mut out);
    for fixup in exits {
        let disp = i32::try_from(out.len().checked_sub(fixup + 4)?).ok()?;
        out[fixup..fixup + 4].copy_from_slice(&disp.to_le_bytes());
    }
    w.restore(saved)?;
    w.flush(&mut out);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_x86::{CpuidFeature, Decoder, DecoderOptions, Mnemonic};

    #[test]
    fn direct_forms_use_avx1_preserve_flags_and_reach_the_restore_code() {
        for lanes in [1, 4, 8] {
            for signs in 0..8 {
                for (d, x, y, z) in [(0, 0, 0, 0), (15, 15, 12, 8), (10, 9, 10, 8), (2, 0, 1, 2)] {
                    let bytes = compile(
                        d | (x << 4) | (y << 8) | (z << 12) | (lanes << 16) | (signs << 20),
                    )
                    .unwrap();
                    let ops: Vec<_> = Decoder::new(64, &bytes, DecoderOptions::NONE)
                        .into_iter()
                        .collect();
                    let mut saved = 0;
                    let mut slow = 0;
                    let mut returns = 0;
                    for op in &ops {
                        assert!(!op.is_invalid());
                        assert_eq!(op.rflags_modified(), 0);
                        if op.encoding() == iced_x86::EncodingKind::VEX {
                            assert_eq!(op.cpuid_features(), [CpuidFeature::AVX]);
                        } else {
                            assert!(matches!(
                                op.mnemonic(),
                                Mnemonic::Push
                                    | Mnemonic::Pop
                                    | Mnemonic::Mov
                                    | Mnemonic::Jmp
                                    | Mnemonic::Jrcxz
                                    | Mnemonic::Lea
                                    | Mnemonic::Ret
                            ));
                        }
                        if op.mnemonic() == Mnemonic::Vmovups
                            && op.op0_kind() == iced_x86::OpKind::Memory
                        {
                            saved += 1;
                        }
                        if op.is_jmp_near() {
                            let target = ops
                                .iter()
                                .find(|i| i.ip() == op.near_branch_target())
                                .unwrap();
                            assert_eq!(target.mnemonic(), Mnemonic::Vmovups);
                            assert_eq!(target.op1_kind(), iced_x86::OpKind::Memory);
                            slow += 1;
                        }
                        if op.mnemonic() == Mnemonic::Ret {
                            returns += 1;
                        }
                    }
                    assert_eq!(saved, if lanes == 8 { 4 } else { 3 });
                    assert_eq!(slow, if lanes == 8 { 4 } else { 2 });
                    assert_eq!(returns, 1);
                    assert_eq!(ops.last().unwrap().mnemonic(), Mnemonic::Pop);
                }
            }
        }
    }
}
