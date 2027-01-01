//! Repairs in the title's worker threads.
//!
//! A helper that comes late: a thread shares its work on moving bodies with
//! helpers and works on it too. Its own work can end the sharing and take away
//! what is shared before a helper has begun, which then reads through null and
//! ends the title (title+0x4BAE4FB). A helper that finds the work over leaves
//! right behind that read, and one that finds it gone now does too.
//!
//! After larp #1671 (8644d761, gamingwithhomie), from WingVIn, both
//! GPL-3.0-or-later.

/// mov eax, [rdi+170h]: which work is shared now. Then cmp eax, r14d (the
/// work this helper came for); jne to the way out, which reads neither again.
const SHARED: usize = 0x4BA_E4FB;
const SHARED_READ: [u8; 6] = [0x8B, 0x87, 0x70, 0x01, 0x00, 0x00];
/// test rdi, rdi; jz +7; the read; ret; lea eax, [r14+1]; ret
const SHARED_OR_OVER: [u8; 17] = [
    0x48, 0x85, 0xFF, 0x74, 0x07, 0x8B, 0x87, 0x70, 0x01, 0x00, 0x00, 0xC3, 0x41, 0x8D, 0x46, 0x01,
    0xC3,
];

/// Installs them in the image at `base`; false if the title keeps any code of
/// its own there. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) -> bool {
    if blake3_hex != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return false;
    }
    // SAFETY: the address is for this exact image, whose bytes are compared
    // first; no branch enters them but at their first, the flags are set anew
    // right after, and no title code runs yet.
    let late = unsafe { jaxe_loader::call_stub(base + SHARED, &SHARED_READ, &SHARED_OR_OVER) };
    if let Err(e) = &late {
        tracing::warn!("hook: a helper that comes late ends the title: {e}");
    }
    late.is_ok()
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };

    use super::*;

    const SIZE: usize = 0x4DA_0000;

    fn reserve() -> usize {
        // SAFETY: memory of the test's own.
        let base =
            unsafe { VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE, PAGE_NOACCESS) } as usize;
        assert_ne!(base, 0);
        base
    }

    fn place(base: usize, at: usize, code: &[u8]) {
        assert!(at + code.len() <= SIZE);
        // SAFETY: inside the test's reservation.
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
    }

    /// The title's read and test, over work that is this helper's, another's
    /// and gone.
    #[test]
    fn a_helper_leaves_when_the_shared_work_is_over_or_gone() {
        let base = reserve();
        // push rdi; push r14; mov rdi, rcx; mov r14d, edx
        place(
            base,
            SHARED - 9,
            &[0x57, 0x41, 0x56, 0x48, 0x89, 0xCF, 0x41, 0x89, 0xD6],
        );
        place(base, SHARED, &SHARED_READ);
        // cmp eax, r14d; setne al; movzx eax, al; pop r14; pop rdi; ret
        place(
            base,
            SHARED + 6,
            &[
                0x44, 0x39, 0xF0, 0x0F, 0x95, 0xC0, 0x0F, 0xB6, 0xC0, 0x41, 0x5E, 0x5F, 0xC3,
            ],
        );
        let mut shared = [0u32; 0x174 / 4];
        shared[0x170 / 4] = 7;
        // SAFETY: the function placed above; it keeps the registers it must.
        let leaves: extern "system" fn(*const u32, u32) -> u32 =
            unsafe { std::mem::transmute(base + SHARED - 9) };

        assert!(!install("another build", base));
        assert_eq!(leaves(shared.as_ptr(), 7), 0);
        assert!(install(jaxe_game::KNOWN_BUILDS[0].blake3, base));
        assert_eq!(leaves(shared.as_ptr(), 7), 0, "the work goes on");
        assert_eq!(leaves(shared.as_ptr(), 8), 1, "other work");
        for came_for in [0, 7, u32::MAX] {
            assert_eq!(leaves(std::ptr::null(), came_for), 1, "gone: {came_for}");
        }
        // SAFETY: reserved above; none of the code runs any more.
        unsafe { VirtualFree(base as _, 0, MEM_RELEASE) };
    }
}
