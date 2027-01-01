//! Register-only integer replacements. Operands are captured before either
//! scratch register changes, including when a source is also the destination.
use super::{Missing, OpKind};
use iced_x86::{
    Code::*,
    Instruction,
    Register::{self, ESP, RSP},
};

fn gpr(r: Register) -> Option<u8> {
    ((r.is_gpr32() || r.is_gpr64()) && !matches!(r, RSP | ESP)).then(|| r.number() as u8)
}

fn push(out: &mut Vec<u8>, n: u8) {
    if n >= 8 {
        out.push(0x41);
    }
    out.push(0x50 + (n & 7));
}

// All branches are forward and local to one small, bounded sequence.
fn branch(out: &mut Vec<u8>, opcode: u8) -> usize {
    out.extend([opcode, 0]);
    out.len()
}

fn bind(out: &mut [u8], at: usize) -> Option<()> {
    out[at - 1] = i8::try_from(out.len().checked_sub(at)?).ok()? as u8;
    Some(())
}

// MULX reads the implicit RDX and its explicit source before writing either
// result. Write through the saved slots for RAX/RDX, low first so the high
// half wins when both outputs name the same register.
fn mulx(ins: &Instruction) -> Option<Vec<u8>> {
    if ins.op2_kind() != OpKind::Register {
        return None;
    }
    let mut out = vec![0x9c, 0x50, 0x52];
    push(&mut out, gpr(ins.op2_register())?);
    out.push(0x58);
    if ins.op0_register().is_gpr64() {
        out.push(0x48);
    }
    out.extend([0xf7, 0xe2]);
    for (dst, src) in [
        (gpr(ins.op1_register())?, 0u8),
        (gpr(ins.op0_register())?, 2u8),
    ] {
        match dst {
            0 => out.extend([0x48, 0x89, 0x44 | (src << 3), 0x24, 8]),
            2 => out.extend([0x48, 0x89, 0x04 | (src << 3), 0x24]),
            _ => out.extend([0x48 | (dst >> 3), 0x89, 0xc0 | (src << 3) | (dst & 7)]),
        }
    }
    out.extend([0x5a, 0x58, 0x9d]);
    Some(out)
}

