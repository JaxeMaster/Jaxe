//! An entry of a pack that has no type in any of the title's three tables
//! (`jaxe_game::hooks::EntryTypes`): where the title reads the last table's
//! answer unchecked, it gets its own "no type" instead of a null record, if
//! what asked for the type takes that. Any other reader still ends the run
//! at the title's read, title+0x56EDAB, as before.
//!
//! The readers that take it: larp #1405 (93cc1384, gamingwithhomie,
//! GPL-3.0-or-later).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use jaxe_game::hooks::EntryTypes;

static TITLE: OnceLock<(usize, EntryTypes)> = OnceLock::new();
/// A record of the last table's whose type, at +0xE, is the title's "no type".
static NO_TYPE: [u8; 15] = [0xFF; 15];

/// Installs it in the image at `base`; false if the title keeps its own
/// call. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) -> bool {
    let Some(t) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.entry_types) else {
        return false;
    };
    if TITLE.set((base, t)).is_err() {
        return false;
    }
    // SAFETY: the table is for this exact image; the call's bytes are
    // compared first, the hook has the signature of the function it stands
    // in for, and no title code runs yet.
    match unsafe {
        jaxe_loader::call_site(
            base + t.asked.rva,
            &t.asked.bytes,
            lookup as *const () as usize,
        )
    } {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("hook: an entry of a pack with no type ends the title: {e}");
            false
        }
    }
}

/// The getter's call of its last lookup. The address the getter returns to
/// lies above its frame (28h) and two registers it saved.
#[unsafe(naked)]
extern "system" fn lookup(_pack: usize, _entry: u32) -> *const u8 {
    core::arch::naked_asm!("lea r8, [rsp + 0x40]", "jmp {of}", of = sym lookup_for)
}

/// From the getter's return address to that of the function that registers
/// an entry, if that is the reader: the first address, its frame (48h) and
/// eight registers.
const REGISTERS_FRAME: usize = 8 + 0x48 + 8 * 8;

