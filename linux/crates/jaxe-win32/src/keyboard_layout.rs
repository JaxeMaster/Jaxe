//! Layout-aware letters for typing; gameplay virtual keys remain physical.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::OnceLock;

type Object = *mut c_void;

struct Api {
    context_new: unsafe extern "C" fn(u32) -> Object,
    context_unref: unsafe extern "C" fn(Object),
    keymap_new_from_string: unsafe extern "C" fn(Object, *const c_char, u32, u32) -> Object,
    keymap_unref: unsafe extern "C" fn(Object),
    state_new: unsafe extern "C" fn(Object) -> Object,
    state_unref: unsafe extern "C" fn(Object),
    state_update_mask: unsafe extern "C" fn(Object, u32, u32, u32, u32, u32, u32) -> u32,
    state_key_get_utf32: unsafe extern "C" fn(Object, u32) -> u32,
    state_get_keymap: unsafe extern "C" fn(Object) -> Object,
    state_serialize_mods: unsafe extern "C" fn(Object, u32) -> u32,
    state_serialize_layout: unsafe extern "C" fn(Object, u32) -> u32,
    state_update_key: unsafe extern "C" fn(Object, u32, u32) -> u32,
    state_key_get_utf8: unsafe extern "C" fn(Object, u32, *mut c_char, usize) -> i32,
    state_key_get_one_sym: unsafe extern "C" fn(Object, u32) -> u32,
    state_key_get_layout: unsafe extern "C" fn(Object, u32) -> u32,
    state_key_get_consumed_mods2: unsafe extern "C" fn(Object, u32, u32) -> u32,
    keymap_key_get_syms_by_level: unsafe extern "C" fn(Object, u32, u32, u32, *mut *const u32) -> i32,
    keysym_to_utf8: unsafe extern "C" fn(u32, *mut c_char, usize) -> i32,
}

// xkbcommon.h values.
const XKB_KEY_DOWN: u32 = 1;
const XKB_STATE_MODS_EFFECTIVE: u32 = 1 << 3;
const XKB_STATE_MODS_LOCKED: u32 = 1 << 2;
const XKB_STATE_LAYOUT_EFFECTIVE: u32 = 1 << 7;
const XKB_CONSUMED_MODE_XKB: u32 = 0;
const XKB_KEY_ISO_LEVEL3_SHIFT: u32 = 0xfe03;

// Key codes (evdev + 8) of the modifier keys pressed for a modifier combination.
const KEYCODE_LEFT_CTRL: u32 = 37;
const KEYCODE_LEFT_SHIFT: u32 = 50;
const KEYCODE_LEFT_ALT: u32 = 64;
const KEYCODE_RIGHT_ALT: u32 = 108;

/// The physical modifier keys behind Windows modifiers: Ctrl with Alt is AltGr, which is the
/// layout's right Alt when that is its level-three shift; a layout without one types nothing.
fn modifier_keys(shift: bool, ctrl: bool, alt: bool, altgr_key: bool) -> Option<Vec<u32>> {
    let mut keys = Vec::new();
    if shift {
        keys.push(KEYCODE_LEFT_SHIFT);
    }
    match (ctrl, alt) {
        (true, true) if altgr_key => keys.push(KEYCODE_RIGHT_ALT),
        (true, true) => return None,
        (true, false) => keys.push(KEYCODE_LEFT_CTRL),
        (false, true) => keys.push(KEYCODE_LEFT_ALT),
        (false, false) => {}
    }
    Some(keys)
}

/// Keypad keys whose virtual key already says which character they type: the layout's
/// Num Lock level of the key.
fn keypad(vk: u8) -> bool {
    matches!(vk, 0x60..=0x69 | 0x6E)
}

// Libraries stay loaded for the lifetime of their function pointers.
fn library(name: &CStr) -> Option<Object> {
    let lib = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    (!lib.is_null()).then_some(lib)
}

