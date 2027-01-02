//! AVX1 replacements for the vector loops sampled before first present.
//! Restrict code changes to the verified image, whole instructions, and
//! the original loops. Any declined site keeps normal exception handling.
use super::{bmi_native::valid_stream, read_checked};
use iced_x86::{
    Code::*,
    Decoder, DecoderOptions, Encoder, Instruction as Ins, MemoryOperand, OpKind,
    Register::{self, RSP, XMM0, YMM0},
};
use std::ops::Range;

/// # Safety
/// Fresh private main image. No thread may run it during this call.
pub(crate) unsafe fn install(base: usize, p: &crate::PreparedImage, bytes: &[u8]) {
    if !super::selected() || p.info.is_dll() {
        return;
    }
    let mode = std::env::var("JAXE_LEGACY_VECTOR_NATIVE").unwrap_or_default();
    let Some(loops) = crate::hooks::startup_vectors(&p.original_hash, mode.trim() == "basic")
    else {
        return;
    };
    if mode.trim() == "0" {
        tracing::info!("legacy startup vector translation disabled");
        return;
    }
    let mut total = [0; 2];
    for (function, regions) in loops {
        let start = base + function.start as usize;
        let end = base + function.end as usize;
        if function.end > p.info.size_of_image
            || super::super::function_in_image(start as u64) != Some((start as u64, end as u64))
        {
            continue;
        }
        let Some(at) = p.info.rva_to_file_offset(function.start) else {
            continue;
        };
        let Some(code) = bytes.get(at as usize..at as usize + function.len()) else {
            continue;
        };
        let offsets: Vec<_> = regions
            .iter()
            .map(|r| (r.start - function.start) as usize..(r.end - function.start) as usize)
            .collect();
        // SAFETY: these known functions have private stack frames and no
        // external branches into the interior of a displaced sequence.
        let [stores, calls] = unsafe { translate(start, code, &offsets) };
        total[0] += stores;
        total[1] += calls;
    }
    tracing::info!(
        masked_stores = total[0],
        vector_calls = total[1],
        "legacy startup vector instructions translated"
    );
}

/// # Safety
/// An unstarted function with a usable stack, no live data below RSP
/// and no indirect or external branches into the middle of a sequence.
pub(super) unsafe fn translate(
    address: usize,
    code: &[u8],
    regions: &[Range<usize>],
) -> [usize; 2] {
    let mut counts = [0; 2];
    let mut live = vec![0; code.len()];
    if regions.iter().any(|r| r.end > code.len())
        || read_checked(address as u64, &mut live).is_none()
        || live != code
        || !valid_stream(code)
    {
        return counts;
    }
    let insns: Vec<_> = Decoder::new(64, code, DecoderOptions::NONE)
        .into_iter()
        .collect();
    let mut through = 0;
    for (i, ins) in insns.iter().enumerate() {
        let start = ins.ip() as usize;
        let mut end = ins.next_ip() as usize;
        if start < through {
            continue;
        }
        let Some(region) = regions.iter().find(|r| r.contains(&start) && end <= r.end) else {
            continue;
        };
        if matches!(
            ins.code(),
            VEX_Vpmaskmovd_m256_ymm_ymm | VEX_Vpmaskmovq_m256_ymm_ymm
        ) {
            // Keep the memory operation at its original IP, including faults.
            let old = &code[start..end];
            if let Some(new) = masked_store(ins, old) {
                // SAFETY: verified single instruction at this exact address.
                if unsafe { crate::patch(address + start, old, &new) }.is_ok() {
                    counts[0] += 1;
                }
            }
            continue;
        }

        // A four-byte pack may precede a memory access that must stay
        // in place. In that case include its register-only predecessor.
        let next = insns
            .get(i + 1)
            .filter(|n| n.next_ip() as usize <= region.end);
        let prefix = next.is_some_and(|n| short_pack(n)) && safe_prefix(ins);
        let Some(mut stub) = lower(ins, code, prefix) else {
            continue;
        };
        if prefix || ins.len() < 5 {
            // A rel32 call must cover at least five bytes. Only pair
            // complete operations in the same region, in original order.
            let Some(next) = next else { continue };
            if insns.iter().any(|branch| {
                branch.op0_kind() == OpKind::NearBranch64
                    && branch.near_branch_target() == next.ip()
            }) {
                continue;
            }
            let Some(second) = lower(next, code, movable(next)) else {
                continue;
            };
            stub.extend(second);
            end = next.next_ip() as usize;
        }
        stub.push(0xc3);
        // SAFETY: checked complete instructions. Each operation restores
        // its temporary and stack before executing its successor.
        if unsafe { crate::detour::call_vector_stub(address + start, &code[start..end], &stub) }
            .is_ok()
        {
            counts[1] += 1;
            through = end;
        }
    }
    counts
}

// Never copy an unhandled AVX2 instruction into a stub. A fault there
// would be outside the registered title image.
fn lower(ins: &Ins, code: &[u8], allow_copy: bool) -> Option<Vec<u8>> {
    register_op(ins).or_else(|| {
        (allow_copy && !ins.cpuid_features().contains(&iced_x86::CpuidFeature::AVX2))
            .then(|| code[ins.ip() as usize..ins.next_ip() as usize].to_vec())
    })
}

