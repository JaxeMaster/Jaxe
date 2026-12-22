//! ABI v1.6 `keyboard`: what the player's layout types for a key, a key's scan code, and the
//! title window's state.

use jaxe_mod::input::{MOD_ALT, MOD_CTRL, MOD_SHIFT};
use jaxe_mod::keyboard::{KeyboardApi, WINDOW_FOCUSED, WINDOW_VISIBLE};

pub(super) fn api(ctx: usize) -> KeyboardApi {
    KeyboardApi { ctx, key_text: key_text_ffi, scan_code: scan_code_ffi, window_state: window_state_ffi }
}

/// `MapVirtualKey(vk, MAPVK_VK_TO_VSC_EX)`: the title's own scan codes, plus the left key's for
/// the either-side Shift, Ctrl and Alt keys, as Windows answers for them.
pub(crate) fn scan_code(vk: u8) -> u32 {
    match vk {
        0x10 => 0x2A,
        0x11 => 0x1D,
        0x12 => 0x38,
        _ => jaxe_win32::keys::scan_code(vk),
    }
}

/// `WINDOW_*` from whether the window has focus and is shown. Neither display server tells
/// Jaxe when the window is covered, so occlusion is never known.
pub(crate) fn window_state(focused: bool, shown: bool) -> u32 {
    (if focused { WINDOW_FOCUSED } else { 0 }) | if shown { WINDOW_VISIBLE } else { 0 }
}

/// Copies `text` into `out` (at most `cap` bytes) and answers its full length.
///
/// # Safety
/// `out` is null or writable for `cap` bytes.
unsafe fn copy_text(text: &str, out: *mut u8, cap: usize) -> usize {
    if cap > 0 {
        if out.is_null() {
            return 0;
        }
        let n = text.len().min(cap);
        // SAFETY: the caller's contract; `n <= cap`.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out, n) };
    }
    text.len()
}

unsafe extern "C" fn key_text_ffi(_ctx: usize, vk: u8, modifiers: u8, out: *mut u8, cap: usize) -> usize {
    let text = jaxe_win32::window::key_text_with(
        vk,
        modifiers & MOD_SHIFT != 0,
        modifiers & MOD_CTRL != 0,
        modifiers & MOD_ALT != 0,
    );
    // SAFETY: the mod lends `cap` writable bytes at `out`.
    unsafe { copy_text(&text, out, cap) }
}

unsafe extern "C" fn scan_code_ffi(_ctx: usize, vk: u8) -> u32 {
    scan_code(vk)
}

unsafe extern "C" fn window_state_ffi(_ctx: usize) -> u32 {
    window_state(super::input::state().window_focused(), jaxe_win32::window::title_shown())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jaxe_mod::keyboard::{WINDOW_OCCLUDED, WINDOW_OCCLUSION_KNOWN};

    #[test]
    fn scan_codes_follow_map_virtual_key_vsc_ex() {
        for (vk, want) in [
            (b'A', 0x1E),
            (b'1', 0x02),
            (0x10, 0x2A),
            (0x11, 0x1D),
            (0x12, 0x38),
            (0xA0, 0x2A),
            (0xA1, 0x36),
            (0xA3, 0xE01D),
            (0xA5, 0xE038),
            (0x26, 0xE048),
            (0x2E, 0xE053),
            (0x00, 0),
            (0xFF, 0),
        ] {
            assert_eq!(scan_code(vk), want, "vk {vk:#x}");
        }
    }

    #[test]
    fn window_state_never_claims_to_know_occlusion() {
        for (focused, shown, want) in [
            (false, false, 0),
            (true, false, WINDOW_FOCUSED),
            (false, true, WINDOW_VISIBLE),
            (true, true, WINDOW_FOCUSED | WINDOW_VISIBLE),
        ] {
            let state = window_state(focused, shown);
            assert_eq!(state, want);
            assert_eq!(state & (WINDOW_OCCLUDED | WINDOW_OCCLUSION_KNOWN), 0);
        }
    }

    #[test]
    fn key_text_reports_the_full_length_and_writes_at_most_cap_bytes() {
        let mut buf = [0xAAu8; 4];
        // "€" is three bytes; two fit.
        assert_eq!(unsafe { copy_text("€", buf.as_mut_ptr(), 2) }, 3);
        assert_eq!(buf, [0xE2, 0x82, 0xAA, 0xAA]);
        assert_eq!(unsafe { copy_text("€", std::ptr::null_mut(), 0) }, 3, "asking the length");
        assert_eq!(unsafe { copy_text("€", std::ptr::null_mut(), 4) }, 0, "no buffer behind cap");
        assert_eq!(unsafe { copy_text("", buf.as_mut_ptr(), 4) }, 0);
    }
}