unsafe fn symbol<F: Copy>(lib: Object, name: &CStr) -> Option<F> {
    let address = unsafe { libc::dlsym(lib, name.as_ptr()) };
    assert_eq!(size_of::<F>(), size_of::<Object>());
    (!address.is_null()).then(|| unsafe { std::mem::transmute_copy(&address) })
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let lib = library(c"libxkbcommon.so.0")?;
        // SAFETY: signatures from xkbcommon.h.
        unsafe {
            Some(Api {
                context_new: symbol(lib, c"xkb_context_new")?,
                context_unref: symbol(lib, c"xkb_context_unref")?,
                keymap_new_from_string: symbol(lib, c"xkb_keymap_new_from_string")?,
                keymap_unref: symbol(lib, c"xkb_keymap_unref")?,
                state_new: symbol(lib, c"xkb_state_new")?,
                state_unref: symbol(lib, c"xkb_state_unref")?,
                state_update_mask: symbol(lib, c"xkb_state_update_mask")?,
                state_key_get_utf32: symbol(lib, c"xkb_state_key_get_utf32")?,
                state_get_keymap: symbol(lib, c"xkb_state_get_keymap")?,
                state_serialize_mods: symbol(lib, c"xkb_state_serialize_mods")?,
                state_serialize_layout: symbol(lib, c"xkb_state_serialize_layout")?,
                state_update_key: symbol(lib, c"xkb_state_update_key")?,
                state_key_get_utf8: symbol(lib, c"xkb_state_key_get_utf8")?,
                state_key_get_one_sym: symbol(lib, c"xkb_state_key_get_one_sym")?,
                state_key_get_layout: symbol(lib, c"xkb_state_key_get_layout")?,
                state_key_get_consumed_mods2: symbol(lib, c"xkb_state_key_get_consumed_mods2")?,
                keymap_key_get_syms_by_level: symbol(lib, c"xkb_keymap_key_get_syms_by_level")?,
                keysym_to_utf8: symbol(lib, c"xkb_keysym_to_utf8")?,
            })
        }
    })
    .as_ref()
}

pub(crate) struct Layout {
    api: &'static Api,
    state: Object,
}

// SAFETY: a layout owns its state; Wayland accesses it only under its state mutex.
unsafe impl Send for Layout {}

impl Drop for Layout {
    fn drop(&mut self) {
        unsafe { (self.api.state_unref)(self.state) };
    }
}

impl Layout {
    pub(crate) fn from_keymap(text: &CStr) -> Option<Self> {
        let api = api()?;
        // SAFETY: the string is NUL terminated. Each owned reference is released;
        // the state retains the keymap it needs.
        unsafe {
            let context = (api.context_new)(0);
            if context.is_null() {
                return None;
            }
            let keymap = (api.keymap_new_from_string)(context, text.as_ptr(), 1, 0);
            (api.context_unref)(context);
            if keymap.is_null() {
                return None;
            }
            let state = (api.state_new)(keymap);
            (api.keymap_unref)(keymap);
            (!state.is_null()).then(|| Self { api, state })
        }
    }