fn short_pack(ins: &Ins) -> bool {
    ins.len() == 4
        && matches!(
            ins.code(),
            VEX_Vpackssdw_ymm_ymm_ymmm256 | VEX_Vpacksswb_ymm_ymm_ymmm256
        )
        && ins.op2_kind() == OpKind::Register
}

fn safe_prefix(ins: &Ins) -> bool {
    match ins.code() {
        VEX_Vxorpd_ymm_ymm_ymmm256 | VEX_Vpcmpgtq_ymm_ymm_ymmm256 => {
            ins.op2_kind() == OpKind::Register
        }
        // LEA does not access memory. Reject all IP- and stack-relative
        // forms because the stub changes both registers.
        Lea_r64_m => {
            ins.op0_register() != RSP
                && !ins.is_ip_rel_memory_operand()
                && !matches!(ins.memory_base(), RSP | Register::ESP)
                && !matches!(ins.memory_index(), RSP | Register::ESP)
        }
        _ => false,
    }
}

fn movable(ins: &Ins) -> bool {
    if super::functions::memory_ops() && ins.code() == VEX_Vextractf128_xmmm128_ymm_imm8 {
        return ins.op0_kind() == OpKind::Register;
    }
    matches!(
        ins.code(),
        VEX_Vxorpd_ymm_ymm_ymmm256
            | VEX_Vandpd_ymm_ymm_ymmm256
            | VEX_Vmovd_rm32_xmm
            | Add_rm64_imm8
    ) && (0..ins.op_count()).all(|i| match ins.op_kind(i) {
        OpKind::Register => ins.op_register(i) != RSP && ins.op_register(i) != Register::ESP,
        OpKind::Immediate8to64 => true,
        _ => false,
    })
}

// These AVX shuffles interleave exactly the same 32-bit lanes. They
// perform no floating-point arithmetic, even on NaN bit patterns.
pub(super) fn unpack(ins: &Ins, old: &[u8]) -> Option<Vec<u8>> {
    let (to, opcode) = match ins.code() {
        VEX_Vpunpckldq_ymm_ymm_ymmm256 => (VEX_Vunpcklps_ymm_ymm_ymmm256, 0x14),
        VEX_Vpunpckhdq_ymm_ymm_ymmm256 => (VEX_Vunpckhps_ymm_ymm_ymmm256, 0x15),
        _ => return None,
    };
    let mut new = old.to_vec();
    let prefix = match old.first()? {
        0xc5 => 1,
        0xc4 => 2,
        _ => return None,
    };
    *new.get_mut(prefix)? &= !3;
    *new.get_mut(prefix + 1)? = opcode;
    let mut expected = *ins;
    expected.set_code(to);
    let decoded = Decoder::with_ip(64, &new, ins.ip(), DecoderOptions::NONE).decode();
    (decoded == expected && decoded.len() == old.len()).then_some(new)
}

pub(super) fn masked_store(ins: &Ins, old: &[u8]) -> Option<Vec<u8>> {
    if old.first() != Some(&0xc4) || old.get(3) != Some(&0x8e) {
        return None;
    }
    let (to, op) = match ins.code() {
        VEX_Vpmaskmovd_m128_xmm_xmm if super::functions::scene() => {
            (VEX_Vmaskmovps_m128_xmm_xmm, 0x2e)
        }
        VEX_Vpmaskmovd_m256_ymm_ymm => (VEX_Vmaskmovps_m256_ymm_ymm, 0x2e),
        VEX_Vpmaskmovq_m256_ymm_ymm => (VEX_Vmaskmovpd_m256_ymm_ymm, 0x2f),
        _ => return None,
    };
    let mut expected = *ins;
    expected.set_code(to);
    let mut new = old.to_vec();
    new[2] &= 0x7f; // Both AVX equivalents require VEX.W=0.
    new[3] = op;
    let decoded = Decoder::with_ip(64, &new, ins.ip(), DecoderOptions::NONE).decode();
    (decoded == expected && decoded.len() == old.len()).then_some(new)
}

pub(super) fn masked_read(ins: &Ins, old: &[u8]) -> Option<Vec<u8>> {
    if old.first() != Some(&0xc4) || old.get(3) != Some(&0x8c) {
        return None;
    }
    let (to, op) = match ins.code() {
        VEX_Vpmaskmovd_xmm_xmm_m128 if super::functions::scene() => {
            (VEX_Vmaskmovps_xmm_xmm_m128, 0x2c)
        }
        VEX_Vpmaskmovd_ymm_ymm_m256 => (VEX_Vmaskmovps_ymm_ymm_m256, 0x2c),
        VEX_Vpmaskmovq_ymm_ymm_m256 => (VEX_Vmaskmovpd_ymm_ymm_m256, 0x2d),
        _ => return None,
    };
    let mut expected = *ins;
    expected.set_code(to);
    let mut new = old.to_vec();
    new[2] &= 0x7f;
    new[3] = op;
    let decoded = Decoder::with_ip(64, &new, ins.ip(), DecoderOptions::NONE).decode();
    (decoded == expected && decoded.len() == old.len()).then_some(new)
}

fn xmm(r: Register) -> Register {
    Register::try_from(XMM0 as usize + r.number()).unwrap()
}

