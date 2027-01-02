//! AVX-era execution only. The Windows exception record supplies the
//! original inputs. Commit the destination only after validating the form,
//! the registered image, all inputs, and the OS context.
use super::{CF, OF, ZF, bmi, gpr, query};
use iced_x86::{
    CpuidFeature, Decoder, DecoderOptions, EncodingKind, Instruction, Mnemonic, OpKind, Register,
};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_RECORD, ReadProcessMemory, WriteProcessMemory,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD,
    PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub(crate) mod bmi_native;
mod counts;
mod direct_fma;
mod fma_native;
mod fp;
pub(crate) mod functions;
mod half;
mod integer;
mod memory;
mod native;
mod packed;
pub(crate) mod startup;
mod vector;
pub(crate) mod vector_native;
mod wide;
pub(crate) use counts::{prepare_legacy, register, unmapped};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Missing {
    bmi: bmi::Missing,
    fma: bool,
    f16c: bool,
    movbe: bool,
    adx: bool,
    lzcnt: bool,
    tzcnt: bool,
}
static CHOSEN: OnceLock<Option<Missing>> = OnceLock::new();
static ACTIVE: OnceLock<Missing> = OnceLock::new();
pub(super) static HANDLED: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, Default)]
struct Host {
    avx: bool,
    avx2: bool,
    sse42: bool,
    bmi1: bool,
    bmi2: bool,
    fma: bool,
    f16c: bool,
    movbe: bool,
    adx: bool,
    lzcnt: bool,
}

impl Host {
    fn detect() -> Self {
        Self {
            avx: std::is_x86_feature_detected!("avx"),
            avx2: std::is_x86_feature_detected!("avx2"),
            sse42: std::is_x86_feature_detected!("sse4.2"),
            bmi1: std::is_x86_feature_detected!("bmi1"),
            bmi2: std::is_x86_feature_detected!("bmi2"),
            fma: std::is_x86_feature_detected!("fma"),
            f16c: std::is_x86_feature_detected!("f16c"),
            movbe: std::is_x86_feature_detected!("movbe"),
            adx: std::is_x86_feature_detected!("adx"),
            lzcnt: std::is_x86_feature_detected!("lzcnt"),
        }
    }

    fn automatic(self, avx: Option<&str>, bmi: Option<&str>) -> Option<Missing> {
        if self.avx2 || !self.avx || !self.sse42 || avx.map(str::trim) == Some("0") {
            return None;
        }
        let integer = bmi.map(str::trim) != Some("0");
        Some(Missing {
            bmi: bmi::Missing {
                bmi1: integer && !self.bmi1,
                bmi2: integer && !self.bmi2,
            },
            fma: !self.fma,
            f16c: !self.f16c,
            movbe: !self.movbe,
            adx: !self.adx,
            lzcnt: !self.lzcnt,
            tzcnt: !self.bmi1,
        })
    }
}

/// Called only on the execution path, before mapping. Use the same decision
/// for image preparation, handler installation and late-loaded title DLLs.
pub fn select_legacy_cpu() {
    select(Host::detect());
    if selected() {
        let translation = legacy_translation_enabled();
        let wide_fma = translation
            && CHOSEN.get().is_some_and(|m| m.is_some_and(|m| m.fma))
            && wide::enabled();
        tracing::info!(translation, wide_fma, "legacy AVX translation settings");
    }
}

fn select(host: Host) {
    CHOSEN.get_or_init(|| {
        let missing = host.automatic(
            std::env::var("JAXE_LEGACY_AVX").ok().as_deref(),
            std::env::var("JAXE_LEGACY_BMI").ok().as_deref(),
        )?;
        tracing::info!(?missing, "legacy AVX compatibility selected");
        Some(missing)
    });
}

pub(crate) fn selected() -> bool {
    matches!(CHOSEN.get(), Some(Some(_)))
}

/// Enable translation only after the normal CPU selector chose the AVX1 fallback.
/// Read the environment during setup, never from exception dispatch.
pub fn legacy_translation_enabled() -> bool {
    static TRIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    selected()
        && *TRIAL
            .get_or_init(|| !std::env::var("JAXE_LEGACY_TRANSLATION").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn activate() {
    if let Some(&Some(m)) = CHOSEN.get() {
        crate::threads::enable_legacy_bmi(m.bmi);
        let _ = ACTIVE.set(m);
    }
}

fn address(c: &mut CONTEXT, ins: &Instruction, i: u32) -> Option<u64> {
    ins.virtual_address(i, 0, |r, _, _| match r {
        Register::DS | Register::ES | Register::SS | Register::CS => Some(0),
        _ => Some(*gpr(c, bmi::reg(r)?)?),
    })
}

fn accessible(at: u64, len: usize, write: bool) -> bool {
    let Some(p) = query(at) else { return false };
    if p.State != MEM_COMMIT
        || p.Protect & PAGE_GUARD != 0
        || len == 0
        || len > 32
        || !(at as usize)
            .checked_sub(p.BaseAddress as usize)
            .and_then(|v| v.checked_add(len))
            .is_some_and(|v| v <= p.RegionSize)
    {
        return false;
    }
    match p.Protect & 255 {
        PAGE_READWRITE | PAGE_WRITECOPY => true,
        PAGE_READONLY | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY => {
            !write
        }
        _ => false,
    }
}
fn read(at: u64, buf: &mut [u8]) -> Option<()> {
    if !bmi::resident_read(at, buf.len()) && !accessible(at, buf.len(), false) {
        return None;
    }
    read_checked(at, buf)
}

// The caller has already checked the complete range and current protection.
// Windows also checks the actual copy, including a concurrent unmap.
fn read_checked(at: u64, buf: &mut [u8]) -> Option<()> {
    let mut n = 0;
    // SAFETY: bounded destination, OS checks the source in this process.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            at as *const _,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut n,
        )
    };
    (ok != 0 && n == buf.len()).then_some(())
}
fn store(at: u64, buf: &[u8]) -> Option<()> {
    if !accessible(at, buf.len(), true) {
        return None;
    }
    let mut n = 0;
    // SAFETY: the target must already be writable non-executable data in
    // this process. No protection changes. Source length is the store size.
    let ok = unsafe {
        WriteProcessMemory(
            GetCurrentProcess(),
            at as *mut _,
            buf.as_ptr().cast(),
            buf.len(),
            &mut n,
        )
    };
    (ok != 0 && n == buf.len()).then_some(())
}

