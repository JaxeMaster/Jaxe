//! Exact-width memory operands for the legacy CPU path. One call replaces
//! one instruction except for the separately verified short vector pair.
//! No address or contents are read from the guest while preparing code.
use super::{Missing, fma_native, integer, packed, read_checked, vector_native};
use iced_x86::{
    Code::*,
    CpuidFeature, Decoder, DecoderOptions, Encoder, Instruction as Ins, MemoryOperand, Mnemonic,
    OpKind,
    Register::{self, ECX, R9, R10, R11, R11D, RAX, RCX, RIP, RSI, RSP, XMM0, YMM0},
};

fn encode(op: Ins) -> Option<Vec<u8>> {
    let mut enc = Encoder::new(64);
    enc.encode(&op, 0).ok()?;
    Some(enc.take_buffer())
}

// The Windows ABI has no red zone. Account for the return address and
// every saved register before touching a positive stack displacement.
fn operand(i: &Ins, stack: i64) -> Option<MemoryOperand> {
    let (base, index) = (i.memory_base(), i.memory_index());
    if i.has_segment_prefix() || !base.is_gpr64() || !(index == Register::None || index.is_gpr64())
    {
        return None;
    }
    let mut disp = i.memory_displacement64() as i64;
    if base == RSP {
        // functions::translate proves the channel bound at the
        // indexed mixer call before permitting this operand.
        let mixer = i.mnemonic() == Mnemonic::Vfmadd213ss
            && index == RCX
            && i.memory_index_scale() == 4
            && disp == 32
            && super::functions::operands();
        // functions::play_index has checked the exact index producer
        // and excluded branches that would bypass it.
        let indexed = super::functions::play()
            && matches!(
                (i.code(), index, i.memory_index_scale(), disp),
                (VEX_Bzhi_r32_rm32_r32, RAX, 8, 48) | (VEX_Vfmadd213ss_xmm_xmm_xmmm32, RCX, 1, 96)
            );
        // The caller verifies the exact index producer or mixer loop.
        let stream = super::functions::stream()
            && matches!(
                (i.code(), index, i.memory_index_scale(), disp),
                (VEX_Shrx_r64_rm64_r64, Register::RDI, 8, 48)
                    | (VEX_Vfnmadd213ps_xmm_xmm_xmmm128, Register::RDX, 1, 112)
            );
        if (index != Register::None && !mixer && !indexed && !stream) || disp < 0 {
            return None;
        }
        disp = disp.checked_add(stack)?;
    }
    i32::try_from(disp).ok()?;
    Some(MemoryOperand::new(
        base,
        index,
        i.memory_index_scale(),
        disp,
        if disp == 0 { 0 } else { 1 },
        false,
        Register::None,
    ))
}

fn same_address(check: &Ins, i: &Ins, mem: MemoryOperand) -> bool {
    check.memory_size().size() == i.memory_size().size()
        && check.memory_base() == mem.base
        && check.memory_index() == mem.index
        && check.memory_index_scale() == mem.scale
        && check.memory_displacement64() == mem.displacement as u64
        && !check.has_segment_prefix()
}

pub(super) fn load(
    i: &Ins,
    at: usize,
    code: iced_x86::Code,
    dst: Register,
    stack: i64,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mem = if i.memory_base() == RIP {
        if i.has_segment_prefix() || dst.full_register() == RAX {
            return None;
        }
        let absolute = (at as u64).wrapping_add(i.ip_rel_memory_address().wrapping_sub(i.ip()));
        out.extend([0x50, 0x48, 0xb8]);
        out.extend(absolute.to_le_bytes());
        MemoryOperand::with_base(RAX)
    } else {
        operand(i, stack)?
    };
    let bytes = encode(Ins::with2(code, dst, mem).ok()?)?;
    let check = Decoder::new(64, &bytes, DecoderOptions::NONE).decode();
    if check.code() != code || check.op0_register() != dst || !same_address(&check, i, mem) {
        return None;
    }
    out.extend(bytes);
    if i.memory_base() == RIP {
        out.push(0x58);
    }
    Some(out)
}