// AVX1 VPERMILPS uses the low two bits within each 128-bit lane.
// Duplicate each source half, then select the half using index bit 2.
// Keep the original data and indices live until the blend, even when
// the destination aliases either operand. No arithmetic or flag changes.
fn permute(ins: &Ins) -> Option<Vec<u8>> {
    let dst = ins.op0_register();
    let index = ins.op1_register();
    let data = ins.op2_register();
    let operands = [dst, index, data];
    if !(0..3).all(|n| ins.op_kind(n) == OpKind::Register && ins.op_register(n).is_ymm()) {
        return None;
    }
    let mut scratch = (0..16)
        .filter_map(|n| Register::try_from(YMM0 as usize + n).ok())
        .filter(|r| !operands.contains(r));
    let (low, high, mask) = (scratch.next()?, scratch.next()?, scratch.next()?);
    let mut enc = Encoder::new(64);
    let mut emit = |i: Ins| enc.encode(&i, 0).ok();
    let stack = |n| MemoryOperand::with_base_displ(RSP, n);
    let saved = [(low, 0), (high, 32), (mask, 64)];
    emit(Ins::with2(Lea_r64_m, RSP, stack(-96)).ok()?)?;
    for (r, off) in saved {
        emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(off), r).ok()?)?;
    }
    emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, xmm(high), index, 1u32).ok()?)?;
    emit(Ins::with3(VEX_Vpslld_xmm_xmm_imm8, xmm(high), xmm(high), 29u32).ok()?)?;
    emit(Ins::with3(VEX_Vpslld_xmm_xmm_imm8, xmm(mask), xmm(index), 29u32).ok()?)?;
    emit(
        Ins::with4(
            VEX_Vinsertf128_ymm_ymm_xmmm128_imm8,
            mask,
            mask,
            xmm(high),
            1u32,
        )
        .ok()?,
    )?;
    for (r, lane) in [(low, 0u32), (high, 0x11)] {
        emit(Ins::with4(VEX_Vperm2f128_ymm_ymm_ymmm256_imm8, r, data, data, lane).ok()?)?;
        emit(Ins::with3(VEX_Vpermilps_ymm_ymm_ymmm256, r, r, index).ok()?)?;
    }
    emit(Ins::with4(VEX_Vblendvps_ymm_ymm_ymmm256_ymm, dst, low, high, mask).ok()?)?;
    for (r, off) in saved {
        emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, r, stack(off)).ok()?)?;
    }
    emit(Ins::with2(Lea_r64_m, RSP, stack(96)).ok()?)?;
    Some(enc.take_buffer())
}

// The immediate selects four qwords. The low bit of each selector
// chooses within the lane, the high bit selects the original or swapped
// lane. Compute the swapped case before clobbering an aliased source.
fn qwords(ins: &Ins) -> Option<Vec<u8>> {
    let dst = ins.op0_register();
    let a = ins.op1_register();
    if ins.op1_kind() != OpKind::Register || !dst.is_ymm() || !a.is_ymm() {
        return None;
    }
    let mut enc = Encoder::new(64);
    let mut emit = |i: Ins| enc.encode(&i, 0).ok();
    let (mut lanes, mut swap) = (0u32, 0u32);
    for j in 0..4 {
        let k = u32::from(ins.immediate8()) >> (2 * j);
        lanes |= (k & 1) << j;
        swap |= (((k ^ j) >> 1) & 1) << j;
    }
    let stack = |n| MemoryOperand::with_base_displ(RSP, n);
    let scratch = (0..3).find_map(|n| {
        Register::try_from(YMM0 as usize + n)
            .ok()
            .filter(|&r| r != a && r != dst)
    })?;
    if swap != 0 {
        emit(Ins::with2(Lea_r64_m, RSP, stack(-32)).ok()?)?;
        emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(0), scratch).ok()?)?;
        emit(Ins::with4(VEX_Vperm2f128_ymm_ymm_ymmm256_imm8, scratch, a, a, 1u32).ok()?)?;
        emit(Ins::with3(VEX_Vpermilpd_ymm_ymmm256_imm8, scratch, scratch, lanes).ok()?)?;
    }
    emit(Ins::with3(VEX_Vpermilpd_ymm_ymmm256_imm8, dst, a, lanes).ok()?)?;
    if swap != 0 {
        emit(Ins::with4(VEX_Vblendpd_ymm_ymm_ymmm256_imm8, dst, dst, scratch, swap).ok()?)?;
        emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, scratch, stack(0)).ok()?)?;
        emit(Ins::with2(Lea_r64_m, RSP, stack(32)).ok()?)?;
    }
    Some(enc.take_buffer())
}

