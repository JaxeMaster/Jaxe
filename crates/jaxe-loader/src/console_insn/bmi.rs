//! Integer instructions with a distinct illegal-instruction fault on AVX-only
//! hosts. Operate on the saved context. Never rewrite a mapped image or take
//! ownership of a guest trap here. The legacy module separately prepares
//! count instructions whose encodings would otherwise silently fall back.

use super::{CF, EXCEPTION_RECORD, OF, SF, ZF, gpr, query};
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, ReadProcessMemory};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY,
    PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Missing {
    pub(crate) bmi1: bool,
    pub(crate) bmi2: bool,
}

pub(crate) const MAX_IMAGES: usize = 128;

// Updated under the existing image-list lock. The exception path must not
// take that lock (including on a fault during DLL startup or shutdown).
static POLICY: OnceLock<Missing> = OnceLock::new();
static BASES: [AtomicUsize; MAX_IMAGES] = [const { AtomicUsize::new(0) }; MAX_IMAGES];
pub(super) static HANDLED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn activate(features: Missing) {
    let _ = POLICY.set(features);
}

pub(crate) fn mapped(base: usize) {
    if POLICY.get().is_none() || base == 0 {
        return;
    }
    for slot in &BASES {
        if slot.load(Ordering::Relaxed) == base {
            return;
        }
    }
    if let Some(slot) = BASES.iter().find(|s| s.load(Ordering::Relaxed) == 0) {
        slot.store(base, Ordering::Release);
    }
    // A module without a slot stays outside the fallback.
}

pub(crate) fn unmapped(base: usize) {
    if POLICY.get().is_none() {
        return;
    }
    for slot in &BASES {
        if slot.load(Ordering::Relaxed) == base {
            slot.store(0, Ordering::Release);
        }
    }
}

pub(super) fn title_code(ip: u64, len: usize) -> bool {
    let Some(page) = query(ip) else { return false };
    let base = page.AllocationBase as usize;
    page.State == MEM_COMMIT
        && page.Type == MEM_IMAGE
        && base != 0
        && page.Protect & PAGE_GUARD == 0
        && matches!(
            page.Protect & 0xff,
            PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
        )
        && contained(&page, ip, len)
        && BASES
            .iter()
            .any(|slot| slot.load(Ordering::Acquire) == base)
}

fn contained(page: &super::MEMORY_BASIC_INFORMATION, at: u64, len: usize) -> bool {
    (at as usize)
        .checked_sub(page.BaseAddress as usize)
        .and_then(|offset| offset.checked_add(len))
        .is_some_and(|end| end <= page.RegionSize)
}

// An operand is always a read of four or eight bytes. No raw Rust reference
// to guest memory. Decline guard pages, split regions and partial copies.
fn read_word(at: u64, size: usize) -> Option<u64> {
    let page = query(at)?;
    if page.State != MEM_COMMIT
        || page.Protect & PAGE_GUARD != 0
        || !matches!(
            page.Protect & 0xff,
            PAGE_READONLY
                | PAGE_READWRITE
                | PAGE_WRITECOPY
                | PAGE_EXECUTE_READ
                | PAGE_EXECUTE_READWRITE
                | PAGE_EXECUTE_WRITECOPY
        )
        || !matches!(size, 4 | 8)
        || !contained(&page, at, size)
    {
        return None;
    }
    let mut word = 0u64;
    let mut copied = 0;
    // SAFETY: local process only. The destination holds eight bytes. Windows
    // verifies access to the source again even if its mapping has changed.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            at as *const _,
            (&mut word as *mut u64).cast(),
            size,
            &mut copied,
        )
    };
    (ok != 0 && copied == size).then_some(word)
}

pub(super) fn reg(reg: Register) -> Option<usize> {
    ((reg.is_gpr32() || reg.is_gpr64()) && reg.number() < 16).then(|| reg.number())
}

fn source(ctx: &mut CONTEXT, ins: &Instruction, index: u32, mask: u64) -> Option<u64> {
    let value = match ins.op_kind(index) {
        OpKind::Register => *gpr(ctx, reg(ins.op_register(index))?)?,
        OpKind::Immediate8 => u64::from(ins.immediate8()),
        OpKind::Memory => {
            // iced accounts for RIP-relative operands, address width and SIB.
            // FS/GS need thread-specific bases and are deliberately declined.
            let at = ins.virtual_address(index, 0, |r, _, _| match r {
                Register::DS | Register::SS | Register::CS | Register::ES => Some(0),
                _ => Some(*gpr(ctx, reg(r)?)?),
            })?;
            read_word(at, if mask == u64::MAX { 8 } else { 4 })?
        }
        _ => return None,
    };
    Some(value & mask)
}

fn low_bits(n: u32) -> u64 {
    1u64.checked_shl(n).unwrap_or(0).wrapping_sub(1)
}

fn parallel(a: u64, mut mask: u64, deposit: bool) -> u64 {
    let mut out = 0;
    let mut bit = 1u64;
    while mask != 0 {
        let low = mask & mask.wrapping_neg();
        let (from, to) = if deposit { (bit, low) } else { (low, bit) };
        if a & from != 0 {
            out |= to;
        }
        mask &= mask - 1;
        bit <<= 1;
    }
    out
}