// Load or store exactly four or eight half values. Save the entire
// temporary before the load, including its high lane, and restore it
// after the bridge. The store is issued only after conversion succeeds.
pub(super) fn half_operand(i: &Ins, at: usize) -> Option<Vec<u8>> {
    let (narrow, bytes) = match i.code() {
        VEX_Vcvtph2ps_xmm_xmmm64 => (false, 8),
        VEX_Vcvtph2ps_ymm_xmmm128 => (false, 16),
        VEX_Vcvtps2ph_xmmm64_xmm_imm8 => (true, 8),
        VEX_Vcvtps2ph_xmmm128_ymm_imm8 => (true, 16),
        _ => return None,
    };
    let slot = u32::from(!narrow);
    if i.op_kind(slot) != OpKind::Memory
        || i.memory_size().size() != bytes
        || i.has_segment_prefix()
    {
        return None;
    }
    let scratch = if i.op_register(1 - slot).number() == 0 {
        Register::YMM1
    } else {
        YMM0
    };
    let tmp = if scratch == YMM0 {
        XMM0
    } else {
        Register::XMM1
    };
    let stack = |n| MemoryOperand::with_base_displ(RSP, n);
    let mut op = *i;
    op.set_op_kind(slot, OpKind::Register);
    op.set_op_register(slot, tmp);
    let desc = super::half::describe(&op)?;
    let mut out = encode(Ins::with2(Lea_r64_m, RSP, stack(-32)).ok()?)?;
    out.extend(encode(
        Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(0), scratch).ok()?,
    )?);
    let mut restore = Vec::new();
    if narrow {
        let mem = operand(i, 40)?;
        let store = if bytes == 8 {
            VEX_Vmovsd_m64_xmm
        } else {
            VEX_Vmovups_xmmm128_xmm
        };
        let write = encode(Ins::with2(store, mem, tmp).ok()?)?;
        let check = Decoder::new(64, &write, DecoderOptions::NONE).decode();
        if check.code() != store || check.op1_register() != tmp || !same_address(&check, i, mem) {
            return None;
        }
        restore.extend(write);
    } else {
        let read = if bytes == 8 {
            VEX_Vmovsd_xmm_m64
        } else {
            VEX_Vmovups_xmm_xmmm128
        };
        out.extend(load(i, at, read, tmp, 40)?);
    }
    restore.extend(encode(
        Ins::with2(VEX_Vmovups_ymm_ymmm256, scratch, stack(0)).ok()?,
    )?);
    restore.extend(encode(Ins::with2(Lea_r64_m, RSP, stack(32)).ok()?)?);
    restore.push(0xc3);
    fma_native::call_with_restore(&mut out, desc, &restore)?;
    Some(out)
}

fn vector_load(i: &Ins, at: usize, fused: bool) -> Option<Vec<u8>> {
    vector_load_in(i, at, fused, None)
}