// AVX1 shifts both qwords by the low 64 bits of a count vector. Compute
// the two shifts separately within each half and select the high result.
// PSLLQ already returns zero for counts >= 64.
fn shift_qwords(ins: &Ins) -> Option<Vec<u8>> {
    let wide = ins.op0_register().is_ymm();
    if !(0..3).all(|n| {
        ins.op_kind(n) == OpKind::Register
            && if wide {
                ins.op_register(n).is_ymm()
            } else {
                ins.op_register(n).is_xmm()
            }
    }) {
        return None;
    }
    let (dst, a, b) = (ins.op0_register(), ins.op1_register(), ins.op2_register());
    let mut scratch = (0..16)
        .filter_map(|n| Register::try_from(YMM0 as usize + n).ok())
        .filter(|r| ![dst, a, b].iter().any(|reg| reg.number() == r.number()));
    let (hi, c, t) = (scratch.next()?, scratch.next()?, scratch.next()?);
    let mut enc = Encoder::new(64);
    let mut emit = |i: Ins| enc.encode(&i, 0).ok();
    let stack = |n| MemoryOperand::with_base_displ(RSP, n);
    let saved = [(hi, 0), (c, 32), (t, 64)];
    emit(Ins::with2(Lea_r64_m, RSP, stack(-96)).ok()?)?;
    for (r, off) in saved {
        emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(off), r).ok()?)?;
    }
    if wide {
        emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, xmm(hi), a, 1u32).ok()?)?;
        emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, xmm(c), b, 1u32).ok()?)?;
    }
    let mut lane = |out, x, y| {
        emit(Ins::with3(VEX_Vpsrldq_xmm_xmm_imm8, xmm(t), y, 8u32).ok()?)?;
        let shift = if ins.mnemonic() == iced_x86::Mnemonic::Vpsrlvq {
            VEX_Vpsrlq_xmm_xmm_xmmm128
        } else {
            VEX_Vpsllq_xmm_xmm_xmmm128
        };
        emit(Ins::with3(shift, xmm(t), x, xmm(t)).ok()?)?;
        emit(Ins::with3(shift, out, x, y).ok()?)?;
        emit(Ins::with4(VEX_Vblendpd_xmm_xmm_xmmm128_imm8, out, out, xmm(t), 2u32).ok()?)?;
        Some(())
    };
    if wide {
        lane(xmm(hi), xmm(hi), xmm(c))?;
    }
    lane(xmm(dst), xmm(a), xmm(b))?;
    if wide {
        emit(
            Ins::with4(
                VEX_Vinsertf128_ymm_ymm_xmmm128_imm8,
                dst,
                dst,
                xmm(hi),
                1u32,
            )
            .ok()?,
        )?;
    }
    for (r, off) in saved {
        emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, r, stack(off)).ok()?)?;
    }
    emit(Ins::with2(Lea_r64_m, RSP, stack(96)).ok()?)?;
    Some(enc.take_buffer())
}

// VPSLLD and VPSRLD consume one 64-bit count for the whole XMM.
// Select each dword into a zeroed count, shift and keep that lane.
// Accumulate away from both inputs until the last read.
fn shift_dwords(ins: &Ins) -> Option<Vec<u8>> {
    let wide = ins.op0_register().is_ymm();
    if !(0..3).all(|n| {
        ins.op_kind(n) == OpKind::Register
            && if wide {
                ins.op_register(n).is_ymm()
            } else {
                ins.op_register(n).is_xmm()
            }
    }) {
        return None;
    }
    let (dst, a, b) = (ins.op0_register(), ins.op1_register(), ins.op2_register());
    let mut scratch = (0..16)
        .filter_map(|n| Register::try_from(YMM0 as usize + n).ok())
        .filter(|r| ![dst, a, b].iter().any(|reg| reg.number() == r.number()));
    let (sum, tmp) = (scratch.next()?, scratch.next()?);
    let mut enc = Encoder::new(64);
    let mut emit = |i: Ins| enc.encode(&i, 0).ok();
    let stack = |n| MemoryOperand::with_base_displ(RSP, n);
    let (hi, counts) = (scratch.next()?, scratch.next()?);
    let count = if wide { 4 } else { 2 };
    let size = (count * 32) as i64;
    let saved = &[(sum, 0), (tmp, 32), (hi, 64), (counts, 96)][..count];
    emit(Ins::with2(Lea_r64_m, RSP, stack(-size)).ok()?)?;
    for &(r, off) in saved {
        emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(off), r).ok()?)?;
    }
    let op = if ins.mnemonic() == iced_x86::Mnemonic::Vpsllvd {
        VEX_Vpslld_xmm_xmm_xmmm128
    } else {
        VEX_Vpsrld_xmm_xmm_xmmm128
    };
    // Finish the high half first. A low-half write can also clear the
    // high half of either input if it aliases the destination.
    if wide {
        emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, xmm(hi), a, 1u32).ok()?)?;
        emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, xmm(counts), b, 1u32).ok()?)?;
    }
    let (s, t) = (xmm(sum), xmm(tmp));
    let mut lane = |out, a, b| {
        for n in 0..4u32 {
            // Move lane n into the high dword and zero-fill the other
            // three positions on the right shift. Large counts stay large.
            emit(Ins::with3(VEX_Vpslldq_xmm_xmm_imm8, t, b, 12 - 4 * n).ok()?)?;
            emit(Ins::with3(VEX_Vpsrldq_xmm_xmm_imm8, t, t, 12u32).ok()?)?;
            if n == 0 {
                emit(Ins::with3(op, s, a, t).ok()?)?;
            } else {
                emit(Ins::with3(op, t, a, t).ok()?)?;
                emit(
                    Ins::with4(VEX_Vpblendw_xmm_xmm_xmmm128_imm8, s, s, t, 3u32 << (2 * n)).ok()?,
                )?;
            }
        }
        emit(Ins::with2(VEX_Vmovaps_xmm_xmmm128, out, s).ok()?)?;
        Some(())
    };
    if wide {
        lane(xmm(hi), xmm(hi), xmm(counts))?;
    }
    lane(xmm(dst), xmm(a), xmm(b))?;
    if wide {
        emit(
            Ins::with4(
                VEX_Vinsertf128_ymm_ymm_xmmm128_imm8,
                dst,
                dst,
                xmm(hi),
                1u32,
            )
            .ok()?,
        )?;
    }
    for &(r, off) in saved {
        emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, r, stack(off)).ok()?)?;
    }
    emit(Ins::with2(Lea_r64_m, RSP, stack(size)).ok()?)?;
    Some(enc.take_buffer())
}