    pub(crate) fn modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        unsafe {
            (self.api.state_update_mask)(self.state, depressed, latched, locked, 0, 0, group)
        };
    }

    pub(crate) fn character(&self, vk: u8) -> u32 {
        // Our virtual keys describe evdev positions, not layout symbols.
        let Some(evdev) = (0..256).find(|&code| crate::keys::virtual_key_evdev(code) == Some(vk))
        else {
            return 0;
        };
        unsafe { (self.api.state_key_get_utf32)(self.state, evdev + 8) }
    }

    /// The text `vk` types in this layout's current group, with its locks (Caps Lock and the
    /// like) as they are now, and with the given Windows modifiers held instead of the real ones.
    /// Empty for no text, a dead key, or Ctrl+Alt (AltGr) on a key or layout without that level.
    pub(crate) fn text(&self, vk: u8, shift: bool, ctrl: bool, alt: bool) -> String {
        let Some(evdev) = (0..256).find(|&code| crate::keys::virtual_key_evdev(code) == Some(vk))
        else {
            return String::new();
        };
        let key = evdev + 8;
        let api = self.api;
        // SAFETY: `self.state` is live; the fresh state is owned here and released before return.
        unsafe {
            let keymap = (api.state_get_keymap)(self.state);
            let locked = (api.state_serialize_mods)(self.state, XKB_STATE_MODS_LOCKED);
            let group = (api.state_serialize_layout)(self.state, XKB_STATE_LAYOUT_EFFECTIVE);
            let state = (api.state_new)(keymap);
            if state.is_null() {
                return String::new();
            }
            (api.state_update_mask)(state, 0, 0, locked, 0, 0, group);
            let text = Self::text_in(api, keymap, state, key, keypad(vk), (shift, ctrl, alt));
            (api.state_unref)(state);
            text
        }
    }

    /// # Safety
    /// `state` is a live state of `keymap` with no key down.
    unsafe fn text_in(
        api: &Api,
        keymap: Object,
        state: Object,
        key: u32,
        keypad: bool,
        (shift, ctrl, alt): (bool, bool, bool),
    ) -> String {
        unsafe {
            if keypad && !ctrl && !alt {
                let group = (api.state_key_get_layout)(state, key);
                let mut syms = ptr::null();
                return if (api.keymap_key_get_syms_by_level)(keymap, key, group, 1, &mut syms) == 1 {
                    let mut buf = [0 as c_char; 16];
                    let n = (api.keysym_to_utf8)(*syms, buf.as_mut_ptr(), buf.len());
                    if n > 0 { CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned() } else { String::new() }
                } else {
                    String::new()
                };
            }
            let altgr_key = (api.state_key_get_one_sym)(state, KEYCODE_RIGHT_ALT) == XKB_KEY_ISO_LEVEL3_SHIFT;
            let Some(keys) = modifier_keys(shift, ctrl, alt, altgr_key) else {
                return String::new();
            };
            let mut level3 = 0;
            for down in keys {
                let before = (api.state_serialize_mods)(state, XKB_STATE_MODS_EFFECTIVE);
                (api.state_update_key)(state, down, XKB_KEY_DOWN);
                if down == KEYCODE_RIGHT_ALT {
                    level3 = (api.state_serialize_mods)(state, XKB_STATE_MODS_EFFECTIVE) & !before;
                }
            }
            // A key whose type does not use the AltGr level types nothing with it, as on Windows.
            if level3 != 0
                && (api.state_key_get_consumed_mods2)(state, key, XKB_CONSUMED_MODE_XKB) & level3 == 0
            {
                return String::new();
            }
            let mut buf = vec![0 as c_char; 64];
            let mut n = (api.state_key_get_utf8)(state, key, buf.as_mut_ptr(), buf.len());
            if n >= buf.len() as i32 {
                buf = vec![0; n as usize + 1];
                n = (api.state_key_get_utf8)(state, key, buf.as_mut_ptr(), buf.len());
            }
            if n <= 0 {
                return String::new();
            }
            CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
        }
    }
}

struct X11Api {
    setup: unsafe extern "C" fn(Object, u16, u16, u32, *mut u16, *mut u16, *mut u8, *mut u8) -> i32,
    device: unsafe extern "C" fn(Object) -> i32,
    keymap: unsafe extern "C" fn(Object, Object, i32, u32) -> Object,
    state: unsafe extern "C" fn(Object, Object, i32) -> Object,
}

/// Snapshot the server's current layout and modifiers only when a letter is requested.
/// This also observes layout changes without another X11 event subscription.
pub(crate) unsafe fn x11_character(connection: Object, vk: u8) -> Option<u32> {
    unsafe { x11_layout(connection, |layout| layout.character(vk)) }
}

/// Runs `f` on a snapshot of the server's current layout and modifiers.
///
/// # Safety
/// `connection` is a live XCB connection.
pub(crate) unsafe fn x11_layout<R>(connection: Object, f: impl FnOnce(&Layout) -> R) -> Option<R> {
    static X11: OnceLock<Option<X11Api>> = OnceLock::new();
    let x11 = X11
        .get_or_init(|| {
            let lib = library(c"libxkbcommon-x11.so.0")?;
            // SAFETY: signatures from xkbcommon-x11.h.
            unsafe {
                Some(X11Api {
                    setup: symbol(lib, c"xkb_x11_setup_xkb_extension")?,
                    device: symbol(lib, c"xkb_x11_get_core_keyboard_device_id")?,
                    keymap: symbol(lib, c"xkb_x11_keymap_new_from_device")?,
                    state: symbol(lib, c"xkb_x11_state_new_from_device")?,
                })
            }
        })
        .as_ref()?;
    let api = api()?;
    // SAFETY: caller supplies a live XCB connection. All XKB references are owned
    // locally and released after the lookup, including on failure.
    unsafe {
        if (x11.setup)(
            connection,
            1,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        ) == 0
        {
            return None;
        }
        let device = (x11.device)(connection);
        if device < 0 {
            return None;
        }
        let context = (api.context_new)(0);
        if context.is_null() {
            return None;
        }
        let keymap = (x11.keymap)(context, connection, device, 0);
        (api.context_unref)(context);
        if keymap.is_null() {
            return None;
        }
        let state = (x11.state)(keymap, connection, device);
        (api.keymap_unref)(keymap);
        if state.is_null() {
            return None;
        }
        Some(f(&Layout { api, state }))
    }
}