// The caller commits the returned bytes at the current end of the plan.
// Other combinations can still request a standalone, relocatable stub.
fn vector_load_in(i: &Ins, at: usize, fused: bool, table: Option<&mut Plan>) -> Option<Vec<u8>> {
    if i.op2_kind() != OpKind::Memory {
        return None;
    }
    let t = (0u8..3).find(|&n| {
        ![i.op0_register().number(), i.op1_register().number()].contains(&(n as usize))
    })?;
    let wide = i.op0_register().is_ymm();
    let tmp = Register::try_from((if wide { YMM0 } else { XMM0 }) as usize + t as usize).ok()?;
    let code = match (i.memory_size().size(), wide) {
        (4, false) => VEX_Vmovss_xmm_m32,
        (8, false) => VEX_Vmovsd_xmm_m64,
        (16, false) => VEX_Vmovups_xmm_xmmm128,
        (32, true) => VEX_Vmovups_ymm_ymmm256,
        _ => return None,
    };
    // lea rsp,[rsp-32], save the entire YMM temporary, including when
    // the load itself is scalar. All setup and teardown preserve flags.
    let mut out = vec![
        0x48,
        0x8d,
        0x64,
        0x24,
        0xe0,
        0xc5,
        0xfc,
        0x11,
        0x04 | (t << 3),
        0x24,
    ];
    out.extend(load(i, at, code, tmp, 40)?);
    let restore = [
        0xc5,
        0xfc,
        0x10,
        0x04 | (t << 3),
        0x24,
        0x48,
        0x8d,
        0x64,
        0x24,
        32,
        0xc3,
    ];
    let mut op = *i;
    op.set_op2_kind(OpKind::Register);
    op.set_op2_register(tmp);
    if fused {
        op.set_len(5);
        if let Some(plan) = table {
            let desc = fma_native::describe(&op, true)?;
            let target = plan.fused.intern(&mut plan.code, desc);
            let next = plan.code.len().checked_add(out.len() + 5)?;
            let disp = i32::try_from(target as i64 - next as i64).ok()?;
            out.push(0xe8);
            out.extend(disp.to_le_bytes());
            out.extend(restore);
        } else {
            fma_native::with_restore(&mut out, &op, &restore)?;
        }
    } else {
        out.extend(vector_native::register_op(&op)?);
        out.extend(restore);
    }
    Some(out)
}

fn broadcast(i: &Ins, at: usize) -> Option<Vec<u8>> {
    if i.op1_kind() != OpKind::Memory {
        return None;
    }
    let d = Register::try_from(XMM0 as usize + i.op0_register().number()).ok()?;
    let mut out = match i.mnemonic() {
        Mnemonic::Vpbroadcastb | Mnemonic::Vpbroadcastw
            if i.mnemonic() == Mnemonic::Vpbroadcastb || super::functions::operands() =>
        {
            let mut out = vec![0x41, 0x53];
            let code = if i.mnemonic() == Mnemonic::Vpbroadcastw {
                Movzx_r32_rm16
            } else {
                Movzx_r32_rm8
            };
            out.extend(load(i, at, code, R11D, 16)?);
            out.extend(encode(Ins::with2(VEX_Vmovd_xmm_rm32, d, R11D).ok()?)?);
            out.extend([0x41, 0x5b]);
            out
        }
        Mnemonic::Vpmovsxwq if super::functions::blocks() && i.op0_register().is_ymm() => {
            load(i, at, VEX_Vmovsd_xmm_m64, d, 8)?
        }
        Mnemonic::Vpmovsxbd | Mnemonic::Vpmovzxbd
            if super::functions::simd() && i.op0_register().is_ymm() =>
        {
            load(i, at, VEX_Vmovsd_xmm_m64, d, 8)?
        }
        Mnemonic::Vpmovsxdq | Mnemonic::Vpmovsxbw
            if super::functions::play() && i.op0_register().is_ymm() =>
        {
            load(i, at, VEX_Vmovups_xmm_xmmm128, d, 8)?
        }
        Mnemonic::Vpmovzxdq if super::functions::operands() && i.op0_register().is_ymm() => {
            load(i, at, VEX_Vmovups_xmm_xmmm128, d, 8)?
        }
        Mnemonic::Vpmovsxwd | Mnemonic::Vpmovzxwd
            if super::functions::simd() && i.op0_register().is_ymm() =>
        {
            load(i, at, VEX_Vmovups_xmm_xmmm128, d, 8)?
        }
        Mnemonic::Vpmovsxbq if super::functions::loops() && i.op0_register().is_ymm() => {
            load(i, at, VEX_Vmovss_xmm_m32, d, 8)?
        }
        Mnemonic::Vpbroadcastd => load(i, at, VEX_Vmovss_xmm_m32, d, 8)?,
        Mnemonic::Vpbroadcastq => load(i, at, VEX_Vmovsd_xmm_m64, d, 8)?,
        _ => return None,
    };
    let mut op = *i;
    op.set_op1_kind(OpKind::Register);
    op.set_op1_register(d);
    out.extend(vector_native::register_op(&op)?);
    out.push(0xc3);
    Some(out)
}

