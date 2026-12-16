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
//! V cycles available third-person distances, then first person. Controller View opens the map.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

const FIRST_PERSON: u32 = 2;

static ON: AtomicBool = AtomicBool::new(false);
/// The mode is ours, and what the title's was.
static HELD: AtomicBool = AtomicBool::new(false);
static SAVED: AtomicU32 = AtomicU32::new(0);
static PRESSES: AtomicU32 = AtomicU32::new(0);
/// Previous camera key state for windows without a message hook.
static HELD_VIEW: AtomicBool = AtomicBool::new(false);

fn epoch() -> Instant {
    static E: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *E.get_or_init(Instant::now)
}

fn mode_test() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_VIEW_MODE_TEST").is_ok_and(|v| v.trim() == "1"))
}

/// Polling fallback for windows without a message hook.
pub fn camera(held: bool) {
    let was = HELD_VIEW.swap(held, Ordering::Relaxed);
    if !held || was {
        return;
    }
    camera_press();
}

pub(crate) fn camera_press() {
    PRESSES.fetch_add(1, Ordering::Relaxed);
}

/// Let the game skip distances unavailable in this context. On wrap or
/// vehicle hood, prepare close view for the return from first person.
///
/// # Safety
/// Both pointers belong to the live camera manager on its owning thread.
/// The callback advances this same manager by one native distance step.
pub unsafe fn cycle_distance(distance: *mut u32, hood: *mut u8, cycle: impl FnOnce()) -> bool {
    // SAFETY: the manager stays live across its native cycle call.
    unsafe {
        let before = distance.read();
        let was_hood = hood.read() != 0;
        cycle();
        if was_hood || hood.read() != 0 || distance.read() <= before {
            hood.write(0);
            distance.write(0);
            true
        } else {
            false
        }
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
pub unsafe fn selecting(mode: *mut u32, advance: impl FnOnce() -> bool) {
    // SAFETY: the caller's view mode.
    let now = unsafe { mode.read_unaligned() };
    // Test switch `JAXE_VIEW_MODE_TEST=1`: from 180 s after start the mode is set to 0, 1, 2, ... 6, 15 s each, and
    // every change of the title's own is said, for diagnostics.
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
    // Consume one press per selection. Keep the native cycle in normal
    // third person, matching the game's own mode == 0 guard.
    if PRESSES
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
        .is_ok()
    {
        if on() {
            set(false);
        } else if now == 0 && advance() {
            set(true);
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
        // SAFETY: same view field as above.
        unsafe { mode.write_unaligned(SAVED.load(Ordering::Relaxed)) };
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
        PRESSES.store(0, Ordering::Relaxed);
        one
    }

    #[test]
    fn holds_first_person_and_gives_the_titles_mode_back() {
        let _one = fresh();
        let mut mode = 1u32;
        // SAFETY: a u32 of the test's own.
        let mut select = || unsafe {
            selecting(&mut mode, || unreachable!());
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
    fn queued_taps_cycle_distances_then_first_person_and_back() {
        let _one = fresh();
        let mut mode = 0u32;
        let mut distance = 0u32;
        let mut hood = 0u8;
        camera(true);
        camera(true);
        camera(false);
        for _ in 0..3 {
            camera_press();
        }
        for expected in [(0, 1), (0, 2), (2, 0), (0, 0), (0, 0)] {
            let ptr = &raw mut distance;
            // SAFETY: local manager fields, native cycle simulated on this thread.
            unsafe {
                selecting(&mut mode, || {
                    cycle_distance(ptr, &mut hood, || {
                        ptr.write((ptr.read() + 1) % 3);
                    })
                });
            }
            assert_eq!((mode, distance), expected);
        }
    }

    #[test]
    fn native_cycle_can_skip_medium_and_replace_vehicle_hood() {
        let mut distance = 0u32;
        let mut hood = 0u8;
        let d = &raw mut distance;
        let h = &raw mut hood;
        // SAFETY: both simulated manager fields are local.
        unsafe {
            assert!(!cycle_distance(d, h, || d.write(2)));
            assert_eq!(d.read(), 2);
            assert!(cycle_distance(d, h, || {
                d.write(3);
                h.write(1);
            }));
        }
        assert_eq!((distance, hood), (0, 0));
    }
}
