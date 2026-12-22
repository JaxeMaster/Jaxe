//! The title draws glass a second time, after its water, when the camera is under water. The
//! set-up of that pass binds the quarter-size copy of the scene the title makes for it, then
//! tests the pass type and binds its black default over the copy. The glass then leaves what is
//! behind it times one minus its alpha: black where the alpha is 1 (#2158). Nothing else in the
//! title samples that copy.
//!
//! The pass type's test is replaced by one that also reads the set-up's flag asking for the
//! quarter-size copy, which only this pass sets: with it set the copy stays bound.

use jaxe_game::hooks::GlassScene;
use jaxe_loader::detour::{DetourError, patch};

/// `lea eax, [rsi-0xB]; and al, 0xDF; or al, dil`: zero, for the `je` after it, when the pass type
/// in esi is 0xB or 0x2B and the flag in dil is clear. Only al is tested: the set-up's five callers
/// pass 0xB, 0xC, 0xE and 0x2B.
const KEEP: [u8; 8] = [0x8D, 0x46, 0xF5, 0x24, 0xDF, 0x40, 0x08, 0xF8];

/// # Safety
/// The retail image at `base` has passed the hook table checks and no title thread is running.
pub unsafe fn place(base: usize, hook: GlassScene) -> Result<(), DetourError> {
    // SAFETY: the checked bytes are three whole instructions no branch lands inside, and `KEEP`
    // is as long, writes only eax as they do and leaves the flags for the `je` after them.
    unsafe { patch(base + hook.default_test, hook.default_test_code, &KEEP) }
}

#[cfg(test)]
mod tests {
    use super::KEEP;

    /// `mov eax, esi; or eax, 0x20; cmp eax, 0x2B`.
    const TITLE: [u8; 8] = [0x89, 0xF0, 0x83, 0xC8, 0x20, 0x83, 0xF8, 0x2B];

    /// A test of the set-up, callable: the pass type goes in esi and the flag in dil, as the
    /// set-up holds them, and the answer is whether the `je` after the test would be taken.
    struct Test(usize);

    impl Test {
        fn of(test: &[u8; 8]) -> Self {
            // push rsi; push rdi; mov esi, ecx; mov edi, edx; the test; sete al; pop rdi; pop rsi; ret
            let mut code = vec![0x56, 0x57, 0x89, 0xCE, 0x89, 0xD7];
            code.extend_from_slice(test);
            code.extend_from_slice(&[0x0F, 0x94, 0xC0, 0x5F, 0x5E, 0xC3]);
            // SAFETY: a fresh private page, filled before it turns executable.
            unsafe {
                let page = libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                );
                assert_ne!(page, libc::MAP_FAILED);
                std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast::<u8>(), code.len());
                assert_eq!(
                    libc::mprotect(page, 4096, libc::PROT_READ | libc::PROT_EXEC),
                    0
                );
                Self(page as usize)
            }
        }

        /// The pass types below 0x100 that get the defaults. The set-up's caller writes only the
        /// flag's low byte, so the rest of the register holds anything.
        fn defaulted(&self, flag: bool) -> Vec<u32> {
            // SAFETY: the page holds a whole win64 function of two integer arguments.
            let taken =
                unsafe { std::mem::transmute::<usize, extern "win64" fn(u32, u32) -> u8>(self.0) };
            (0..0x100)
                .filter(|&pass| taken(pass, 0xA5A5_A500 | u32::from(flag)) != 0)
                .collect()
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            // SAFETY: the page mapped in `of`, no longer called.
            unsafe { libc::munmap(self.0 as *mut libc::c_void, 4096) };
        }
    }

    #[test]
    fn only_a_set_up_that_asks_for_the_quarter_copy_keeps_it() {
        let (title, keep) = (Test::of(&TITLE), Test::of(&KEEP));

        assert_eq!(title.defaulted(false), [0x0B, 0x2B]);
        assert_eq!(
            title.defaulted(true),
            [0x0B, 0x2B],
            "the game's test does not read the flag"
        );
        assert_eq!(
            keep.defaulted(false),
            [0x0B, 0x2B],
            "without the flag, as the game"
        );
        assert_eq!(
            keep.defaulted(true),
            [0u32; 0],
            "with the flag, the copy stays bound"
        );
    }
}