// These address forms have a spare volatile register and a fixed
// eight-byte read. Save the temporary even for aliased MULX results.
fn scalar_input(i: &Ins, at: usize, m: Missing) -> Option<Vec<u8>> {
    let source = match i.code() {
        VEX_Mulx_r64_r64_rm64
            if i.op2_kind() == OpKind::Memory
                && i.op0_register() == RAX
                && i.op1_register() == RAX
                && i.memory_base() == RSP
                && i.memory_index() == Register::None =>
        {
            2
        }
        Lzcnt_r64_rm64
            if i.op1_kind() == OpKind::Memory
                && i.op0_register() == RAX
                && i.memory_base() == RCX
                && i.memory_index() == RAX
                && i.memory_index_scale() == 8 =>
        {
            1
        }
        _ => return None,
    };
    let mut op = *i;
    op.set_op_kind(source, OpKind::Register);
    op.set_op_register(source, R11);
    let mut out = vec![0x41, 0x53];
    out.extend(load(i, at, Mov_r64_rm64, R11, 16)?);
    out.extend(integer::lower(&op, m)?);
    out.extend([0x41, 0x5b, 0xc3]);
    Some(out)
}

// Load once into the destination before rotating. This also handles a
// destination that was part of the address. RORX leaves flags unchanged.
fn rotate_memory(i: &Ins, at: usize) -> Option<Vec<u8>> {
    if i.op1_kind() != OpKind::Memory || i.op0_register().full_register() == RSP {
        return None;
    }
    let (mov, rotate) = match i.code() {
        VEX_Rorx_r64_rm64_imm8 => (Mov_r64_rm64, Ror_rm64_imm8),
        VEX_Rorx_r32_rm32_imm8 => (Mov_r32_rm32, Ror_rm32_imm8),
        _ => return None,
    };
    let dst = i.op0_register();
    let mut out = load(i, at, mov, dst, 8)?;
    out.push(0x9c);
    out.extend(encode(
        Ins::with2(rotate, dst, u32::from(i.immediate8())).ok()?,
    )?);
    out.extend([0x9d, 0xc3]);
    Some(out)
}

fn bits(i: &Ins, at: usize, m: Missing) -> Option<Vec<u8>> {
    // ANDN reads memory as its last source. SHRX, BZHI and BEXTR
    // use the middle source. The temporary must preserve the other
    // input even when either source aliases the destination.
    let andn = match i.mnemonic() {
        Mnemonic::Andn
            if super::functions::loops() && i.op2_kind() == OpKind::Memory && m.bmi.bmi1 =>
        {
            true
        }
        Mnemonic::Shlx
            if super::functions::stream()
                && i.code() == VEX_Shlx_r32_rm32_r32
                && i.op1_kind() == OpKind::Memory =>
        {
            false
        }
        // A single dword stack read. The saved temporary and CALL return
        // address are both accounted for by load() below. The final POP
        // preserves BLSR's flags for the following conditional operation.
        Mnemonic::Blsr
            if super::functions::playback()
                && m.bmi.bmi1
                && i.code() == VEX_Blsr_r32_rm32
                && i.op1_kind() == OpKind::Memory
                && i.memory_base() == RSP
                && i.memory_index() == Register::None =>
        {
            false
        }
        Mnemonic::Sarx | Mnemonic::Tzcnt
            if super::functions::blocks()
                && matches!(i.code(), VEX_Sarx_r32_rm32_r32 | Tzcnt_r32_rm32)
                && i.op1_kind() == OpKind::Memory =>
        {
            false
        }
        Mnemonic::Shrx | Mnemonic::Bzhi | Mnemonic::Bextr if i.op1_kind() == OpKind::Memory => {
            false
        }
        _ => return None,
    };
    let other = if andn {
        i.op1_register()
    } else {
        i.op2_register()
    };
    let t = [R11, R10, R9]
        .into_iter()
        .find(|&r| r != i.op0_register().full_register() && r != other.full_register())?;
    let n = t.number() as u8 - 8;
    let (code, tmp) = if i.op0_register().is_gpr64() {
        (Mov_r64_rm64, t)
    } else {
        (Mov_r32_rm32, t.full_register32())
    };
    let mut out = vec![0x41, 0x50 + n];
    out.extend(load(i, at, code, tmp, 16)?);
    let mut op = *i;
    if andn {
        op.set_op2_kind(OpKind::Register);
        op.set_op2_register(tmp);
    } else {
        op.set_op1_kind(OpKind::Register);
        op.set_op1_register(tmp);
    }
    out.extend(integer::lower(&op, m)?);
    out.extend([0x41, 0x58 + n, 0xc3]);
    Some(out)
}