/// The QTE's words use ASCII letters, with either case accepted. A known
/// non-letter must not fall back to the physical key's QWERTY label.
pub(crate) fn letter(character: u32) -> Option<u8> {
    u8::try_from(character)
        .ok()
        .filter(u8::is_ascii_alphabetic)
        .map(|c| c.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_keymaps_translate_positions_and_follow_layout_switches() {
        #[repr(C)]
        struct Names {
            rules: *const c_char,
            model: *const c_char,
            layout: *const c_char,
            variant: *const c_char,
            options: *const c_char,
        }
        let api = api().expect("system libxkbcommon");
        let lib = library(c"libxkbcommon.so.0").unwrap();
        // Build a real desktop keymap, then load its wire representation through
        // the same entry point as the compositor's wl_keyboard.keymap event.
        let mut layout = unsafe {
            let compile: unsafe extern "C" fn(Object, *const Names, u32) -> Object =
                symbol(lib, c"xkb_keymap_new_from_names").unwrap();
            let serialize: unsafe extern "C" fn(Object, u32) -> *mut c_char =
                symbol(lib, c"xkb_keymap_get_as_string").unwrap();
            let context = (api.context_new)(0);
            assert!(!context.is_null());
            let names = Names {
                rules: c"evdev".as_ptr(),
                model: c"pc105".as_ptr(),
                layout: c"us,fr,de".as_ptr(),
                variant: c"".as_ptr(),
                options: c"".as_ptr(),
            };
            let keymap = compile(context, &names, 0);
            (api.context_unref)(context);
            assert!(!keymap.is_null());
            let text = serialize(keymap, 1);
            (api.keymap_unref)(keymap);
            assert!(!text.is_null());
            let layout = Layout::from_keymap(CStr::from_ptr(text));
            libc::free(text.cast());
            layout.unwrap()
        };
        // Text with Windows modifiers: (group, locked, vk, shift, ctrl, alt, text).
        for (group, locked, vk, shift, ctrl, alt, text) in [
            (0, 0, b'A', false, false, false, "a"),
            (0, 0, b'A', true, false, false, "A"),
            (0, 2, b'A', false, false, false, "A"),
            (0, 2, b'A', true, false, false, "a"),
            (0, 0, b'1', true, false, false, "!"),
            (0, 0, b'A', false, true, false, "\u{1}"),
            (0, 0, b'A', false, false, true, "a"),
            (0, 0, b'Q', false, true, true, ""),
            (0, 0, 0x61, false, false, false, "1"),
            (0, 0, 0x6E, false, false, false, "."),
            (0, 0, 0x26, false, false, false, ""),
            (1, 0, b'0', false, true, true, "@"),
            (2, 0, b'Q', false, true, true, "@"),
            (2, 0, b'E', false, true, true, "€"),
            (2, 0, b'Y', true, false, false, "Z"),
            (2, 0, 0xC0, false, false, false, ""),
        ] {
            layout.modifiers(0, 0, locked, group);
            assert_eq!(
                layout.text(vk, shift, ctrl, alt),
                text,
                "group {group}, locked {locked}, vk {vk:#x}, shift {shift}, ctrl {ctrl}, alt {alt}"
            );
        }
        for (group, physical, expected) in [
            (0, b'Q', Some(b'Q')),
            (0, b'Y', Some(b'Y')),
            (0, 0xBA, None),
            (1, b'A', Some(b'Q')),
            (1, b'Q', Some(b'A')),
            (1, b'W', Some(b'Z')),
            (1, b'Z', Some(b'W')),
            (1, 0xBA, Some(b'M')),
            (1, b'M', None),
            (2, b'Y', Some(b'Z')),
            (2, b'Z', Some(b'Y')),
            (0, b'Y', Some(b'Y')),
        ] {
            for (depressed, locked) in [(0, 0), (1, 0), (0, 2)] {
                layout.modifiers(depressed, 0, locked, group);
                assert_eq!(
                    letter(layout.character(physical)),
                    expected,
                    "group {group}, physical {physical:#x}, modifiers {depressed}/{locked}"
                );
            }
        }
    }
}
