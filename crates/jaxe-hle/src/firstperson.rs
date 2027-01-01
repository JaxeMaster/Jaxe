//! The camera key cycles distances and first person without changing
//! the startup preference. F10 can reapply that preference at any time.
//! Only the title's camera thread changes its view fields, in [`selecting`].
//!
//! The default key is V. Controller View opens the map.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::time::Instant;

const FIRST_PERSON: u32 = 2;

// Only HOLD forces a view. NATIVE reports an existing first-person camera
// without taking it over. EXIT is consumed once, on a gameplay selection.
const IDLE: u8 = 0;
const HOLD: u8 = 1;
const NATIVE: u8 = 2;
const EXIT: u8 = 3;
// A pending return to first person is still a third-person frame.
static SELECTED: AtomicBool = AtomicBool::new(false);
static VIEW: AtomicU8 = AtomicU8::new(IDLE);
// Since we only save non-first-person modes, 2 means nothing to restore.
static SAVED: AtomicU32 = AtomicU32::new(FIRST_PERSON);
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

#[cfg(test)]
pub(crate) fn take_presses() -> u32 {
    PRESSES.swap(0, Ordering::Relaxed)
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

/// Starting with the option off leaves the game's own camera alone.
pub(crate) fn start(on: bool) {
    VIEW.store(if on { HOLD } else { IDLE }, Ordering::Release);
}

/// An explicit F10 choice supersedes taps still waiting for the camera.
pub fn set(on: bool) {
    PRESSES.store(0, Ordering::Relaxed);
    VIEW.store(if on { HOLD } else { EXIT }, Ordering::Release);
}

pub(crate) fn selected() -> bool {
    SELECTED.load(Ordering::Relaxed)
}

pub fn on() -> bool {
    matches!(VIEW.load(Ordering::Acquire), HOLD | NATIVE)
}

/// Handle one camera selection. The title may temporarily suspend first
/// person in another view, then re-enter it when the interruption ends.
///
/// # Safety
/// `mode` and `resume` are the live manager's view mode and first-person
/// return flag, readable and writable on the camera thread.
pub unsafe fn selecting(
    mode: *mut u32,
    resume: *mut u8,
    gameplay: bool,
    advance: impl FnOnce() -> bool,
) {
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
    // Discard taps during a scripted or cinematic camera. An F10 choice
    // can wait for gameplay without touching the other director's view.
    let pressed = PRESSES
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
        .is_ok();
    if !gameplay {
        return;
    }
    let view = VIEW.load(Ordering::Acquire);
    // SAFETY: the title tests this byte alongside mode 2 for full first person.
    let pending = unsafe { resume.read() } == 1;
    let full = now == FIRST_PERSON || pending;
    let next = if view == EXIT || (pressed && (view == HOLD || full)) {
        let saved = SAVED.swap(FIRST_PERSON, Ordering::Relaxed);
        // Never overwrite a different mode the title has already selected.
        // SAFETY: both writes are to the current manager on its camera thread.
        unsafe {
            if pending {
                resume.write(0);
            }
            if now == FIRST_PERSON {
                mode.write_unaligned(if saved == FIRST_PERSON { 0 } else { saved });
            }
        }
        IDLE
    } else if view == HOLD || (pressed && now == 0 && advance()) {
        if !full {
            let _ = SAVED.compare_exchange(FIRST_PERSON, now, Ordering::Relaxed, Ordering::Relaxed);
            // SAFETY: the current manager's view field.
            unsafe { mode.write_unaligned(FIRST_PERSON) };
        }
        HOLD
    } else if full {
        NATIVE
    } else {
        IDLE
    };
    // SAFETY: read back the camera manager's actual choice after any cycle.
    SELECTED.store(unsafe { mode.read_unaligned() } == FIRST_PERSON, Ordering::Relaxed);
    if next != view {
        // A newer menu request during the native distance call wins.
        let _ = VIEW.compare_exchange(view, next, Ordering::AcqRel, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The module's state is global: one test at a time, each from a clean start.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn fresh() -> std::sync::MutexGuard<'static, ()> {
        let one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        start(false);
        SAVED.store(FIRST_PERSON, Ordering::Relaxed);
        HELD_VIEW.store(false, Ordering::Relaxed);
        PRESSES.store(0, Ordering::Relaxed);
        one
    }

    #[test]
    fn camera_tap_exits_an_existing_first_person_view_once() {
        let _one = fresh();
        let mut mode = FIRST_PERSON;
        // SAFETY: this test owns the view mode.
        let select = |mode: &mut u32| unsafe { selecting(mode, &mut 0, true, || unreachable!()) };
        select(&mut mode);
        assert_eq!(mode, FIRST_PERSON, "no input");
        assert!(on());
        camera(true);
        select(&mut mode);
        assert_eq!(mode, 0);
        assert!(!on());
        mode = FIRST_PERSON;
        select(&mut mode);
        assert_eq!(mode, FIRST_PERSON, "no ongoing override");
    }

    #[test]
    fn leaving_suspended_first_person_cancels_the_native_return_without_cycling() {
        let _one = fresh();
        for by_key in [true, false] {
            let mut mode = 0;
            let mut resume = 1;
            // SAFETY: local manager fields. A native distance step would skip a view.
            unsafe {
                selecting(&mut mode, &mut resume, true, || unreachable!());
                assert!(on());
                assert_eq!((mode, resume), (0, 1));
                assert!(!selected());
                if by_key {
                    camera_press();
                } else {
                    set(false);
                }
                selecting(&mut mode, &mut resume, true, || unreachable!());
                assert_eq!((mode, resume), (0, 0));
                assert!(!on());
            }
        }
    }

    #[test]
    fn menu_exit_waits_for_gameplay_and_preserves_a_new_title_mode() {
        let _one = fresh();
        let mut mode = 0;
        let mut resume = 0;
        // SAFETY: this test owns both fields.
        unsafe {
            set(true);
            selecting(&mut mode, &mut resume, true, || unreachable!());
            assert_eq!(mode, FIRST_PERSON);
            // The title temporarily switches the camera and plans to return.
            mode = 1;
            resume = 1;
            selecting(&mut mode, &mut resume, true, || unreachable!());
            assert_eq!((mode, resume), (1, 1));
            set(false);
            selecting(&mut mode, &mut resume, false, || unreachable!());
            assert_eq!((mode, resume), (1, 1));
            selecting(&mut mode, &mut resume, true, || unreachable!());
            assert_eq!((mode, resume), (1, 0));
        }
    }

    #[test]
    fn menu_exit_supersedes_queued_taps_and_a_distance_step_in_progress() {
        let _one = fresh();
        let mut mode = 0;
        camera_press();
        camera_press();
        // SAFETY: local view mode. Simulate F10 Off during the native wrap.
        unsafe {
            selecting(&mut mode, &mut 0, true, || {
                set(false);
                true
            });
            selecting(&mut mode, &mut 0, true, || unreachable!());
        }
        assert_eq!(mode, 0);
        assert!(!on());
    }

    #[test]
    fn off_after_enabling_an_existing_first_person_view_returns_to_third() {
        let _one = fresh();
        let mut mode = FIRST_PERSON;
        // SAFETY: this test owns the view mode.
        unsafe {
            set(true);
            selecting(&mut mode, &mut 0, true, || unreachable!());
            set(false);
            selecting(&mut mode, &mut 0, true, || unreachable!());
        }
        assert_eq!(mode, 0);
    }

    #[test]
    fn holds_first_person_and_gives_the_titles_mode_back() {
        let _one = fresh();
        let mut mode = 1u32;
        // SAFETY: a u32 of the test's own.
        let mut select = || unsafe {
            selecting(&mut mode, &mut 0, true, || unreachable!());
            mode
        };
        assert_eq!(select(), 1);
        set(true);
        assert_eq!(select(), FIRST_PERSON);
        assert!(selected());
        // Held: a second look does not take 2 for the title's mode.
        assert_eq!(select(), FIRST_PERSON);
        set(false);
        assert_eq!(select(), 1);
        assert!(!selected());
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
                selecting(&mut mode, &mut 0, true, || {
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
