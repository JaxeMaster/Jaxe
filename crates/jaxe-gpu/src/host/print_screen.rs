//! A normal key event can arrive too late to prevent Windows opening Snipping Tool.
//! Register plain Print Screen only while the presentation window has focus.

use super::window_foreground;
use crate::display_awake::WM_APP_DISPLAY_AWAKE;
use std::cell::Cell;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_SNAPSHOT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SIZE_MINIMIZED, WA_INACTIVE, WM_ACTIVATE, WM_ACTIVATEAPP, WM_DESTROY, WM_HOTKEY, WM_KILLFOCUS,
    WM_NCDESTROY, WM_SETFOCUS, WM_SHOWWINDOW, WM_SIZE,
};

const ID: i32 = 0x4a53;

thread_local! {
    // Try once per activation, even if another program owns the key.
    // Registering the same ID twice can leave multiple registrations behind.
    static REGISTERED: Cell<Option<bool>> = const { Cell::new(None) };
}

fn focused(hwnd: HWND) -> bool {
    // SAFETY: queried on the presentation window's own message thread.
    unsafe { GetFocus() == hwnd && window_foreground() == Some(true) }
}

pub(super) fn on_message(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> bool {
    let want = match message {
        WM_HOTKEY if wparam == ID as usize && lparam == (VK_SNAPSHOT.0 as isize) << 16 => {
            if REGISTERED.get() != Some(true) {
                return false;
            }
            // A queued notification may outlive the activation that registered it.
            if focused(hwnd) {
                crate::screenshot::request_file();
            }
            return true;
        }
        WM_KILLFOCUS | WM_DESTROY | WM_NCDESTROY => false,
        WM_ACTIVATE if wparam & 0xffff == WA_INACTIVE as usize => false,
        WM_ACTIVATEAPP | WM_SHOWWINDOW if wparam == 0 => false,
        WM_SIZE if wparam as u32 == SIZE_MINIMIZED => false,
        // The window can already have focus when the swap chain first names it.
        WM_APP_DISPLAY_AWAKE | WM_SETFOCUS | WM_ACTIVATE | WM_ACTIVATEAPP | WM_SIZE => {
            focused(hwnd)
        }
        _ => return false,
    };
    if want == REGISTERED.get().is_some() {
        return false;
    }
    // SAFETY: both calls run on the thread owning this live window.
    unsafe {
        if want {
            let result = RegisterHotKey(Some(hwnd), ID, MOD_NOREPEAT, VK_SNAPSHOT.0.into());
            REGISTERED.set(Some(result.is_ok()));
            if let Err(e) = result {
                tracing::warn!(%e, "could not register Print Screen for screenshots");
            }
        } else if REGISTERED.take() == Some(true)
            && let Err(e) = UnregisterHotKey(Some(hwnd), ID)
        {
            tracing::warn!(%e, "could not release Print Screen");
        }
    }
    false
}