// Only the verified forms. Never use a scratch that participates
// in the address, and issue one store of exactly the original width.
fn store(i: &Ins) -> Option<Vec<u8>> {
    if i.op0_kind() != OpKind::Memory || i.memory_index_scale() != 1 {
        return None;
    }
    let mut out = vec![0x41, 0x53];
    let (code, t) = match (
        i.code(),
        i.memory_base(),
        i.memory_index(),
        i.memory_displacement64(),
        i.op1_register(),
    ) {
        (Movbe_m64_r64, RAX, Register::None, 0, RCX) if super::functions::loops() => {
            out.extend([0x49, 0x89, 0xcb, 0x49, 0x0f, 0xcb]);
            (Mov_rm64_r64, R11)
        }
        (Movbe_m64_r64, RCX, R10, 8, RSI) => {
            out.extend([0x49, 0x89, 0xf3, 0x49, 0x0f, 0xcb]);
            (Mov_rm64_r64, R11)
        }
        (Movbe_m32_r32, RSP, Register::None, 44, Register::EAX) if super::functions::intro() => {
            out.extend([0x41, 0x89, 0xc3, 0x41, 0x0f, 0xcb]);
            (Mov_rm32_r32, R11D)
        }
        (Movbe_m32_r32, RSP, Register::None, 44, ECX) => {
            out.extend([0x41, 0x89, 0xcb, 0x41, 0x0f, 0xcb]);
            (Mov_rm32_r32, R11D)
        }
        _ => return None,
    };
    out.extend(encode(Ins::with2(code, operand(i, 16)?, t).ok()?)?);
    out.extend([0x41, 0x5b, 0xc3]);
    Some(out)
}

// A 32-bit MOV followed by BSWAP fits many MOVBE reads exactly.
// Keep the original load PC, effective address and register aliasing.
// A shorter RIP-relative load would change the effective address.
pub(super) fn swapped_load(i: &Ins) -> Option<Vec<u8>> {
    let dst = i.op0_register();
    if i.code() != Movbe_r32_m32
        || i.op1_kind() != OpKind::Memory
        || i.is_ip_rel_memory_operand()
        || i.has_segment_prefix()
        || dst.full_register() == RSP
        || !i.memory_base().is_gpr64()
    {
        return None;
    }
    let mut read = *i;
    read.set_code(Mov_r32_rm32);
    let mut bytes = encode(read)?;
    let check = Decoder::new(64, &bytes, DecoderOptions::NONE).decode();
    if check != read {
        return None;
    }
    bytes.extend(encode(Ins::with1(Bswap_r32, dst).ok()?)?);
    (bytes.len() == i.len()).then_some(bytes)
}

