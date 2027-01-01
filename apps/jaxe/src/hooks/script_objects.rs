//! The scripts' objects are collected until none has anything left to do as a
//! session ends (a save is loaded, or the game is left).
//!
//! The title takes the scripts down there, collects their objects once, and
//! ends itself (title+0x3DDE8AD) if one of their pools still has one. An
//! object with something to do at its end keeps what it names until the next
//! collection. The collection says whether there was such an object, and nine
//! of the title's sixteen calls repeat it for that; this one does not look.
//!
//! After larp #1631 (ce219ef2, gamingwithhomie, GPL-3.0-or-later), which
//! follows PengVIn's and Mandy's guards (GPL-3.0-or-later).

use std::sync::atomic::{AtomicUsize, Ordering};

/// The call as the session ends, and the collection it names, `fn() -> bool`.
const ENDS: usize = 0x29D_FB69;
const ENDS_CALL: [u8; 5] = [0xE8, 0xB2, 0x70, 0x66, 0x01];
const COLLECT: usize = 0x404_6C20;
/// Objects that make others at their end could go on without end.
const MOST: u32 = 64;

/// The collection's address in the mapped title.
static TITLE: AtomicUsize = AtomicUsize::new(0);

/// Installs it in the image at `base`; false if the title keeps its own
/// call. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) -> bool {
    if blake3_hex != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return false;
    }
    TITLE.store(base + COLLECT, Ordering::Relaxed);
    // SAFETY: the addresses are for this exact image; the call's bytes, which
    // name the collection, are compared first, the hook has its signature,
    // and no title code runs yet.
    match unsafe { jaxe_loader::call_site(base + ENDS, &ENDS_CALL, collect as *const () as usize) }
    {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("hook: script objects left as a session ends end the title: {e}");
            false
        }
    }
}

extern "system" fn collect() -> bool {
    // SAFETY: the title's function, where the title calls it; set before the
    // call was changed.
    let once: extern "system" fn() -> u8 =
        unsafe { std::mem::transmute(TITLE.load(Ordering::Relaxed)) };
    let left = (0..MOST).all(|_| once() != 0);
    if left {
        tracing::warn!(
            "script objects: some still had something to do after {MOST} collections as the session ended"
        );
    }
    left
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };

    use super::*;

    /// The title's call, over a collection that has something to do a given
    /// number of times.
    #[test]
    fn a_session_ends_with_nothing_left_to_collect() {
        const SIZE: usize = 0x404_7000;
        // SAFETY: memory and code of the test's own.
        let base =
            unsafe { VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE, PAGE_NOACCESS) } as usize;
        assert_ne!(base, 0);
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
        let left: *mut i32 = Box::into_raw(Box::new(0));
        // mov rax, left; dec dword [rax]; setns al; ret
        let mut code = vec![0x48, 0xB8];
        code.extend((left as u64).to_le_bytes());
        code.extend([0xFF, 0x08, 0x0F, 0x99, 0xC0, 0xC3]);
        place(COLLECT, &code);
        // sub rsp, 28h; the title's call; add rsp, 28h; ret
        let mut code = vec![0x48, 0x83, 0xEC, 0x28];
        code.extend(ENDS_CALL);
        code.extend([0x48, 0x83, 0xC4, 0x28, 0xC3]);
        place(ENDS - 4, &code);
        // How often it collects if `busy` collections have something to do.
        let collected = |busy: i32| {
            // SAFETY: the code placed above, and the count it goes by.
            unsafe {
                left.write_volatile(busy);
                let ends: extern "system" fn() = std::mem::transmute(base + ENDS - 4);
                ends();
                busy - left.read_volatile()
            }
        };

        assert!(!install("another build", base));
        assert_eq!(collected(2), 1, "the title's own call looks once");
        assert!(install(jaxe_game::KNOWN_BUILDS[0].blake3, base));
        assert_eq!(collected(0), 1);
        assert_eq!(collected(2), 3);
        assert_eq!(collected(i32::MAX), MOST as i32);
        // SAFETY: reserved and boxed above; none of the code runs any more.
        unsafe {
            VirtualFree(base as _, 0, MEM_RELEASE);
            drop(Box::from_raw(left));
        }
    }
}
