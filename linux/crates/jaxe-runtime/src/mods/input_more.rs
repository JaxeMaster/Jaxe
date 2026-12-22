//! ABI v1.6 `input_more`: mouse buttons, pad buttons the title never sees, the pointer over the
//! whole window, and rumble. `ctx` is the mod's pinned [`input::Client`].

use std::time::{Duration, Instant};

use jaxe_mod::input::{InputMoreApi, PointerView};

use super::input::{self, Client};

/// # Safety
/// `client` must stay pinned and outlive every copy of the returned table.
pub(super) unsafe fn api(client: &Client) -> InputMoreApi {
    InputMoreApi {
        ctx: std::ptr::from_ref(client) as usize,
        mouse_buttons: mouse_buttons_ffi,
        pad_extras: pad_extras_ffi,
        pointer_view: pointer_view_ffi,
        rumble: rumble_ffi,
    }
}

// SAFETY: `ctx` is a live pinned `Client` address when non-zero.
unsafe fn client<'a>(ctx: usize) -> Option<&'a Client> {
    (ctx != 0).then(|| unsafe { &*(ctx as *const Client) })
}

unsafe extern "C" fn mouse_buttons_ffi(_ctx: usize) -> u32 {
    u32::from(input::state().mouse_buttons())
}

unsafe extern "C" fn pad_extras_ffi(_ctx: usize, slot: u32) -> u32 {
    input::state().pad_extras(slot as usize)
}

unsafe extern "C" fn pointer_view_ffi(_ctx: usize, out: *mut PointerView) -> bool {
    if out.is_null() || !out.is_aligned() {
        return false;
    }
    // SAFETY: checked non-null and aligned; the caller lends at least its `size` field.
    let size = unsafe { (&raw const (*out).size).read() };
    if size < PointerView::SIZE_V1_6 {
        return false;
    }
    let Some(view) = input::state().pointer_view() else {
        return false;
    };
    // SAFETY: checked non-null and aligned; `size` covers the whole v1.6 struct.
    unsafe {
        out.write(PointerView { size, flags: view.flags, x: view.x, y: view.y, picture: view.picture });
    }
    true
}

unsafe extern "C" fn rumble_ffi(ctx: usize, slot: u32, low: u16, high: u16, duration_ms: u32) -> bool {
    // SAFETY: the host passes the mod's pinned `Client` as `ctx`.
    let Some(client) = (unsafe { client(ctx) }) else {
        return false;
    };
    if client.is_closed() {
        return false;
    }
    client.state().rumble(
        client.owner_id(),
        slot as usize,
        (low, high),
        Duration::from_millis(u64::from(duration_ms)),
        Instant::now(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use jaxe_mod::input::{POINTER_IN_PICTURE, POINTER_IN_WINDOW};

    #[test]
    fn pointer_view_guards_null_unaligned_and_short_outputs_and_answers_with_pointer_pos() {
        let global = input::state();
        global.clear();
        let mut view = PointerView { size: 32, ..PointerView::default() };
        // Nothing known yet: false, like pointer_pos.
        assert!(!unsafe { pointer_view_ffi(0, &raw mut view) });

        let picture = [0.1, 0.0, 0.9, 1.0];
        let window = input::window_pointer(500.0, 300.0, 1000.0, 600.0, true, picture).unwrap();
        global.set_pointer(Some(((640.0, 360.0), window)));
        assert!(global.pointer_pos().is_some());

        let mut buf = [0u32; 10];
        // SAFETY: a 1-byte offset inside a 4-byte-aligned buffer is non-null and unaligned.
        let unaligned = unsafe { buf.as_mut_ptr().cast::<u8>().add(1).cast::<PointerView>() };
        assert!(!unsafe { pointer_view_ffi(0, std::ptr::null_mut()) });
        assert!(!unsafe { pointer_view_ffi(0, unaligned) });
        let mut short = PointerView { size: 31, ..PointerView::default() };
        assert!(!unsafe { pointer_view_ffi(0, &raw mut short) });
        assert_eq!(short.flags, 0, "a short answer is left untouched");

        let mut bigger = PointerView { size: 48, ..PointerView::default() };
        assert!(unsafe { pointer_view_ffi(0, &raw mut bigger) });
        assert_eq!(bigger.size, 48, "the caller's size is kept");
        assert_eq!(bigger.flags, POINTER_IN_WINDOW | POINTER_IN_PICTURE);
        assert_eq!((bigger.x, bigger.y), (0.5, 0.5));
        assert_eq!(bigger.picture, picture);

        // Losing the pointer takes both answers away together.
        global.set_pointer(None);
        assert!(global.pointer_pos().is_none());
        assert!(!unsafe { pointer_view_ffi(0, &raw mut view) });
        global.clear();
    }

    #[test]
    fn rumble_is_refused_past_the_last_slot_and_after_close_and_lands_in_the_owners_table() {
        let state = input::InputState::new();
        let c = state.client(7);
        let ctx = std::ptr::from_ref(&c) as usize;
        assert!(!unsafe { rumble_ffi(0, 0, 1, 1, 100) });
        assert!(!unsafe { rumble_ffi(ctx, input::MAX_PAD_SLOTS as u32, 1, 1, 100) });
        assert!(unsafe { rumble_ffi(ctx, 3, 0x4000, 0x8000, 100) });
        let levels = state.mod_rumble(Instant::now()).unwrap();
        assert_eq!(levels[3], (0x4000, 0x8000));
        assert_eq!(levels[0], (0, 0));
        c.close();
        assert!(!unsafe { rumble_ffi(ctx, 3, 0x4000, 0x8000, 100) });
        assert_eq!(state.mod_rumble(Instant::now()).unwrap()[3], (0, 0), "closing stops its shaking");
        assert_eq!(state.mod_rumble(Instant::now()), None, "then the host is left alone");
    }
}