// Reads whose MOV and BSWAP cannot fit in place. The MOV consumes
// its entire address before overwriting an aliased destination.
fn swapped_operand(i: &Ins, at: usize) -> Option<Vec<u8>> {
    let dst = i.op0_register();
    let (read, swap) = match i.code() {
        Movbe_r16_m16 if super::functions::stream() && dst.full_register() != RSP => {
            // MOV r16 preserves all the upper bits, even when the address
            // aliases the destination. Rotate only the two bytes read.
            let mut out = load(i, at, Mov_r16_rm16, dst, 8)?;
            out.push(0x9c);
            out.extend(encode(Ins::with2(Ror_rm16_imm8, dst, 8u32).ok()?)?);
            out.extend([0x9d, 0xc3]);
            return Some(out);
        }
        Movbe_r32_m32 => (Mov_r32_rm32, Bswap_r32),
        Movbe_r64_m64 => (Mov_r64_rm64, Bswap_r64),
        Movbe_m32_r32 | Movbe_m64_r64 if super::functions::play() => {
            let src = i.op1_register();
            let base = i.memory_base();
            if !matches!(
                (i.code(), base, src, i.memory_displacement64()),
                (Movbe_m64_r64, RAX, R11, 0)
                    | (Movbe_m64_r64, RAX, R10, 8)
                    | (Movbe_m32_r32, Register::R12, Register::R13D, 0)
            ) || i.memory_index() != Register::None
            {
                return None;
            }
            // R9 is distinct from both the address and the source.
            let (temp, mov, swap, store) = if src.is_gpr64() {
                (R9, Mov_r64_rm64, Bswap_r64, Mov_rm64_r64)
            } else {
                (Register::R9D, Mov_r32_rm32, Bswap_r32, Mov_rm32_r32)
            };
            let mut out = vec![0x41, 0x51];
            out.extend(encode(Ins::with2(mov, temp, src).ok()?)?);
            out.extend(encode(Ins::with1(swap, temp).ok()?)?);
            let mem = operand(i, 16)?;
            let write = encode(Ins::with2(store, mem, temp).ok()?)?;
            let check = Decoder::new(64, &write, DecoderOptions::NONE).decode();
            if check.code() != store
                || check.op1_register() != temp
                || !same_address(&check, i, mem)
            {
                return None;
            }
            out.extend(write);
            out.extend([0x41, 0x59, 0xc3]);
            return Some(out);
        }
        Movbe_m16_r16 => {
            let src = i.op1_register();
            if [src.full_register(), i.memory_base(), i.memory_index()]
                .iter()
                .any(|&r| r == R11)
                || src.full_register() == RSP
            {
                return None;
            }
            // Swap the two low bytes and preserve flags.
            let mem = operand(i, 16)?;
            let mut out = vec![0x41, 0x53];
            out.extend(encode(Ins::with2(Movzx_r32_rm16, R11D, src).ok()?)?);
            out.extend(encode(Ins::with1(Bswap_r32, R11D).ok()?)?);
            out.extend([0x9c, 0x41, 0xc1, 0xeb, 16, 0x9d]); // pushfq, shr r11d,16, popfq
            let write = encode(Ins::with2(Mov_rm16_r16, mem, Register::R11W).ok()?)?;
            let check = Decoder::new(64, &write, DecoderOptions::NONE).decode();
            if check.code() != Mov_rm16_r16
                || check.op1_register() != Register::R11W
                || !same_address(&check, i, mem)
            {
                return None;
            }
            out.extend(write);
            out.extend([0x41, 0x5b, 0xc3]);
            return Some(out);
        }
        _ => return None,
    };
    if dst.full_register() == RSP {
        return None;
    }
    let mut out = load(i, at, read, dst, 8)?;
    out.extend(encode(Ins::with1(swap, dst).ok()?)?);
    out.push(0xc3);
    Some(out)
}