fn reg(c: &mut CONTEXT, r: Register) -> Option<&mut u64> {
    if !(r.is_gpr16() || r.is_gpr32() || r.is_gpr64()) {
        return None;
    }
    gpr(c, r.number())
}
fn scalar(c: &mut CONTEXT, ins: &Instruction) -> Option<()> {
    use Mnemonic::*;
    let kind = ins.mnemonic();
    let dst = ins.op0_register();
    let len = if ins.op0_kind() == OpKind::Memory {
        ins.op1_register().size()
    } else {
        dst.size()
    };
    if !matches!(len, 2 | 4 | 8) {
        return None;
    }
    if ins.op0_kind() == OpKind::Memory {
        if kind != Movbe {
            return None;
        }
        let at = address(c, ins, 0)?;
        let bytes = reg(c, ins.op1_register())?.to_be_bytes();
        return store(at, &bytes[8 - len..]);
    }
    let bits = len as u32 * 8;
    let mask = u64::MAX >> (64 - bits);
    let src = match ins.op1_kind() {
        OpKind::Register => *reg(c, ins.op1_register())? & mask,
        OpKind::Memory => {
            let mut word = [0; 8];
            read(address(c, ins, 1)?, &mut word[..len])?;
            u64::from_le_bytes(word)
        }
        _ => return None,
    };
    let old = *reg(c, dst)?;
    let result = match kind {
        Movbe => src.swap_bytes() >> (64 - bits),
        Adcx | Adox => {
            let flag = if kind == Adcx { CF } else { OF };
            let sum = (old & mask) as u128 + src as u128 + u128::from(c.EFlags & flag != 0);
            c.EFlags = (c.EFlags & !flag) | (flag * u32::from(sum > mask as u128));
            sum as u64 & mask
        }
        Tzcnt | Lzcnt => {
            let n = if kind == Tzcnt {
                src.trailing_zeros().min(bits)
            } else {
                src.leading_zeros() - (64 - bits)
            };
            c.EFlags =
                (c.EFlags & !(CF | ZF)) | (CF * u32::from(src == 0)) | (ZF * u32::from(n == 0));
            u64::from(n)
        }
        _ => return None,
    };
    *reg(c, dst)? = if len == 2 {
        (old & !mask) | result
    } else {
        result
    };
    Some(())
}

fn eligible(ins: &Instruction, missing: Missing) -> bool {
    use CpuidFeature::*;
    match ins.cpuid_features() {
        [AVX2] => ins.encoding() == EncodingKind::VEX,
        [FMA] => missing.fma && ins.encoding() == EncodingKind::VEX,
        [F16C] => missing.f16c && ins.encoding() == EncodingKind::VEX,
        [MOVBE] => missing.movbe,
        [ADX] => missing.adx,
        _ => false,
    }
}

// SAFETY: called only with the OS-supplied exception context, including its
// extended-state storage if the corresponding context flag is present.
#[cold]
#[inline(never)]
pub(super) unsafe fn resume(
    ctx: &mut CONTEXT,
    fault: &EXCEPTION_RECORD,
    mut ins: Instruction,
) -> bool {
    let Some(&missing) = ACTIVE.get() else {
        return false;
    };
    if fault.ExceptionCode != windows_sys::Win32::Foundation::EXCEPTION_ILLEGAL_INSTRUCTION
        || fault.ExceptionFlags != 0
        || fault.ExceptionAddress as u64 != ctx.Rip
    {
        return false;
    }
    let ip = ctx.Rip;
    if ins.ip() != ip {
        return false;
    }
    let marker = ins.mnemonic() == Mnemonic::Ud2;
    if !marker && !eligible(&ins, missing) {
        return false;
    }
    // SAFETY: this thread's error slot only.
    let error = unsafe { GetLastError() };
    let result = (|| {
        if marker {
            ins = counts::original(ip)?;
        } else if !bmi::title_code(ip, ins.len()) {
            return None;
        }
        if ins.encoding() == EncodingKind::VEX {
            // SAFETY: same exception context as the caller.
            unsafe { vector::execute(ctx, &ins) }?;
        } else {
            scalar(ctx, &ins)?;
        }
        ctx.Rip = ins.next_ip();
        Some(())
    })();
    // SAFETY: restore the faulting thread's error slot on either result.
    unsafe { SetLastError(error) };
    if result.is_some() {
        HANDLED.fetch_add(1, Ordering::Relaxed);
    }
    result.is_some()
}

#[cfg(test)]
mod checks;