extern "system" fn lookup_for(pack: usize, entry: u32, reader: *const usize) -> *const u8 {
    let Some((base, t)) = TITLE.get() else {
        return std::ptr::null();
    };
    // SAFETY: the function the title's call names, in the mapped image.
    let title: extern "system" fn(usize, u32) -> *const u8 =
        unsafe { std::mem::transmute(base + t.lookup) };
    let record = title(pack, entry);
    // SAFETY: this thread's stack above the getter's frame; the second read
    // is made only where the reader's frame is known to reach that far.
    let returns_to = |at| unsafe { reader.byte_add(at).read() }.wrapping_sub(*base);
    if !record.is_null()
        || !(t.readers.contains(&returns_to(0))
            || returns_to(0) == t.registers && t.walks.contains(&returns_to(REGISTERS_FRAME)))
    {
        return record;
    }
    static PASSED: AtomicU64 = AtomicU64::new(0);
    let count = PASSED.fetch_add(1, Ordering::Relaxed) + 1;
    if count.is_power_of_two() {
        tracing::warn!(
            count,
            entry,
            "an entry of a pack has no type in any of the title's tables and is passed over; a pack file or a mod of it may be damaged"
        );
    }
    NO_TYPE.as_ptr()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::Foundation::EXCEPTION_ACCESS_VIOLATION;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_POINTERS, RemoveVectoredExceptionHandler,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };

    /// What the getter gives where the title would have ended.
    const ENDED: u32 = 0xEE;
    static BASE: AtomicUsize = AtomicUsize::new(0);

    /// Goes on behind the title's unchecked read, if that is what faulted.
    unsafe extern "system" fn at_the_read(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the exception being dispatched on this thread.
        let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
        if record.ExceptionCode != EXCEPTION_ACCESS_VIOLATION
            || record.ExceptionInformation[..2] != [0, 0xE]
            || context.Rip as usize != BASE.load(Ordering::Relaxed) + 0x56_EDAB
        {
            return 0;
        }
        context.Rax = ENDED.into();
        context.Rip += 3;
        -1
    }

    /// The title's own getter, run from each of its readers over tables
    /// without the entry, and over a last table that has it.
    #[test]
    fn an_entry_without_a_type_is_passed_over_where_the_title_takes_that() {
        const SIZE: usize = 0x557_0000;
        // SAFETY: memory and code of the test's own.
        let base =
            unsafe { VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE, PAGE_NOACCESS) } as usize;
        assert_ne!(base, 0);
        BASE.store(base, Ordering::Relaxed);
        let place = |at: usize, code: &[u8]| {
            assert!(at + code.len() <= SIZE);
            // SAFETY: inside the reservation above.
            unsafe {
                let page = VirtualAlloc(
                    (base + at) as _,
                    code.len(),
                    MEM_COMMIT,
                    PAGE_EXECUTE_READWRITE,
                );
                assert!(!page.is_null());
                std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len());
            }
        };
        // A function around a call of `to` that returns to `back`.
        let calls = |back: usize, to: usize| {
            let mut code = vec![0x48, 0x83, 0xEC, 0x28, 0xE8]; // sub rsp, 28h; call
            code.extend((to.wrapping_sub(back) as u32).to_le_bytes());
            code.extend([0x48, 0x83, 0xC4, 0x28, 0xC3]); // add rsp, 28h; ret
            place(back - 9, &code);
        };
        const GETTER: usize = 0x56_ED70;
        const REGISTERS: usize = 0x258_E220;
        place(
            GETTER,
            &[
                0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x0F, 0xB7, 0xF2, 0x48, 0x89, 0xCF, 0x89, 0xF2,
                0xE8, 0x0D, 0x0D, 0x8D, 0x04, 0x48, 0x85, 0xC0, 0x74, 0x05, 0x8A, 0x40, 0x10, 0xEB,
                0x21, 0x48, 0x89, 0xF9, 0x89, 0xF2, 0xE8, 0x49, 0x9D, 0xFF, 0x04, 0x48, 0x85, 0xC0,
                0x74, 0x05, 0x8A, 0x40, 0x05, 0xEB, 0x0D, 0x48, 0x89, 0xF9, 0x89, 0xF2, 0xE8, 0x75,
                0xE4, 0x35, 0x02, 0x8A, 0x40, 0x0E, 0x0F, 0xB6, 0xC0, 0x48, 0x83, 0xC4, 0x28, 0x5F,
                0x5E, 0xC3,
            ],
        );
        // The first two lookups find nothing (xor eax, eax; ret), the last
        // one what the test passes as the pack (mov rax, rcx; ret).
        place(0x4E3_FA90, &[0x31, 0xC0, 0xC3]);
        place(0x556_8AE0, &[0x31, 0xC0, 0xC3]);
        place(0x28C_D220, &[0x48, 0x89, 0xC8, 0xC3]);
        // The frame of the title's registering function around its call.
        place(
            REGISTERS,
            &[
                0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
                0xEC, 0x48,
            ],
        );
        place(REGISTERS + 0x10, &[0x90; 0x1D]);
        let mut call = vec![0xE8];
        call.extend((GETTER.wrapping_sub(0x258_E252) as u32).to_le_bytes());
        call.extend([
            0x48, 0x83, 0xC4, 0x48, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E,
            0x41, 0x5F, 0xC3,
        ]);
        place(0x258_E24D, &call);

        // Two walks over a pack, a listing, five searches,
        // the optional type-specific reader, then registering the pack
        // itself and a reader with no established missing-type behavior.
        let take = [
            (0x1DE_F358, REGISTERS),
            (0x1DE_F3D3, REGISTERS),
            (0x258_FC01, GETTER),
            (0x56_ECF2, GETTER),
            (0x56_ED49, GETTER),
            (0x56_F212, GETTER),
            (0x56_F234, GETTER),
            (0x28C_D645, GETTER),
            (0x3E5_BACB, GETTER),
        ];
        let do_not = [(0x1DE_EAEF, REGISTERS), (0x103_38A3, GETTER)];
        for (back, to) in take.into_iter().chain(do_not) {
            calls(back, to);
        }
        let types = |back: usize| {
            // SAFETY: a function placed above; it keeps the registers it must.
            let reader: extern "system" fn(*const u8, u32) -> u32 =
                unsafe { std::mem::transmute(base + back - 9) };
            let mut record = [0u8; 15];
            record[0xE] = 0x2A;
            (reader(std::ptr::null(), 7), reader(record.as_ptr(), 7))
        };

        // SAFETY: the handler takes only the title's unchecked read.
        let handler = unsafe { AddVectoredExceptionHandler(1, Some(at_the_read)) };
        assert!(!handler.is_null());
        for (back, _) in take.into_iter().chain(do_not) {
            assert_eq!(types(back), (ENDED, 0x2A), "the title at {back:#x}");
        }
        assert!(!super::install("another build", base));
        assert_eq!(
            types(0x258_FC01),
            (ENDED, 0x2A),
            "another build is left alone"
        );
        assert!(super::install(jaxe_game::KNOWN_BUILDS[0].blake3, base));
        for (back, _) in take {
            assert_eq!(types(back), (0xFF, 0x2A), "{back:#x}");
        }
        for (back, _) in do_not {
            assert_eq!(types(back), (ENDED, 0x2A), "{back:#x} does not take it");
        }
        // SAFETY: added and reserved above; none of the code runs any more.
        unsafe {
            RemoveVectoredExceptionHandler(handler);
            VirtualFree(base as _, 0, MEM_RELEASE);
        }
    }
}
