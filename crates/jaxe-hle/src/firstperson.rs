//! The title's first-person view, which no control of its reaches
//! (`jaxe_game::hooks::FirstPerson`): the settings' `first_person`, its
//! row of the menu, or F7.
//!
//! The title's own test for that view is true when its view mode is 2; its
//! camera selector then picks the first-person camera. While the option is
//! on, the mode is kept at 2 from the selector's entry ([`selecting`]),
//! which runs on the title's camera thread; switched off, the value found
//! there is put back. A short black cut, as when the title changes view.
//! The hook: `apps/jaxe` `hooks.rs` `first_person`.
//!
//! The view button (V, or the pad's View) cycles the title's camera
//! distances and first person after them ([`view`]): when a press wraps the
//! title's mode back to its first distance, first person comes on instead;
//! the next press turns it off (that press is not given to the title), back
//! at the first distance.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

const FIRST_PERSON: u32 = 2;

static ON: AtomicBool = AtomicBool::new(false);
/// The mode is ours, and what the title's was.
static HELD: AtomicBool = AtomicBool::new(false);
static SAVED: AtomicU32 = AtomicU32::new(0);
/// The title's mode at the last selection while not held (`u32::MAX`: none).
static LAST: AtomicU32 = AtomicU32::new(u32::MAX);
/// The view button's last press, in milliseconds since [`epoch`] (0: none).
static HELD_VIEW: AtomicBool = AtomicBool::new(false);

fn epoch() -> Instant {
    static E: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *E.get_or_init(Instant::now)
}

fn mode_test() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_VIEW_MODE_TEST").is_ok_and(|v| v.trim() == "1"))
}

/// A mode written once at the next selection (`u32::MAX`: none).
static WRITE_ONCE: AtomicU32 = AtomicU32::new(u32::MAX);

/// The title's camera distances the camera key steps through before first person: its modes 0 (near) and 1 (far).
/// (Its modes 3 and up are cinematic cameras, left out.)
const DISTANCES: [u32; 2] = [0, 1];

/// The camera key (`bindings.ini` `Camera`, V) as held this poll: each press steps the title's camera from its near
/// distance to its far one, then to first person, then back to near. The controller's View opens the title's map and
/// is not touched.
pub fn camera(held: bool) {
    let was = HELD_VIEW.swap(held, Ordering::Relaxed);
    if !held || was {
        return;
    }
    if on() {
        set(false);
        WRITE_ONCE.store(DISTANCES[0], Ordering::Relaxed);
        return;
    }
    let last = LAST.load(Ordering::Relaxed);
    match DISTANCES.iter().position(|&d| d == last) {
        Some(i) if i + 1 < DISTANCES.len() => WRITE_ONCE.store(DISTANCES[i + 1], Ordering::Relaxed),
        _ => set(true),
    }
}

/// The option's value (`crate::settings`).
pub fn set(on: bool) {
    ON.store(on, Ordering::Release);
}

pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// At the entry of the title's camera selector: the view mode at `mode`
/// is made first person while the option is on, and the title's own again
/// once it is off.
///
/// # Safety
/// `mode` is the title's view mode, readable and writable, on the thread
/// that selects the camera.
pub unsafe fn selecting(mode: *mut u32) {
    // SAFETY: the caller's view mode.
    let now = unsafe { mode.read_unaligned() };
    // Test switch `JAXE_VIEW_MODE_TEST=1`: from 180 s after start the mode is set to 0, 1, 2, ... 6, 15 s each, and
    // every change of the title's own is said, to learn which values are its camera distances.
    if mode_test() {
        static SEEN: AtomicU32 = AtomicU32::new(u32::MAX);
        if SEEN.swap(now, Ordering::Relaxed) != now {
            tracing::info!(
                mode = now,
                at_s = epoch().elapsed().as_secs(),
                "view mode test: the title's view mode"
            );
        }
        let t = epoch().elapsed().as_secs();
        if (180..180 + 7 * 15).contains(&t) {
            let want = ((t - 180) / 15) as u32;
            if now != want {
                // SAFETY: as below.
                unsafe { mode.write_unaligned(want) };
            }
            return;
        }
    }
    if on() {
        if now != FIRST_PERSON {
            if !HELD.swap(true, Ordering::Relaxed) {
                SAVED.store(now, Ordering::Relaxed);
            }
            // SAFETY: as above.
            unsafe { mode.write_unaligned(FIRST_PERSON) };
        }
    } else if HELD.swap(false, Ordering::Relaxed) {
        // Back from first person: to the distance asked for, else the title's own from before.
        let asked = WRITE_ONCE.swap(u32::MAX, Ordering::Relaxed);
        let back = if asked != u32::MAX {
            asked
        } else {
            SAVED.load(Ordering::Relaxed)
        };
        LAST.store(back, Ordering::Relaxed);
        // SAFETY: as above.
        unsafe { mode.write_unaligned(back) };
    } else {
        let asked = WRITE_ONCE.swap(u32::MAX, Ordering::Relaxed);
        if asked != u32::MAX && asked != now {
            // SAFETY: as above.
            unsafe { mode.write_unaligned(asked) };
            LAST.store(asked, Ordering::Relaxed);
        } else {
            LAST.store(now, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The module's state is global: one test at a time, each from a clean start.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn fresh() -> std::sync::MutexGuard<'static, ()> {
        let one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        set(false);
        HELD.store(false, Ordering::Relaxed);
        HELD_VIEW.store(false, Ordering::Relaxed);
        WRITE_ONCE.store(u32::MAX, Ordering::Relaxed);
        LAST.store(u32::MAX, Ordering::Relaxed);
        one
    }

    #[test]
    fn holds_first_person_and_gives_the_titles_mode_back() {
        let _one = fresh();
        let mut mode = 1u32;
        // SAFETY: a u32 of the test's own.
        let mut select = || unsafe {
            selecting(&mut mode);
            mode
        };
        assert_eq!(select(), 1);
        set(true);
        assert_eq!(select(), FIRST_PERSON);
        // Held: a second look does not take 2 for the title's mode.
        assert_eq!(select(), FIRST_PERSON);
        set(false);
        assert_eq!(select(), 1);
        assert_eq!(select(), 1);
    }

    #[test]
    fn the_camera_key_steps_near_far_first_person_and_back() {
        let _one = fresh();
        let mut mode = 0u32;
        // SAFETY: a u32 of the test's own.
        let select = |m: &mut u32| unsafe {
            selecting(m);
            *m
        };
        assert_eq!(select(&mut mode), 0);
        let press = || {
            camera(true);
            camera(false);
        };
        press();
        assert_eq!(select(&mut mode), 1);
        press();
        assert!(on());
        assert_eq!(select(&mut mode), FIRST_PERSON);
        press();
        assert!(!on());
        assert_eq!(select(&mut mode), 0);
        assert_eq!(select(&mut mode), 0);
    }
}