// Whitelist exact VEX forms. In particular, never infer an instruction from
// just its mnemonic, a bare opcode, or a marker left at the fault address.
fn accepts(code: Code, missing: Missing) -> bool {
    use Code::*;
    match code {
        VEX_Andn_r32_r32_rm32
        | VEX_Andn_r64_r64_rm64
        | VEX_Bextr_r32_rm32_r32
        | VEX_Bextr_r64_rm64_r64
        | VEX_Blsi_r32_rm32
        | VEX_Blsi_r64_rm64
        | VEX_Blsmsk_r32_rm32
        | VEX_Blsmsk_r64_rm64
        | VEX_Blsr_r32_rm32
        | VEX_Blsr_r64_rm64 => missing.bmi1,
        VEX_Bzhi_r32_rm32_r32
        | VEX_Bzhi_r64_rm64_r64
        | VEX_Mulx_r32_r32_rm32
        | VEX_Mulx_r64_r64_rm64
        | VEX_Pdep_r32_r32_rm32
        | VEX_Pdep_r64_r64_rm64
        | VEX_Pext_r32_r32_rm32
        | VEX_Pext_r64_r64_rm64
        | VEX_Rorx_r32_rm32_imm8
        | VEX_Rorx_r64_rm64_imm8
        | VEX_Sarx_r32_rm32_r32
        | VEX_Sarx_r64_rm64_r64
        | VEX_Shlx_r32_rm32_r32
        | VEX_Shlx_r64_rm64_r64
        | VEX_Shrx_r32_rm32_r32
        | VEX_Shrx_r64_rm64_r64 => missing.bmi2,
        _ => false,
    }
}

fn apply(ctx: &mut CONTEXT, ins: &Instruction, missing: Missing) -> Option<()> {
    use Mnemonic::*;
    if !accepts(ins.code(), missing) {
        return None;
    }
    let dst = reg(ins.op0_register())?;
    let wide = ins.op0_register().is_gpr64();
    let width: u32 = if wide { 64 } else { 32 };
    let mask = low_bits(width);
    let kind = ins.mnemonic();
    // Read every operand from the unmodified context before committing any
    // output, even when RDX, the address and the destination overlap.
    let a = if kind == Mulx {
        ctx.Rdx & mask
    } else {
        source(ctx, ins, 1, mask)?
    };
    let b = if ins.op_count() == 3 {
        source(ctx, ins, 2, mask)?
    } else {
        0
    };
    let shift = (b as u32) & (width - 1);
    let mut flags = None;
    let mut low = None;
    let result = match kind {
        Andn => {
            flags = Some(false);
            !a & b
        }
        Bextr => {
            flags = Some(false);
            a.checked_shr((b & 255) as u32).unwrap_or(0) & low_bits(((b >> 8) & 255) as u32)
        }
        Blsi => {
            flags = Some(a != 0);
            a & a.wrapping_neg()
        }
        Blsmsk => {
            flags = Some(a == 0);
            a ^ a.wrapping_sub(1)
        }
        Blsr => {
            flags = Some(a == 0);
            a & a.wrapping_sub(1)
        }
        Bzhi => {
            let count = (b & 255) as u32;
            flags = Some(count >= width);
            a & low_bits(count)
        }
        Mulx => {
            let product = u128::from(a) * u128::from(b);
            low = Some((reg(ins.op1_register())?, product as u64 & mask));
            (product >> width) as u64
        }
        Pdep | Pext => parallel(a, b, kind == Pdep),
        Rorx if wide => a.rotate_right(shift),
        Rorx => u64::from((a as u32).rotate_right(shift)),
        Sarx if wide => ((a as i64) >> shift) as u64,
        Sarx => u64::from(((a as i32) >> shift) as u32),
        Shlx => a << shift,
        Shrx => a >> shift,
        _ => return None,
    } & mask;
    // The high half wins if MULX names the same destination twice. Both
    // register numbers have already been validated. Dword writes zero extend.
    if let Some((lo, value)) = low {
        *gpr(ctx, lo)? = value;
    }
    *gpr(ctx, dst)? = result;
    if let Some(carry) = flags {
        // Preserve unrelated and architecturally undefined bits.
        let defined = CF | ZF | OF | if kind == Bextr { 0 } else { SF };
        let sign = result >> (width - 1) != 0;
        let set = (CF * u32::from(carry)) | (ZF * u32::from(result == 0)) | (SF * u32::from(sign));
        ctx.EFlags = (ctx.EFlags & !defined) | (set & defined);
    }
    ctx.Rip = ins.next_ip();
    Some(())
}

// Keep the decoder and operand buffers off the normal console handler's stack.
#[cold]
#[inline(never)]
pub(super) fn resume(ctx: &mut CONTEXT, fault: &EXCEPTION_RECORD, bytes: &[u8]) -> bool {
    let Some(&missing) = POLICY.get() else {
        return false;
    };
    // Decline non-continuable exceptions, unwinding and unrelated records.
    if fault.ExceptionFlags != 0 || fault.ExceptionAddress as u64 != ctx.Rip {
        return false;
    }
    let ins = Decoder::with_ip(64, bytes, ctx.Rip, DecoderOptions::NONE).decode();
    if ins.len() != bytes.len() || !accepts(ins.code(), missing) {
        return false;
    }
    // SAFETY: preserve the calling thread's last error across memory queries.
    let error = unsafe { GetLastError() };
    let done = title_code(ctx.Rip, ins.len()) && apply(ctx, &ins, missing).is_some();
    // SAFETY: restores only this thread's saved error.
    unsafe { SetLastError(error) };
    if done {
        HANDLED.fetch_add(1, Ordering::Relaxed);
    }
    done
}

#[cfg(test)]
mod tests;
