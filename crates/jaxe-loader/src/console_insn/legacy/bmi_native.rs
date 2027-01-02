//! Avoid repeated Windows exceptions in the sampled startup routine.
//! Translate only whole, register-only instructions in the known image.
//! Never change the cached file or the fault handler's fallback policy.
use super::{CHOSEN, bmi, read_checked};
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, OpKind, Register};

/// # Safety
/// The loader owns this fresh mapping of the prepared image. No thread
/// can enter the title until installation has finished.
pub(crate) unsafe fn install(base: usize, p: &crate::PreparedImage, bytes: &[u8]) {
    let Some(&Some(m)) = CHOSEN.get() else { return };
    if p.info.is_dll() || !(m.bmi.bmi1 || m.bmi.bmi2) {
        return;
    }
    let Some(range) = crate::hooks::startup_bmi(&p.original_hash) else {
        return;
    };
    if std::env::var("JAXE_LEGACY_BMI_NATIVE").is_ok_and(|s| s.trim() == "0") {
        tracing::info!("legacy startup BMI translation disabled");
        return;
    }
    let Some(offset) = p.info.rva_to_file_offset(range.start) else {
        return;
    };
    let Some(code) = bytes.get(offset as usize..offset as usize + range.len()) else {
        return;
    };
    // Require the same bounds in the mapped image's function table.
    let start = base + range.start as usize;
    let end = base + range.end as usize;
    if range.end > p.info.size_of_image
        || super::super::function_in_image(start as u64) != Some((start as u64, end as u64))
    {
        return;
    }
    // SAFETY: verified function boundaries, no branches into instructions,
    // a fixed stack frame and no live storage below RSP at these sites.
    let [rorx, andn] = unsafe { translate(start, code, m.bmi) };
    tracing::info!(rorx, andn, "legacy startup BMI instructions translated");
}

/// # Safety
/// The unstarted function at address must be safe for internal leaf
/// calls. Its instructions have no overlapping entry points.
pub(super) unsafe fn translate(address: usize, code: &[u8], missing: bmi::Missing) -> [usize; 2] {
    let mut live = vec![0; code.len()];
    let mut counts = [0; 2];
    if read_checked(address as u64, &mut live).is_none() || live != code || !valid_stream(code) {
        return counts;
    }
    let mut decoder = Decoder::new(64, code, DecoderOptions::NONE);
    while decoder.can_decode() {
        let start = decoder.position();
        let ins = decoder.decode();
        let Some(stub) = replacement(&ins, missing) else {
            continue;
        };
        let old = &code[start..decoder.position()];
        // SAFETY: one whole instruction. The helper also compares its
        // bytes and leaves it for normal emulation on any install error.
        if unsafe { crate::call_stub(address + start, old, &stub) }.is_ok() {
            counts[usize::from(ins.mnemonic() == iced_x86::Mnemonic::Andn)] += 1;
        }
    }
    counts
}

pub(super) fn valid_stream(code: &[u8]) -> bool {
    // Reject malformed or overlapping instruction streams before any write.
    let mut boundaries = vec![false; code.len()];
    let mut targets = Vec::new();
    for ins in Decoder::new(64, code, DecoderOptions::NONE) {
        if ins.is_invalid() {
            return false;
        }
        boundaries[ins.ip() as usize] = true;
        if ins.op0_kind() == OpKind::NearBranch64 {
            targets.push(ins.near_branch_target() as usize);
        }
    }
    targets
        .into_iter()
        .all(|i| boundaries.get(i) != Some(&false))
}

fn register(ins: &Instruction, i: u32) -> Option<u8> {
    let r = ins.op_register(i);
    (ins.op_kind(i) == OpKind::Register && r.is_gpr32() && r != Register::ESP)
        .then(|| r.number() as u8)
}

// All emitted operations use 32-bit operands, including the MOV when the
// operands alias. This clears the upper half even for a rotate by zero.
fn emit(out: &mut Vec<u8>, opcode: u8, reg: u8, rm: u8) {
    let rex = 0x40 | ((reg >> 3) << 2) | (rm >> 3);
    if rex != 0x40 {
        out.push(rex);
    }
    out.extend([opcode, 0xc0 | ((reg & 7) << 3) | (rm & 7)]);
}

