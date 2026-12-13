//! Co-op's own overlay: its panels drawn in small windows of its own over the game's,
//! for a jaxe fork without jaxe's overlay places (`overlay = window` in co-op's
//! settings, or `set overlay window`). The content is the same panels ([`super::feed`]),
//! drawn by a copy of jaxe's renderer ([`raster`]).
//!
//! The windows are layered, click-through, never active and owned by the game's window,
//! so they stay just above it, minimise with it and never take a key or a click. One
//! thread of co-op's own makes them, draws a panel when it changes and moves the name
//! tag by moving its window; nothing runs on the game's threads. In exclusive fullscreen
//! nothing over the game shows: there the windows are not seen (borderless or windowed
//! are needed).
//!
//! [`MENU_KEY_NAME`] opens co-op's own menu ([`menu`]) in a window that takes the
//! keyboard while it is open, and gives it back to the game when it closes.

mod font;
mod menu;
pub(crate) mod raster;
#[cfg(windows)]
mod win;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::control::Overlay;

/// The key that opens and closes co-op's menu (while the game has the keyboard).
pub(crate) const MENU_KEY_NAME: &str = "F6";
#[cfg(windows)]
const MENU_KEY: i32 = 0x75;

/// Whether co-op's own windows show the panels (and jaxe's places do not).
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Asked to open co-op's menu without its key (the debug port, the example).
static OPEN_ASKED: AtomicBool = AtomicBool::new(false);

/// Opens co-op's menu at the next frame, as its key does (window mode only).
pub fn open_menu() {
    OPEN_ASKED.store(true, Ordering::Release);
}

/// Whether co-op's own windows show the panels now.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Shows the panels where `overlay` says: starts co-op's windows' thread, or tells it to
/// end (not waited for: [`stop`] does at the reload).
pub fn set(overlay: Overlay) {
    match overlay.resolved() {
        Overlay::Window | Overlay::Auto =>
        {
            #[cfg(windows)]
            if win::start() {
                ACTIVE.store(true, Ordering::Release);
                super::feed::reset(true);
                tracing::info!("coop: panels in co-op's own windows");
            }
        }
        Overlay::Host => {
            if ACTIVE.swap(false, Ordering::AcqRel) {
                #[cfg(windows)]
                win::quit();
                super::feed::reset(false);
                tracing::info!("coop: panels in jaxe's overlay");
            }
        }
    }
}

/// Ends co-op's windows and their thread, waiting at most `wait`: before the DLL is
/// unloaded. Whether the thread ended (or none ran).
pub fn stop(wait: Duration) -> bool {
    ACTIVE.store(false, Ordering::Release);
    #[cfg(windows)]
    return win::stop(wait);
    #[cfg(not(windows))]
    {
        let _ = wait;
        true
    }
}

/// What co-op's windows cost so far: the thread's CPU time (ms), panels drawn, windows
/// moved, frames run.
pub fn cost() -> (u64, u64, u64, u64) {
    #[cfg(windows)]
    return win::cost();
    #[cfg(not(windows))]
    (0, 0, 0, 0)
}
