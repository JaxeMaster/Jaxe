//! Run an audited, straight-line XMM leaf without a Windows exception on
//! each packed FMA. Keep the original entry for unsupported controls and
//! other callers. Arithmetic uses the same fused primitive as the handler.
use super::read_checked;
use crate::PreparedImage;
use iced_x86::{
    Code::*,
    Decoder, DecoderOptions, Encoder, Instruction as Ins, MemoryOperand, OpKind,
    Register::{self, *},
};
use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{PAGE_EXECUTE_READ, VirtualProtect},
    Threading::GetCurrentProcess,
};

// Only the generated frame is passed to Rust. The native loads and stores
// in the leaf retain their width, addressing registers and order.
unsafe extern "system" fn fused(acc: *mut [f32; 4], left: *const [f32; 4], right: *const [f32; 4]) {
    // SAFETY: fixed, initialized local slots. Read all inputs before
    // overwriting the destination, including when a source aliases it.
    unsafe {
        let a = left.read();
        let b = right.read();
        let c = acc.read();
        if super::wide::active() {
            let mut out = [0; 4];
            super::wide::four(
                &a.map(f32::to_bits),
                &b.map(f32::to_bits),
                &c.map(f32::to_bits),
                &mut out,
                0,
                [0; 2],
            );
            acc.write(out.map(f32::from_bits));
            return;
        }
        acc.write(std::array::from_fn(|i| {
            f32::from_bits(super::wide::lane(
                [a[i], b[i], c[i]].map(f32::to_bits),
                0,
                0,
                false,
            ))
        }));
    }
}

const FRAME: i32 = 520;
const fn slot(i: usize) -> i32 {
    32 + 16 * i as i32
}
const fn saved(i: usize) -> i32 {
    112 + 32 * (i - 4) as i32
}

fn emit(out: &mut Vec<u8>, i: Ins) -> Option<()> {
    let mut enc = Encoder::new(64);
    enc.encode(&i, 0).ok()?;
    out.extend(enc.take_buffer());
    Some(())
}
fn stack(n: i32) -> MemoryOperand {
    MemoryOperand::with_base_displ(RSP, i64::from(n))
}
fn xmm(n: usize) -> Option<Register> {
    Register::try_from(XMM0 as usize + n).ok()
}
fn ymm(n: usize) -> Option<Register> {
    Register::try_from(YMM0 as usize + n).ok()
}

fn emit_fused(out: &mut Vec<u8>, i: &Ins) -> Option<()> {
    for j in 0..4 {
        emit(
            out,
            Ins::with2(VEX_Vmovups_xmmm128_xmm, stack(slot(j)), xmm(j)?).ok()?,
        )?;
    }
    let factor = MemoryOperand::with_base_displ(RCX, i.memory_displacement64() as i64);
    emit(out, Ins::with2(VEX_Vmovups_xmm_xmmm128, XMM0, factor).ok()?)?;
    emit(
        out,
        Ins::with2(VEX_Vmovups_xmmm128_xmm, stack(slot(4)), XMM0).ok()?,
    )?;
    for (r, n) in [
        (RCX, i.op0_register().number()),
        (RDX, i.op1_register().number()),
        (R8, 4),
    ] {
        emit(out, Ins::with2(Lea_r64_m, r, stack(slot(n))).ok()?)?;
    }
    out.extend([0xc5, 0xf8, 0x77, 0x48, 0xb8]); // vzeroupper, mov rax,helper
    out.extend((fused as *const () as u64).to_le_bytes());
    out.extend([0xff, 0xd0]); // call rax, with 32 bytes of shadow space
    for (r, n) in [(RCX, 5), (RDX, 4)] {
        emit(out, Ins::with2(Mov_r64_rm64, r, stack(FRAME + n * 8)).ok()?)?;
    }
    for j in 0..4 {
        emit(
            out,
            Ins::with2(VEX_Vmovups_xmm_xmmm128, xmm(j)?, stack(slot(j))).ok()?,
        )?;
    }
    Some(())
}