// AVX1 has a byte blend only at 128 bits. The mask is a fourth
// register, and can itself be the destination. Consume all three upper
// halves before the first write to the destination. No arithmetic on
// data, so arbitrary bit patterns leave MXCSR and integer flags alone.
fn blend_bytes(ins: &Ins) -> Option<Vec<u8>> {
    if (0..4).any(|n| ins.op_kind(n) != OpKind::Register) {
        return None;
    }
    let regs = [
        ins.op0_register(),
        ins.op1_register(),
        ins.op2_register(),
        ins.op3_register(),
    ];
    let [dst, a, b, mask] = regs;
    let mut free = (0..6)
        .filter_map(|n| Register::try_from(YMM0 as usize + n).ok())
        .filter(|r| !regs.contains(r));
    let hi = free.next()?;
    let bits = free.next()?;
    let mut enc = Encoder::new(64);
    let mut emit = |i: Ins| enc.encode(&i, 0).ok();
    let mem = |n| MemoryOperand::with_base_displ(RSP, n);
    emit(Ins::with2(Lea_r64_m, RSP, mem(-80)).ok()?)?;
    emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, mem(0), hi).ok()?)?;
    emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, mem(32), bits).ok()?)?;
    let extract = VEX_Vextractf128_xmmm128_ymm_imm8;
    emit(Ins::with3(extract, xmm(hi), a, 1u32).ok()?)?;
    emit(Ins::with3(extract, xmm(bits), mask, 1u32).ok()?)?;
    emit(Ins::with3(extract, mem(64), b, 1u32).ok()?)?;
    let blend = VEX_Vpblendvb_xmm_xmm_xmmm128_xmm;
    emit(Ins::with4(blend, xmm(hi), xmm(hi), mem(64), xmm(bits)).ok()?)?;
    emit(Ins::with4(blend, xmm(dst), xmm(a), xmm(b), xmm(mask)).ok()?)?;
    emit(
        Ins::with4(
            VEX_Vinsertf128_ymm_ymm_xmmm128_imm8,
            dst,
            dst,
            xmm(hi),
            1u32,
        )
        .ok()?,
    )?;
    emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, hi, mem(0)).ok()?)?;
    emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, bits, mem(32)).ok()?)?;
    emit(Ins::with2(Lea_r64_m, RSP, mem(80)).ok()?)?;
    Some(enc.take_buffer())
}

