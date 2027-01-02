//! A VirtualQuery walk can extend from the fault to the end of a large
//! executable section. Ask for allocation identity and the resident page's
//! protection instead. Never retain a mapping or permission across faults.
use super::{BASES, Ordering, query};
use crate::console_insn::{PAGE, legacy::startup};
use std::ffi::c_void;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, MemoryRegionInfo, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, WIN32_MEMORY_INFORMATION_CLASS,
    WIN32_MEMORY_REGION_INFORMATION,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

type RegionQuery = unsafe extern "system" fn(
    HANDLE,
    *const c_void,
    WIN32_MEMORY_INFORMATION_CLASS,
    *mut c_void,
    usize,
    *mut usize,
) -> windows_sys::core::BOOL;

static REGION: OnceLock<Option<RegionQuery>> = OnceLock::new();
static EXACT_LENGTH: OnceLock<bool> = OnceLock::new();
static DATA: OnceLock<bool> = OnceLock::new();

// Resolve before dispatch. Older Windows and compatibility layers may lack
// this API. Do not introduce a mandatory import for native CPU launches.
pub(super) fn initialize() {
    if !crate::legacy_translation_enabled() {
        return;
    }
    DATA.get_or_init(|| {
        crate::console_insn::legacy::selected() && crate::console_insn::legacy::functions::enabled()
    });
    // Resolve the setting before exception dispatch, alongside the API.
    EXACT_LENGTH.get_or_init(|| {
        DATA.get() == Some(&true) && crate::console_insn::legacy::functions::loops()
    });
    REGION.get_or_init(|| {
        if std::env::var("JAXE_LEGACY_PAGE_QUERY").is_ok_and(|s| s.trim() == "0") {
            return None;
        }
        // SAFETY: kernelbase is a process-lifetime system module. This is
        // the QueryVirtualMemoryInformation signature from memoryapi.h.
        unsafe {
            let module = GetModuleHandleA(c"kernelbase.dll".as_ptr().cast());
            if module.is_null() {
                return None;
            }
            let proc = GetProcAddress(module, c"QueryVirtualMemoryInformation".as_ptr().cast())?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                RegionQuery,
            >(proc))
        }
    });
}

#[derive(Clone, Copy)]
pub(in crate::console_insn) struct Code {
    pub(in crate::console_insn) base: usize,
    pub(in crate::console_insn) remaining: usize,
}

#[cfg(test)]
pub(in crate::console_insn) fn page_query_available() -> bool {
    matches!(REGION.get(), Some(Some(_)))
}

fn executable(protect: u32) -> bool {
    protect & PAGE_GUARD == 0
        && matches!(
            protect & 0xff,
            PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
        )
}

// Unlike code identity, a data read needs only a current readable page.
// Limit this shortcut to a single resident page. Keep the actual copy in
// ReadProcessMemory and fall back for split, guarded or nonresident reads.
pub(in crate::console_insn) fn resident_read(at: u64, len: usize) -> bool {
    if DATA.get() != Some(&true)
        || !matches!(REGION.get(), Some(Some(_)))
        || len == 0
        || len > 32
        || len as u64 > PAGE - (at & (PAGE - 1))
    {
        return false;
    }
    let mut page = PSAPI_WORKING_SET_EX_INFORMATION {
        VirtualAddress: at as *mut _,
        ..Default::default()
    };
    // SAFETY: ask Windows for just this page's live flags in a local buffer.
    unsafe {
        if K32QueryWorkingSetEx(
            GetCurrentProcess(),
            (&raw mut page).cast(),
            size_of_val(&page) as u32,
        ) == 0
        {
            return false;
        }
        let flags = page.VirtualAttributes.Flags;
        let protect = ((flags >> 4) & 0x7ff) as u32;
        flags & 1 != 0
            && protect & PAGE_GUARD == 0
            && matches!(
                protect & 0xff,
                super::PAGE_READONLY
                    | super::PAGE_READWRITE
                    | super::PAGE_WRITECOPY
                    | PAGE_EXECUTE_READ
                    | PAGE_EXECUTE_READWRITE
                    | PAGE_EXECUTE_WRITECOPY
            )
    }
}

fn resident(ip: u64, length: usize) -> Option<Code> {
    let region = (*REGION.get()?)?;
    let remaining = (PAGE - (ip & (PAGE - 1))) as usize;
    // A complete decoded operation can end exactly at the page boundary.
    // Marker callers still request 15 bytes because the decoded UD2 is
    // shorter than the operation it replaced.
    let required = if EXACT_LENGTH.get() == Some(&true) {
        length
    } else {
        15
    };
    if remaining < required {
        return None;
    }
    let mut allocation = WIN32_MEMORY_REGION_INFORMATION::default();
    let mut returned = 0;
    let mut page = PSAPI_WORKING_SET_EX_INFORMATION {
        VirtualAddress: ip as *mut _,
        ..Default::default()
    };
    // SAFETY: both calls query the current process into stack-owned, sized
    // Windows structures. Neither dereferences the candidate address here.
    unsafe {
        let process = GetCurrentProcess();
        if region(
            process,
            ip as *const _,
            MemoryRegionInfo,
            (&raw mut allocation).cast(),
            size_of_val(&allocation),
            &mut returned,
        ) == 0
            || returned != size_of_val(&allocation)
            // WIN32_MEMORY_REGION_INFORMATION.MappedImage is bit 2.
            || allocation.Anonymous.Flags & (1 << 2) == 0
        {
            return None;
        }
        let base = allocation.AllocationBase as usize;
        let offset = (ip as usize).checked_sub(base)?;
        if allocation.RegionSize.checked_sub(offset)? < remaining
            || K32QueryWorkingSetEx(process, (&raw mut page).cast(), size_of_val(&page) as u32) == 0
        {
            return None;
        }
        // PSAPI_WORKING_SET_EX_BLOCK: only a valid page reports a live
        // Win32Protection (bits 4..14). AllocationProtect is insufficient.
        let flags = page.VirtualAttributes.Flags;
        if flags & 1 == 0 || !executable(((flags >> 4) & 0x7ff) as u32) {
            return None;
        }
        Some(Code { base, remaining })
    }
}

fn full(ip: u64) -> Option<Code> {
    let page = query(ip)?;
    if page.State != MEM_COMMIT || page.Type != MEM_IMAGE || !executable(page.Protect) {
        return None;
    }
    let offset = (ip as usize).checked_sub(page.BaseAddress as usize)?;
    Some(Code {
        base: page.AllocationBase as usize,
        remaining: page.RegionSize.checked_sub(offset)?,
    })
}

pub(in crate::console_insn) fn title_page(ip: u64, length: usize) -> Option<Code> {
    if !(1..=15).contains(&length) {
        return None;
    }
    let began = startup::begin_code_check();
    let bounded = resident(ip, length);
    let code = bounded.or_else(|| full(ip));
    startup::end_code_check(began, bounded.is_some());
    let code = code?;
    (code.base != 0
        && BASES
            .iter()
            .any(|slot| slot.load(Ordering::Acquire) == code.base))
    .then_some(code)
}