fn restore(out: &mut Vec<u8>) {
    out.extend([0x48, 0x81, 0xc4]); // add rsp,FRAME
    out.extend(FRAME.to_le_bytes());
    out.extend([
        0x41, 0x5b, 0x41, 0x5a, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, 0x58, 0x9d,
    ]);
}

// Only accept complete AVX register operations and the two bounded base
// registers in this leaf. Never move a branch, RIP-relative access,
// segment override, index, or operation using an untracked register.
fn approved(i: &Ins) -> bool {
    if i.has_segment_prefix() || i.is_ip_rel_memory_operand() {
        return false;
    }
    if !(0..i.op_count()).all(|n| match i.op_kind(n) {
        OpKind::Register => i.op_register(n).is_xmm() && i.op_register(n).number() < 4,
        OpKind::Immediate8 => true,
        OpKind::Memory => {
            i.memory_index() == None
                && match i.memory_base() {
                    RDX => i.code() == VEX_Vbroadcastss_xmm_m32 && i.memory_displacement64() <= 12,
                    RCX => {
                        i.code() != VEX_Vbroadcastss_xmm_m32
                            && i.memory_size().size() == 16
                            && i.memory_displacement64() <= 160
                            && i.memory_displacement64() % 16 == 0
                    }
                    _ => false,
                }
        }
        _ => false,
    }) {
        return false;
    }
    match i.code() {
        VEX_Vfmadd231ps_xmm_xmm_xmmm128 => i.op2_kind() == OpKind::Memory,
        VEX_Vbroadcastss_xmm_m32
        | VEX_Vmovaps_xmm_xmmm128
        | VEX_Vmovaps_xmmm128_xmm
        | VEX_Vmulps_xmm_xmm_xmmm128
        | VEX_Vmovlhps_xmm_xmm_xmm
        | VEX_Vshufps_xmm_xmm_xmmm128_imm8 => true,
        _ => false,
    }
}

fn compile(code: &[u8], original: usize) -> Option<(Vec<u8>, usize)> {
    // At a normal x64 call the incoming stack is 8 mod 16. Eight pushes
    // and a 520-byte frame leave it aligned for every nested call.
    let mut out = vec![
        0x9c, 0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53, 0x48, 0x81, 0xec,
    ];
    out.extend(FRAME.to_le_bytes());
    let mut guards = Vec::new();
    let mut jump = |out: &mut Vec<u8>, cc| {
        out.extend([0x0f, cc]);
        guards.push(out.len());
        out.extend([0u8; 4]);
    };
    // Default rounding and masked exceptions. Handle nonstandard controls
    // in the original exception path. Reject misaligned or split records.
    out.extend([0x0f, 0xae, 0x5c, 0x24, 0x20, 0x8b, 0x44, 0x24, 0x20]); // stmxcsr, mov eax
    out.extend([0x25, 0x80, 0x7f, 0, 0, 0x3d, 0x80, 0x1f, 0, 0]);
    jump(&mut out, 0x85);
    for (r, last) in [(RCX, 4096u32 - 176), (RDX, 4096 - 16)] {
        emit(&mut out, Ins::with2(Mov_r64_rm64, RAX, r).ok()?)?;
        out.extend([0x25, 0xff, 0x0f, 0, 0, 0x3d]); // page offset
        out.extend(last.to_le_bytes());
        jump(&mut out, 0x87);
        if r == RCX {
            out.extend([0xa8, 15]);
            jump(&mut out, 0x85);
        }
    }
    for j in 4..16 {
        emit(
            &mut out,
            Ins::with2(VEX_Vmovups_ymmm256_ymm, stack(saved(j)), ymm(j)?).ok()?,
        )?;
    }
    let mut count = 0;
    let mut initialized = 0;
    let mut decoder = Decoder::new(64, code, DecoderOptions::NONE);
    loop {
        let i = decoder.decode();
        if i.code() == Retnq && i.len() == 1 && !decoder.can_decode() {
            break;
        }
        if !approved(&i) {
            return Option::None;
        }
        if initialized != 15 {
            if i.code() != VEX_Vbroadcastss_xmm_m32 {
                return Option::None;
            }
            initialized |= 1 << i.op0_register().number();
        }
        if i.code() == VEX_Vfmadd231ps_xmm_xmm_xmmm128 {
            emit_fused(&mut out, &i)?;
            count += 1;
        } else {
            // The checked instruction has no implicit stack use or
            // position-dependent operand. Keep its exact original width.
            out.extend_from_slice(&code[i.ip() as usize..i.next_ip() as usize]);
        }
    }
    if count == 0 || initialized != 15 {
        return Option::None;
    }
    for j in 4..16 {
        emit(
            &mut out,
            Ins::with2(VEX_Vmovups_ymm_ymmm256, ymm(j)?, stack(saved(j))).ok()?,
        )?;
    }
    restore(&mut out);
    out.push(0xc3);
    for offset in guards {
        let disp = i32::try_from(out.len().checked_sub(offset + 4)?).ok()?;
        out[offset..offset + 4].copy_from_slice(&disp.to_le_bytes());
    }
    restore(&mut out);
    out.extend([0xff, 0x25, 0, 0, 0, 0]); // jmp [rip] to the unmodified leaf
    out.extend(original.to_le_bytes());
    (out.len() <= 4096).then_some((out, count))
}