pub(super) fn lower(i: &Ins, at: usize, m: Missing) -> Option<Vec<u8>> {
    use CpuidFeature::*;
    if i.len() < 5 || i.has_segment_prefix() {
        return None;
    }
    match i.cpuid_features() {
        [FMA] if m.fma => vector_load(i, at, true),
        [AVX2] if super::functions::blocks() && i.code() == VEX_Vpsubq_ymm_ymm_ymmm256 => {
            vector_load(i, at, false)
        }
        [AVX2]
            if super::functions::stream()
                && matches!(
                    i.code(),
                    VEX_Vpsllvd_ymm_ymm_ymmm256 | VEX_Vpsrlvd_ymm_ymm_ymmm256
                ) =>
        {
            vector_load(i, at, false)
        }
        [AVX2]
            if super::functions::stream()
                && i.code() == VEX_Vpermpd_ymm_ymmm256_imm8
                && i.op1_kind() == OpKind::Memory =>
        {
            let dst = i.op0_register();
            let mut out = load(i, at, VEX_Vmovups_ymm_ymmm256, dst, 8)?;
            let mut op = *i;
            op.set_op1_kind(OpKind::Register);
            op.set_op1_register(dst);
            out.extend(vector_native::register_op(&op)?);
            out.push(0xc3);
            Some(out)
        }
        [BMI2] if m.bmi.bmi2 && i.mnemonic() == Mnemonic::Rorx && super::functions::play() => {
            rotate_memory(i, at)
        }
        [AVX2]
            if super::functions::play()
                && matches!(
                    i.code(),
                    VEX_Vpblendw_ymm_ymm_ymmm256_imm8
                        | VEX_Vpsllvq_xmm_xmm_xmmm128
                        | VEX_Vpminsd_ymm_ymm_ymmm256
                        | VEX_Vpmaxsd_ymm_ymm_ymmm256
                ) =>
        {
            vector_load(i, at, false)
        }
        [BMI2 | LZCNT]
            if super::functions::scene()
                && matches!(i.mnemonic(), Mnemonic::Mulx | Mnemonic::Lzcnt) =>
        {
            scalar_input(i, at, m)
        }
        [BMI1 | BMI2] => bits(i, at, m),
        [MOVBE] if m.movbe => store(i).or_else(|| {
            if super::functions::operands() {
                swapped_operand(i, at)
            } else {
                None
            }
        }),
        [AVX2]
            if super::functions::scene()
                && matches!(
                    i.code(),
                    VEX_Vpermps_ymm_ymm_ymmm256
                        | VEX_Vpshufb_ymm_ymm_ymmm256
                        | VEX_Vpcmpeqd_ymm_ymm_ymmm256
                        | VEX_Vpcmpeqw_ymm_ymm_ymmm256
                ) =>
        {
            vector_load(i, at, false)
        }
        [AVX2]
            if super::functions::operands()
                && matches!(
                    i.code(),
                    VEX_Vpsllvd_xmm_xmm_xmmm128
                        | VEX_Vpsrlvd_xmm_xmm_xmmm128
                        | VEX_Vpminud_ymm_ymm_ymmm256
                        | VEX_Vpermd_ymm_ymm_ymmm256
                ) =>
        {
            vector_load(i, at, false)
        }
        [AVX2]
            if super::functions::loops()
                && matches!(
                    i.code(),
                    VEX_Vpaddq_ymm_ymm_ymmm256 | VEX_Vpcmpeqq_ymm_ymm_ymmm256
                ) =>
        {
            vector_load(i, at, false)
        }
        [AVX2] if super::functions::simd() && i.code() == VEX_Vpaddd_ymm_ymm_ymmm256 => {
            vector_load(i, at, false)
        }
        [AVX2] => broadcast(i, at),
        _ => None,
    }
}