fn replacement(ins: &Instruction, missing: bmi::Missing) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match ins.code() {
        Code::VEX_Rorx_r32_rm32_imm8 if missing.bmi2 && ins.len() == 6 => {
            let dst = register(ins, 0)?;
            let src = register(ins, 1)?;
            // ROR modifies CF and OF. RORX leaves all flags unchanged.
            out.push(0x9c); // pushfq
            emit(&mut out, 0x89, src, dst); // mov dst, src
            emit(&mut out, 0xc1, 1, dst); // ror dst, imm8
            out.push(ins.immediate8());
            out.push(0x9d); // popfq
        }
        Code::VEX_Andn_r32_r32_rm32 if missing.bmi1 && ins.len() == 5 => {
            let dst = register(ins, 0)?;
            let a = register(ins, 1)?;
            let b = register(ins, 2)?;
            if dst == b {
                return None; // MOV would destroy the second input.
            }
            emit(&mut out, 0x89, a, dst); // mov dst, a
            emit(&mut out, 0xf7, 2, dst); // not dst
            emit(&mut out, 0x21, b, dst); // and dst, b sets all defined ANDN flags
        }
        _ => return None,
    }
    out.push(0xc3); // ret
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_insn::legacy::tests::ALL;

    #[test]
    fn reject_truncated_instructions_and_jumps_inside_an_instruction() {
        assert!(valid_stream(&[0xeb, 2, 0x89, 0xc1, 0xc3]));
        assert!(!valid_stream(&[0xeb, 1, 0x89, 0xc1, 0xc3]));
        assert!(!valid_stream(&[0x89, 0xc1, 0xc4]));
    }

    #[test]
    fn emitted_operands_round_trip_across_low_and_extended_registers() {
        use iced_x86::Mnemonic;
        let regs = || Register::values().filter(|r| r.is_gpr32() && *r != Register::ESP);
        for dst in regs() {
            for src in regs() {
                let mut code = Vec::new();
                let (d, s) = (dst.number() as u8, src.number() as u8);
                emit(&mut code, 0x89, s, d);
                emit(&mut code, 0xc1, 1, d);
                code.push(17);
                emit(&mut code, 0xf7, 2, d);
                emit(&mut code, 0x21, s, d);
                let mut decoder = Decoder::new(64, &code, DecoderOptions::NONE);
                for m in [Mnemonic::Mov, Mnemonic::Ror, Mnemonic::Not, Mnemonic::And] {
                    let ins = decoder.decode();
                    assert_eq!(ins.mnemonic(), m);
                    assert_eq!(ins.op0_register(), dst);
                    if matches!(m, Mnemonic::Mov | Mnemonic::And) {
                        assert_eq!(ins.op1_register(), src);
                    } else if m == Mnemonic::Ror {
                        assert_eq!(ins.immediate8(), 17);
                    }
                }
                assert!(!decoder.can_decode());
            }
        }
    }

    #[test]
    fn register_stubs_require_missing_feature_and_safe_operands() {
        let decode = |bytes: &[u8]| Decoder::new(64, bytes, DecoderOptions::NONE).decode();
        let rorx = decode(&[0xc4, 0xe3, 0x7b, 0xf0, 0xc1, 7]);
        let andn = decode(&[0xc4, 0xe2, 0x70, 0xf2, 0xc2]);
        for (mut ins, operand, feature) in [(rorx, 1, true), (andn, 2, false)] {
            let other = bmi::Missing {
                bmi1: feature,
                bmi2: !feature,
            };
            assert!(replacement(&ins, ALL.bmi).is_some());
            assert!(replacement(&ins, other).is_none());
            ins.set_op_kind(operand, OpKind::Memory);
            assert!(replacement(&ins, ALL.bmi).is_none());
            ins.set_op_kind(operand, OpKind::Register);
            ins.set_op_register(operand, Register::ESP);
            assert!(replacement(&ins, ALL.bmi).is_none());
        }
        let mut alias = andn;
        alias.set_op2_register(alias.op0_register());
        assert!(replacement(&alias, ALL.bmi).is_none());
        let mut stack = rorx;
        stack.set_op0_register(Register::ESP);
        assert!(replacement(&stack, ALL.bmi).is_none());
        let wide = decode(&[0xc4, 0xe3, 0xfb, 0xf0, 0xc1, 7]);
        assert_eq!(wide.code(), Code::VEX_Rorx_r64_rm64_imm8);
        assert!(replacement(&wide, ALL.bmi).is_none());
    }
}