pub(super) fn register_op(ins: &Ins) -> Option<Vec<u8>> {
    if ins.code() == VEX_Vpblendvb_ymm_ymm_ymmm256_ymm && super::functions::playback() {
        return blend_bytes(ins);
    }
    if super::functions::play()
        && matches!(
            ins.code(),
            VEX_Vpsllvd_ymm_ymm_ymmm256 | VEX_Vpsrlvd_ymm_ymm_ymmm256
        )
    {
        return shift_dwords(ins);
    }
    if super::functions::operands()
        && matches!(
            ins.code(),
            VEX_Vpsllvd_xmm_xmm_xmmm128 | VEX_Vpsrlvd_xmm_xmm_xmmm128
        )
    {
        return shift_dwords(ins);
    }
    if super::functions::simd() {
        match ins.code() {
            VEX_Vpermpd_ymm_ymmm256_imm8 if ins.immediate8() != 0x4e => return qwords(ins),
            VEX_Vpermq_ymm_ymmm256_imm8 if !matches!(ins.immediate8(), 0x4e | 0xd8) => {
                return qwords(ins);
            }
            VEX_Vpsllvq_xmm_xmm_xmmm128 if super::functions::scene() => return shift_qwords(ins),
            VEX_Vpsrlvq_ymm_ymm_ymmm256 if super::functions::play() => return shift_qwords(ins),
            VEX_Vpsllvq_ymm_ymm_ymmm256 => return shift_qwords(ins),
            _ => {}
        }
    }
    // VPERMD uses the same eight indices and data bits as VPERMPS.
    if super::functions::intro() && ins.code() == VEX_Vpermps_ymm_ymm_ymmm256
        || super::functions::operands() && ins.code() == VEX_Vpermd_ymm_ymm_ymmm256
    {
        return permute(ins);
    }
    if super::functions::workers() && ins.op1_kind() == OpKind::Register {
        let dst = ins.op0_register();
        let a = ins.op1_register();
        let mut enc = Encoder::new(64);
        match ins.code() {
            VEX_Vbroadcastss_ymm_xmm
            | VEX_Vbroadcastss_xmm_xmm
            | VEX_Vpbroadcastd_ymm_xmmm32
            | VEX_Vpbroadcastd_xmm_xmmm32 => {
                let d = xmm(dst);
                enc.encode(
                    &Ins::with3(VEX_Vpshufd_xmm_xmmm128_imm8, d, a, 0u32).ok()?,
                    0,
                )
                .ok()?;
                if dst.is_ymm() {
                    enc.encode(
                        &Ins::with4(VEX_Vinsertf128_ymm_ymm_xmmm128_imm8, dst, dst, d, 1u32)
                            .ok()?,
                        0,
                    )
                    .ok()?;
                }
                return Some(enc.take_buffer());
            }
            // The permutation [2,3,0,1] is a single AVX1 lane swap.
            VEX_Vpermpd_ymm_ymmm256_imm8 | VEX_Vpermq_ymm_ymmm256_imm8
                if ins.immediate8() == 0x4e =>
            {
                enc.encode(
                    &Ins::with4(VEX_Vperm2f128_ymm_ymm_ymmm256_imm8, dst, a, a, 1u32).ok()?,
                    0,
                )
                .ok()?;
                return Some(enc.take_buffer());
            }
            _ => {}
        }
    }
    let op = match ins.code() {
        VEX_Vpcmpgtd_ymm_ymm_ymmm256 if super::functions::intro() => VEX_Vpcmpgtd_xmm_xmm_xmmm128,
        VEX_Vpunpckhwd_ymm_ymm_ymmm256 if super::functions::intro() => {
            VEX_Vpunpckhwd_xmm_xmm_xmmm128
        }
        VEX_Vpunpcklwd_ymm_ymm_ymmm256 if super::functions::intro() => {
            VEX_Vpunpcklwd_xmm_xmm_xmmm128
        }
        VEX_Vbroadcastsd_ymm_xmm if super::functions::intro() => VEX_Vpunpcklqdq_xmm_xmm_xmmm128,
        VEX_Vpcmpeqq_ymm_ymm_ymmm256 => VEX_Vpcmpeqq_xmm_xmm_xmmm128,
        VEX_Vpcmpgtq_ymm_ymm_ymmm256 => VEX_Vpcmpgtq_xmm_xmm_xmmm128,
        VEX_Vpackssdw_ymm_ymm_ymmm256 => VEX_Vpackssdw_xmm_xmm_xmmm128,
        VEX_Vpacksswb_ymm_ymm_ymmm256 => VEX_Vpacksswb_xmm_xmm_xmmm128,
        VEX_Vpermq_ymm_ymmm256_imm8 if ins.immediate8() == 0xd8 => VEX_Vunpcklpd_xmm_xmm_xmmm128,
        VEX_Vpunpcklbw_ymm_ymm_ymmm256 if super::functions::memory_ops() => {
            VEX_Vpunpcklbw_xmm_xmm_xmmm128
        }
        VEX_Vpunpckhbw_ymm_ymm_ymmm256 if super::functions::memory_ops() => {
            VEX_Vpunpckhbw_xmm_xmm_xmmm128
        }
        VEX_Vpminud_ymm_ymm_ymmm256 if super::functions::operands() => VEX_Vpminud_xmm_xmm_xmmm128,
        VEX_Vpunpckldq_ymm_ymm_ymmm256 if super::functions::operands() => {
            VEX_Vpunpckldq_xmm_xmm_xmmm128
        }
        VEX_Vpmaxud_ymm_ymm_ymmm256 if super::functions::blocks() => VEX_Vpmaxud_xmm_xmm_xmmm128,
        VEX_Vpmovsxwq_ymm_xmmm64 if super::functions::blocks() => VEX_Vpmovsxwq_xmm_xmmm32,
        VEX_Vpmovsxdq_ymm_xmmm128 if super::functions::play() => VEX_Vpmovsxdq_xmm_xmmm64,
        VEX_Vpmovsxbw_ymm_xmmm128 if super::functions::play() => VEX_Vpmovsxbw_xmm_xmmm64,
        VEX_Vpminsd_ymm_ymm_ymmm256 if super::functions::play() => VEX_Vpminsd_xmm_xmm_xmmm128,
        VEX_Vpmaxsd_ymm_ymm_ymmm256 if super::functions::play() => VEX_Vpmaxsd_xmm_xmm_xmmm128,
        VEX_Vpblendw_ymm_ymm_ymmm256_imm8 if super::functions::play() => {
            VEX_Vpblendw_xmm_xmm_xmmm128_imm8
        }
        VEX_Vpackuswb_ymm_ymm_ymmm256 if super::functions::play() => VEX_Vpackuswb_xmm_xmm_xmmm128,
        VEX_Vpackusdw_ymm_ymm_ymmm256 if super::functions::play() => VEX_Vpackusdw_xmm_xmm_xmmm128,
        VEX_Vpmovzxdq_ymm_xmmm128 if super::functions::operands() => VEX_Vpmovzxdq_xmm_xmmm64,
        VEX_Vpsrld_ymm_ymm_imm8 if super::functions::operands() => VEX_Vpsrld_xmm_xmm_imm8,
        VEX_Vpsrlw_ymm_ymm_imm8 if super::functions::operands() => VEX_Vpsrlw_xmm_xmm_imm8,
        VEX_Vpbroadcastw_xmm_xmmm16 | VEX_Vpbroadcastw_ymm_xmmm16
            if super::functions::operands() =>
        {
            VEX_Vpunpcklwd_xmm_xmm_xmmm128
        }
        VEX_Vpmovsxwd_ymm_xmmm128 if super::functions::simd() => VEX_Vpmovsxwd_xmm_xmmm64,
        VEX_Vpmovsxbd_ymm_xmmm64 if super::functions::simd() => VEX_Vpmovsxbd_xmm_xmmm32,
        VEX_Vpaddb_ymm_ymm_ymmm256 if super::functions::simd() => VEX_Vpaddb_xmm_xmm_xmmm128,
        VEX_Vpsllw_ymm_ymm_imm8 if super::functions::simd() => VEX_Vpsllw_xmm_xmm_imm8,
        VEX_Vpaddw_ymm_ymm_ymmm256 if super::functions::memory_ops() => VEX_Vpaddw_xmm_xmm_xmmm128,
        VEX_Vpsadbw_ymm_ymm_ymmm256 if super::functions::memory_ops() => {
            VEX_Vpsadbw_xmm_xmm_xmmm128
        }
        VEX_Vpmaddwd_ymm_ymm_ymmm256 if super::functions::memory_ops() => {
            VEX_Vpmaddwd_xmm_xmm_xmmm128
        }
        VEX_Vpaddd_ymm_ymm_ymmm256 => VEX_Vpaddd_xmm_xmm_xmmm128,
        VEX_Vpsubd_ymm_ymm_ymmm256 => VEX_Vpsubd_xmm_xmm_xmmm128,
        VEX_Vpcmpeqd_ymm_ymm_ymmm256 => VEX_Vpcmpeqd_xmm_xmm_xmmm128,
        VEX_Vpcmpeqw_ymm_ymm_ymmm256 if super::functions::scene() => VEX_Vpcmpeqw_xmm_xmm_xmmm128,
        VEX_Vpshufd_ymm_ymmm256_imm8 if super::functions::scene() => VEX_Vpshufd_xmm_xmmm128_imm8,
        VEX_Vpslldq_ymm_ymm_imm8 if super::functions::scene() => VEX_Vpslldq_xmm_xmm_imm8,
        VEX_Vpsrld_ymm_ymm_xmmm128 if super::functions::scene() => VEX_Vpsrld_xmm_xmm_xmmm128,
        VEX_Vpslld_ymm_ymm_xmmm128 if super::functions::scene() => VEX_Vpslld_xmm_xmm_xmmm128,
        VEX_Vpshufb_ymm_ymm_ymmm256 => VEX_Vpshufb_xmm_xmm_xmmm128,
        VEX_Vpsllq_ymm_ymm_xmmm128 if super::functions::playback() => VEX_Vpsllq_xmm_xmm_xmmm128,
        VEX_Vpsllq_ymm_ymm_imm8 if super::functions::scene() => VEX_Vpsllq_xmm_xmm_imm8,
        VEX_Vpshuflw_ymm_ymmm256_imm8 if super::functions::scene() => VEX_Vpshuflw_xmm_xmmm128_imm8,
        VEX_Vpsrlq_ymm_ymm_imm8 => VEX_Vpsrlq_xmm_xmm_imm8,
        VEX_Vpbroadcastb_xmm_xmmm8 | VEX_Vpbroadcastb_ymm_xmmm8 => VEX_Vpunpcklbw_xmm_xmm_xmmm128,
        VEX_Vpaddq_ymm_ymm_ymmm256 => VEX_Vpaddq_xmm_xmm_xmmm128,
        VEX_Vpsubq_ymm_ymm_ymmm256 => VEX_Vpsubq_xmm_xmm_xmmm128,
        VEX_Vpslld_ymm_ymm_imm8 => VEX_Vpslld_xmm_xmm_imm8,
        VEX_Vpmovzxwd_ymm_xmmm128 => VEX_Vpmovzxwd_xmm_xmmm64,
        VEX_Vpmovzxbd_ymm_xmmm64 if super::functions::loops() => VEX_Vpmovzxbd_xmm_xmmm32,
        VEX_Vpmovsxbq_ymm_xmmm32 if super::functions::loops() => VEX_Vpmovsxbq_xmm_xmmm16,
        VEX_Vpshufhw_ymm_ymmm256_imm8 if super::functions::loops() => VEX_Vpshufhw_xmm_xmmm128_imm8,
        VEX_Vpsrad_ymm_ymm_imm8 if super::functions::loops() => VEX_Vpsrad_xmm_xmm_imm8,
        VEX_Vpbroadcastq_ymm_xmmm64 | VEX_Vpbroadcastq_xmm_xmmm64 => {
            VEX_Vpunpcklqdq_xmm_xmm_xmmm128
        }
        _ => return None,
    };
    if (0..ins.op_count()).any(|i| !matches!(ins.op_kind(i), OpKind::Register | OpKind::Immediate8))
    {
        return None;
    }
    let mut encoder = Encoder::new(64);
    let mut emit = |instruction: Ins| encoder.encode(&instruction, 0).ok();
    let dst = ins.op0_register();
    let d = xmm(dst);
    let a = ins.op1_register();
    if ins.op_count() == 2
        && matches!(
            op,
            VEX_Vpunpcklqdq_xmm_xmm_xmmm128
                | VEX_Vpunpcklbw_xmm_xmm_xmmm128
                | VEX_Vpunpcklwd_xmm_xmm_xmmm128
        )
    {
        emit(Ins::with3(op, d, a, a).ok()?)?;
        if op == VEX_Vpunpcklbw_xmm_xmm_xmmm128 {
            // Duplicate the low byte into a word, then a dword, then each lane.
            emit(Ins::with3(VEX_Vpunpcklwd_xmm_xmm_xmmm128, d, d, d).ok()?)?;
        }
        if op != VEX_Vpunpcklqdq_xmm_xmm_xmmm128 {
            emit(Ins::with3(VEX_Vpshufd_xmm_xmmm128_imm8, d, d, 0u32).ok()?)?;
        }
        if dst.is_ymm() {
            emit(Ins::with4(VEX_Vinsertf128_ymm_ymm_xmmm128_imm8, dst, dst, d, 1u32).ok()?)?;
        }
        return Some(encoder.take_buffer());
    }
    // Compute the high half first, before an aliased destination's VEX.128
    // write clears its upper bits. Save the full scratch register, including
    // its high half. Neither LEA nor the vector operations change flags.
    let b = ins.op2_register();
    let temp = (0..4).find(|n| ![dst, a, b].iter().any(|r| r.number() == *n))?;
    let tmp = Register::try_from(YMM0 as usize + temp).ok()?;
    let t = xmm(tmp);
    let stack = |n| MemoryOperand::with_base_displ(RSP, n);
    emit(Ins::with2(Lea_r64_m, RSP, stack(-56)).ok()?)?;
    emit(Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(0), tmp).ok()?)?;
    if op == VEX_Vunpcklpd_xmm_xmm_xmmm128 {
        // VPERMQ 0xd8 interleaves the halves as [0,2,1,3]. Capture
        // [2,3] before writing either half of an aliased destination.
        emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, stack(32), a, 1u32).ok()?)?;
        emit(Ins::with3(VEX_Vunpckhpd_xmm_xmm_xmmm128, t, xmm(a), stack(32)).ok()?)?;
        emit(Ins::with3(op, d, xmm(a), stack(32)).ok()?)?;
    } else if matches!(
        op,
        VEX_Vpmovzxwd_xmm_xmmm64
            | VEX_Vpmovzxbd_xmm_xmmm32
            | VEX_Vpmovsxbq_xmm_xmmm16
            | VEX_Vpmovsxwd_xmm_xmmm64
            | VEX_Vpmovsxbd_xmm_xmmm32
            | VEX_Vpmovsxwq_xmm_xmmm32
            | VEX_Vpmovzxdq_xmm_xmmm64
            | VEX_Vpmovsxdq_xmm_xmmm64
            | VEX_Vpmovsxbw_xmm_xmmm64
    ) {
        // Each XMM extension consumes half of the source bytes.
        let shift = match op {
            VEX_Vpmovsxbq_xmm_xmmm16 => 2u32,
            VEX_Vpmovzxbd_xmm_xmmm32 | VEX_Vpmovsxbd_xmm_xmmm32 | VEX_Vpmovsxwq_xmm_xmmm32 => 4,
            _ => 8,
        };
        emit(Ins::with3(VEX_Vpsrldq_xmm_xmm_imm8, t, a, shift).ok()?)?;
        emit(Ins::with2(op, t, t).ok()?)?;
        emit(Ins::with2(op, d, a).ok()?)?;
    } else {
        emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, t, a, 1u32).ok()?)?;
        if matches!(
            op,
            VEX_Vpslld_xmm_xmm_imm8
                | VEX_Vpsllw_xmm_xmm_imm8
                | VEX_Vpsllq_xmm_xmm_imm8
                | VEX_Vpshuflw_xmm_xmmm128_imm8
                | VEX_Vpsrlq_xmm_xmm_imm8
                | VEX_Vpsrld_xmm_xmm_imm8
                | VEX_Vpsrlw_xmm_xmm_imm8
                | VEX_Vpsrad_xmm_xmm_imm8
                | VEX_Vpshufhw_xmm_xmmm128_imm8
                | VEX_Vpshufd_xmm_xmmm128_imm8
                | VEX_Vpslldq_xmm_xmm_imm8
        ) {
            let count = u32::from(ins.immediate8());
            emit(Ins::with3(op, t, t, count).ok()?)?;
            emit(Ins::with3(op, d, xmm(a), count).ok()?)?;
        } else if matches!(
            op,
            VEX_Vpslld_xmm_xmm_xmmm128 | VEX_Vpsrld_xmm_xmm_xmmm128 | VEX_Vpsllq_xmm_xmm_xmmm128
        ) {
            // The low 64 bits of a single XMM supply both halves' count.
            // Finish reading that count before an aliased destination clears it.
            emit(Ins::with3(op, t, t, b).ok()?)?;
            emit(Ins::with3(op, d, xmm(a), b).ok()?)?;
        } else {
            emit(Ins::with3(VEX_Vextractf128_xmmm128_ymm_imm8, stack(32), b, 1u32).ok()?)?;
            if op == VEX_Vpblendw_xmm_xmm_xmmm128_imm8 {
                // The same eight mask bits apply to each 128-bit lane.
                let mask = u32::from(ins.immediate8());
                emit(Ins::with4(op, t, t, stack(32), mask).ok()?)?;
                emit(Ins::with4(op, d, xmm(a), xmm(b), mask).ok()?)?;
            } else {
                emit(Ins::with3(op, t, t, stack(32)).ok()?)?;
                emit(Ins::with3(op, d, xmm(a), xmm(b)).ok()?)?;
            }
        }
    }
    emit(Ins::with4(VEX_Vinsertf128_ymm_ymm_xmmm128_imm8, dst, dst, t, 1u32).ok()?)?;
    emit(Ins::with2(VEX_Vmovups_ymm_ymmm256, tmp, stack(0)).ok()?)?;
    emit(Ins::with2(Lea_r64_m, RSP, stack(56)).ok()?)?;
    Some(encoder.take_buffer())
}