pub(super) fn lower(ins: &Instruction, missing: Missing) -> Option<Vec<u8>> {
    use iced_x86::Mnemonic::*;
    if ins.mnemonic() == Mulx && missing.bmi.bmi2 && super::functions::memory_ops() {
        return mulx(ins);
    }
    let enabled = match ins.code() {
        VEX_Shlx_r32_rm32_r32
        | VEX_Shlx_r64_rm64_r64
        | VEX_Shrx_r32_rm32_r32
        | VEX_Shrx_r64_rm64_r64
        | VEX_Sarx_r32_rm32_r32
        | VEX_Sarx_r64_rm64_r64
        | VEX_Bzhi_r32_rm32_r32
        | VEX_Bzhi_r64_rm64_r64
        | VEX_Rorx_r32_rm32_imm8
        | VEX_Rorx_r64_rm64_imm8 => missing.bmi.bmi2,
        VEX_Bextr_r32_rm32_r32
        | VEX_Bextr_r64_rm64_r64
        | VEX_Andn_r32_r32_rm32
        | VEX_Andn_r64_r64_rm64
        | VEX_Blsi_r32_rm32
        | VEX_Blsi_r64_rm64
        | VEX_Blsmsk_r32_rm32
        | VEX_Blsmsk_r64_rm64
        | VEX_Blsr_r32_rm32
        | VEX_Blsr_r64_rm64 => missing.bmi.bmi1,
        Lzcnt_r32_rm32 | Lzcnt_r64_rm64 => missing.lzcnt,
        Tzcnt_r32_rm32 | Tzcnt_r64_rm64 => missing.tzcnt,
        _ => false,
    };
    if !enabled || ins.op1_kind() != OpKind::Register {
        return None;
    }
    let dst = gpr(ins.op0_register())?;
    let src = gpr(ins.op1_register())?;
    let wide = ins.op0_register().is_gpr64();
    let bits = if wide { 64 } else { 32 };
    let op = ins.mnemonic();
    let preserve = matches!(op, Shlx | Shrx | Sarx | Rorx);
    let mut out = Vec::with_capacity(64);
    if preserve {
        out.push(0x9c);
    } // pushfq
    out.extend([0x50, 0x51, 0x52]); // save rax, rcx, rdx
    push(&mut out, src);
    if ins.op_count() == 3 && op != Rorx {
        if ins.op2_kind() != OpKind::Register {
            return None;
        }
        push(&mut out, gpr(ins.op2_register())?);
        out.push(0x59); // pop rcx
    }
    out.push(0x58); // pop rax
    if !wide {
        out.extend([0x89, 0xc0]);
    } // mov eax,eax even for a zero shift
    let emit = |out: &mut Vec<u8>, bytes: &[u8]| {
        if wide {
            out.push(0x48);
        }
        out.extend_from_slice(bytes);
    };
    match op {
        Shlx => emit(&mut out, &[0xd3, 0xe0]), // shl a,cl
        Shrx => emit(&mut out, &[0xd3, 0xe8]),
        Sarx => emit(&mut out, &[0xd3, 0xf8]),
        Rorx => emit(&mut out, &[0xc1, 0xc8, ins.immediate8()]),
        Andn => {
            emit(&mut out, &[0xf7, 0xd0]); // not a
            emit(&mut out, &[0x21, 0xc8]); // and a,c
        }
        Blsi | Blsr | Blsmsk => {
            emit(&mut out, &[0x89, 0xc2]); // preserve original in d
            if op == Blsi {
                emit(&mut out, &[0xf7, 0xd8]); // neg a
                emit(&mut out, &[0x21, 0xd0]); // and a,d
                let zero = branch(&mut out, 0x74);
                out.push(0xf9); // carry iff nonzero
                bind(&mut out, zero)?;
            } else {
                let combine = if op == Blsr { 0x21 } else { 0x31 }; // and or xor
                emit(&mut out, &[0x83, 0xe8, 1]); // sub a,1
                let nonzero = branch(&mut out, 0x73); // no borrow
                emit(&mut out, &[combine, 0xd0]);
                out.push(0xf9);
                let done = branch(&mut out, 0xeb);
                bind(&mut out, nonzero)?;
                emit(&mut out, &[combine, 0xd0]);
                bind(&mut out, done)?;
            }
        }
        Tzcnt | Lzcnt => {
            emit(
                &mut out,
                &[0x0f, if op == Tzcnt { 0xbc } else { 0xbd }, 0xc0],
            ); // bsf/bsr
            let zero = branch(&mut out, 0x74);
            if op == Lzcnt {
                out.extend([0x83, 0xf0, bits - 1]); // width - 1 - index
            } else {
                out.extend([0x85, 0xc0]); // set ZF from count, clear CF
            }
            let done = branch(&mut out, 0xeb);
            bind(&mut out, zero)?;
            out.extend([0xb8, bits, 0, 0, 0, 0x85, 0xc0, 0xf9]); // width, ZF=0, CF=1
            bind(&mut out, done)?;
        }
        Bextr | Bzhi => {
            // BEXTR uses the low byte for the start and the next byte
            // for length. Neither start nor length wraps at operand width.
            if op == Bextr {
                out.extend([0x80, 0xf9, bits]); // cmp cl,width
                let inside = branch(&mut out, 0x72);
                out.extend([0x31, 0xc0]); // start outside source gives zero
                bind(&mut out, inside)?;
                emit(&mut out, &[0xd3, 0xe8]); // shr a,cl
                out.extend([0xc1, 0xe9, 8]); // shr ecx,8
            }
            out.extend([0x80, 0xf9, bits]);
            let full = branch(&mut out, 0x73);
            emit(&mut out, &[0xc7, 0xc2, 0xff, 0xff, 0xff, 0xff]); // d = -1
            emit(&mut out, &[0xd3, 0xe2]); // shl d,cl
            emit(&mut out, &[0xf7, 0xd2]); // not d
            emit(&mut out, &[0x21, 0xd0]); // and a,d
            let done = branch(&mut out, 0xeb);
            bind(&mut out, full)?;
            emit(&mut out, &[0x85, 0xc0]); // test a,a
            if op == Bzhi {
                out.push(0xf9);
            }
            bind(&mut out, done)?;
        }
        _ => return None,
    }
    // Update the saved slot for an aliased output. Otherwise copy the
    // zero-extended or full-width result without changing the new flags.
    if dst < 3 {
        out.extend([0x48, 0x89, 0x44, 0x24, 8 * (2 - dst)]);
    } else {
        out.extend([0x48 | (dst >> 3), 0x89, 0xc0 | (dst & 7)]);
    }
    out.extend([0x5a, 0x59, 0x58]);
    if preserve {
        out.push(0x9d);
    }
    Some(out)
}