// SAFETY: the unstarted caller is the audited Win64 call site. The
// original leaf and its data pointers stay live while either path runs.
pub(super) unsafe fn publish(near: usize, out: &[u8]) -> Option<usize> {
    let addr = crate::near_data(near, out.len()).ok()?;
    let mut old = 0;
    // SAFETY: dedicated writable page. Publish only once it is RX and
    // Windows has flushed the complete generated instruction stream.
    unsafe {
        std::ptr::copy_nonoverlapping(out.as_ptr(), addr as *mut u8, out.len());
        if VirtualProtect(addr as *const _, out.len(), PAGE_EXECUTE_READ, &mut old) == 0
            || FlushInstructionCache(GetCurrentProcess(), addr as *const _, out.len()) == 0
        {
            return Option::None;
        }
    }
    Some(addr)
}

/// # Safety
/// Caller owns the approved, unstarted image, with the original code
/// verified against its live mapping. Calls use the Windows x64 ABI.
pub(super) unsafe fn install(
    base: usize,
    p: &PreparedImage,
    start: u32,
    code: &[u8],
    calls: [u32; 2],
) -> usize {
    let Some((out, 7)) = compile(code, base + start as usize) else {
        return 0;
    };
    let mut originals = [[0u8; 5]; 2];
    for (&ip, old) in calls.iter().zip(&mut originals) {
        let Some(off) = p.info.rva_to_file_offset(ip) else {
            return 0;
        };
        if read_checked((base + ip as usize) as u64, old).is_none()
            || p.bytes.get(off as usize..off as usize + 5) != Some(old.as_slice())
        {
            return 0;
        }
        let ins = Decoder::with_ip(64, old, ip.into(), DecoderOptions::NONE).decode();
        if !ins.is_call_near() || ins.near_branch_target() != u64::from(start) {
            return 0;
        }
    }
    // SAFETY: both checked calls use the original leaf's ABI.
    let Some(dst) = (unsafe { publish(base + start as usize, &out) }) else {
        return 0;
    };
    let mut installed = 0;
    for (ip, old) in calls.into_iter().zip(originals) {
        // SAFETY: immutable call bytes verified again by call_site.
        if unsafe { crate::call_site(base + ip as usize, &old, dst) }.is_ok() {
            installed += 1
        }
    }
    installed
}

#[cfg(test)]
#[path = "packed_tests.rs"]
pub(super) mod tests;