// VINSERTI128 was already converted at image preparation. Keep the
// checked register-only AVX1 insert ahead of the four-byte memory add.
pub(super) fn add_pair(code: &[u8], at: usize) -> Option<Vec<u8>> {
    let mut dec = Decoder::new(64, code, DecoderOptions::NONE);
    let a = dec.decode();
    let b = dec.decode();
    if a.code() != VEX_Vinsertf128_ymm_ymm_xmmm128_imm8
        || a.op2_kind() != OpKind::Register
        || b.code() != VEX_Vpaddd_ymm_ymm_ymmm256
        || b.len() != 4
        || b.memory_base() != RAX
        || dec.can_decode()
    {
        return None;
    }
    let mut out = code[..a.len()].to_vec();
    out.extend(vector_load(&b, at + a.len(), false)?);
    Some(out)
}

#[derive(Debug)]
struct Site {
    at: usize,
    old: [u8; 15],
    len: usize,
    offset: usize,
}

#[derive(Default, Debug)]
pub(super) struct Plan {
    pub(super) fused: fma_native::Entries,
    sites: Vec<Site>,
    code: Vec<u8>,
}
impl Plan {
    #[cfg(test)]
    pub(super) fn len_for_test(&self) -> usize {
        self.sites.len()
    }

    pub(super) fn record_operand(&mut self, i: &Ins, at: usize, m: Missing, old: &[u8]) -> bool {
        let stub =
            if m.fma && i.cpuid_features() == [CpuidFeature::FMA] && super::direct_fma::enabled() {
                if i.len() < 5 || i.has_segment_prefix() {
                    return false;
                }
                vector_load_in(i, at, true, Some(self))
            } else {
                lower(i, at, m)
            };
        let Some(stub) = stub else {
            return false;
        };
        self.record(at, old, &stub);
        true
    }

    pub(super) fn record(&mut self, at: usize, old: &[u8], stub: &[u8]) {
        if !(5..=15).contains(&old.len()) || stub.is_empty() {
            return;
        }
        let mut bytes = [0; 15];
        bytes[..old.len()].copy_from_slice(old);
        self.sites.push(Site {
            at,
            old: bytes,
            len: old.len(),
            offset: self.code.len(),
        });
        self.code.extend_from_slice(stub);
    }

    /// # Safety
    /// Sites are complete instructions in a private, unstarted mapping.
    pub(super) unsafe fn install(self) -> (usize, usize) {
        let Some(first) = self.sites.first() else {
            return (0, 0);
        };
        // SAFETY: publish the completed buffer before redirecting any site.
        let Some(table) = (unsafe { packed::publish(first.at, &self.code) }) else {
            return (0, self.sites.len());
        };
        let mut installed = 0;
        let mut before = [0; 4096];
        let mut after = [0; 4096];
        for group in self
            .sites
            .chunk_by(|a, b| a.at + a.len <= b.at && a.at / 4096 == (b.at + b.len - 1) / 4096)
        {
            let start = group[0].at;
            let last = &group[group.len() - 1];
            let span = last.at + last.len - start;
            if read_checked(start as u64, &mut before[..span]).is_none() {
                continue;
            }
            after[..span].copy_from_slice(&before[..span]);
            let mut changed = 0;
            for site in group {
                let idx = site.at - start;
                let slot = &mut after[idx..idx + site.len];
                if *slot != site.old[..site.len] {
                    continue;
                }
                let Ok(rel) = i32::try_from((table + site.offset) as i64 - (site.at + 5) as i64)
                else {
                    continue;
                };
                slot[0] = 0xe8;
                slot[1..5].copy_from_slice(&rel.to_le_bytes());
                slot[5..].fill(0x90);
                changed += 1;
            }
            // SAFETY: unchanged gaps, exact bytes checked again by patch.
            if changed > 0
                && unsafe { crate::patch(start, &before[..span], &after[..span]) }.is_ok()
            {
                installed += changed;
            }
        }
        (installed, self.sites.len() - installed)
    }
}
