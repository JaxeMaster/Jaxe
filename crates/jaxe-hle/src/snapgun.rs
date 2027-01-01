//! Break-in steps (build 1.0.2.1), found from the title's own controls, so that the
//! mouse steers a stick with no key held and the prompts show the mouse:
//!
//! - the door snap gun: the left stick ([`active`]);
//! - the garage door, a safe, a truck trunk or, from the driver's seat, starting a car: the
//!   right stick, where the title's prompt says to hold Alt ([`garage_active`]);
//! - hacking a car from its seat: a wheel on each stick. The mouse steers the right one as in the
//!   garage door's step, and the driver has the on-foot keys, so that W A S D are the left one
//!   ([`two_sticks_active`]).
//!
//! In a step `native_mouse` feeds the mouse to its stick (the second as if the right-stick
//! modifier were held) and the prompts' icons for that stick show a mouse.
//!
//! A step is found by two controls the title adds for it, one on each axis of its stick
//! ([`STICK_X`], [`STICK_Y`], [`GARAGE_X`], [`GARAGE_Y`]), or by a pair for each stick
//! ([`TWO_STICKS`]); each was logged with the same hashes in every run of its break-in, and
//! nowhere else. The input-update hook in
//! `drillhook` already collects both sticks. Use its snapshot after it releases the
//! title's control lock, regardless of which trigger controls are present.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The controls the snap gun step adds: left stick X and Y (`3010`, `3011`), by hash.
const STICK_X: Seen = (0x3010, 0x91b5_2a34);
const STICK_Y: Seen = (0x3011, 0x2732_ade4);

/// The controls the garage door's step adds: right stick X and Y (`3012`, `3013`), by hash.
/// Starting a car adds the same two, in the seat.
const GARAGE_X: Seen = (0x3012, 0x8ca2_e22a);
const GARAGE_Y: Seen = (0x3013, 0xbba2_a415);

/// The controls hacking a car adds, all four at once: left stick X and Y, right stick X and Y.
const TWO_STICKS: [Seen; 4] = [
    (0x3010, 0xf742_c141),
    (0x3011, 0xd155_cccb),
    (0x3012, 0xbd20_44f6),
    (0x3013, 0x1aaa_e62a),
];

static TWO_STICKS_ACTIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static GARAGE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether the step with a wheel on each stick is running now. [`garage_active`] holds in it too.
pub fn two_sticks_active() -> bool {
    TWO_STICKS_ACTIVE.load(Ordering::Relaxed)
}

fn set_two_sticks_active(on: bool) {
    if TWO_STICKS_ACTIVE.swap(on, Ordering::Relaxed) != on {
        tracing::info!(
            on,
            "two sticks: step {}",
            if on { "started" } else { "ended" }
        );
    }
}

fn is_two_sticks(controls: &[Seen]) -> bool {
    TWO_STICKS.iter().all(|c| controls.contains(c))
}

/// Whether the mouse steers the right stick now, as in the garage door's step.
pub fn garage_active() -> bool {
    GARAGE_ACTIVE.load(Ordering::Relaxed)
}

fn set_garage_active(on: bool) {
    if GARAGE_ACTIVE.swap(on, Ordering::Relaxed) != on {
        tracing::info!(
            on,
            "garage door: step {}",
            if on { "started" } else { "ended" }
        );
    }
}

/// Whether `controls` hold both of the garage door step's.
fn is_garage(controls: &[Seen]) -> bool {
    controls.contains(&GARAGE_X) && controls.contains(&GARAGE_Y)
}

/// Whether the snap gun step is running now.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// How long the mouse prompt stays after a step's controls are gone (the snap gun's, the garage door's): the
/// title takes them away the moment the step ends, unlocks or is left, while its prompt is still fading out,
/// which would show the keys again.
const PROMPT_LINGER: Duration = Duration::from_millis(1500);

/// Whether the prompt shows the step: while it runs, and for [`PROMPT_LINGER`] after.
#[derive(Debug, Default)]
pub(crate) struct Linger {
    until: Option<Instant>,
}

impl Linger {
    pub(crate) const fn new() -> Self {
        Self { until: None }
    }

    pub(crate) fn shows(&mut self, active: bool, now: Instant) -> bool {
        if active {
            self.until = Some(now + PROMPT_LINGER);
            return true;
        }
        match self.until {
            Some(until) if now < until => true,
            _ => {
                self.until = None;
                false
            }
        }
    }

    /// Paused, no tables or another step: nothing lingers.
    pub(crate) fn clear(&mut self) {
        self.until = None;
    }
}

fn set_active(on: bool) {
    if ACTIVE.swap(on, Ordering::Relaxed) != on {
        tracing::info!(
            on,
            "snap gun: step {}",
            if on { "started" } else { "ended" }
        );
    }
}

/// Whether `controls` hold both of the step's.
fn is_snap_gun(controls: &[Seen]) -> bool {
    controls.contains(&STICK_X) && controls.contains(&STICK_Y)
}

/// One active control: the pad source it is read from and the control's hash.
type Seen = (u32, u32);

/// Steering ends immediately, while the prompt can linger until the icon fades.
pub(crate) fn update(controls: &[Seen], on_foot: bool, paused: bool) {
    crate::revstep::update(controls, on_foot, paused);
    static PROMPTS: Mutex<(Linger, Linger)> =
        Mutex::new((Linger { until: None }, Linger { until: None }));
    let mut prompts = PROMPTS.lock().unwrap_or_else(|e| e.into_inner());
    let (snap_prompt, garage_prompt) = &mut *prompts;
    if paused || controls.is_empty() {
        end_steps(snap_prompt, garage_prompt);
        return;
    }
    let now = Instant::now();
    let snap = on_foot && is_snap_gun(controls);
    let two_sticks = !snap && is_two_sticks(controls);
    let garage = !snap && (two_sticks || is_garage(controls));
    // A rev can follow a car start at once, and has a prompt of its own.
    if snap || crate::revstep::active() {
        garage_prompt.clear();
    } else if garage || !on_foot {
        snap_prompt.clear();
    }
    set_active(snap);
    set_two_sticks_active(two_sticks);
    set_garage_active(garage);
    jaxe_game::prompts::set_snap_gun(snap_prompt.shows(snap, now));
    jaxe_game::prompts::set_garage(garage_prompt.shows(garage, now));
}

/// Both steps over at once, prompts included.
fn end_steps(snap_prompt: &mut Linger, garage_prompt: &mut Linger) {
    set_active(false);
    snap_prompt.clear();
    jaxe_game::prompts::set_snap_gun(false);
    set_two_sticks_active(false);
    set_garage_active(false);
    garage_prompt.clear();
    jaxe_game::prompts::set_garage(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_lingers_after_the_step_and_not_longer() {
        let mut linger = Linger::default();
        let t0 = Instant::now();
        assert!(!linger.shows(false, t0));
        assert!(linger.shows(true, t0));
        // The step is gone: the prompt stays for the linger, then goes.
        assert!(linger.shows(false, t0 + PROMPT_LINGER / 2));
        assert!(linger.shows(false, t0 + PROMPT_LINGER - Duration::from_millis(1)));
        assert!(!linger.shows(false, t0 + PROMPT_LINGER));
        assert!(!linger.shows(false, t0 + PROMPT_LINGER * 2));
        // A new step after it shows again, and starts a new linger.
        assert!(linger.shows(true, t0 + PROMPT_LINGER * 3));
        assert!(linger.shows(false, t0 + PROMPT_LINGER * 3 + PROMPT_LINGER / 2));
        // Pausing or driving clears it at once.
        linger.clear();
        assert!(!linger.shows(false, t0 + PROMPT_LINGER * 3 + PROMPT_LINGER / 2));
    }

    /// A set of the on-foot controls, as the log of the first run had it.
    const ON_FOOT: [Seen; 4] = [
        (0x3009, 0x2b31_4a1e),
        (0x300c, 0x26e9_cd17),
        (0x3010, 0x1f8e_ef84),
        (0x3011, 0x5418_d8ab),
    ];

    #[test]
    fn the_step_is_found_by_both_stick_controls_and_by_neither_alone() {
        let mut with_both = ON_FOOT.to_vec();
        with_both.extend([STICK_X, STICK_Y]);
        assert!(is_snap_gun(&with_both));
        assert!(!is_snap_gun(&ON_FOOT));
        for one in [STICK_X, STICK_Y] {
            let mut set = ON_FOOT.to_vec();
            set.push(one);
            assert!(!is_snap_gun(&set), "{one:x?} alone");
        }
        assert!(!is_snap_gun(&[]));
    }

    #[test]
    fn the_same_hashes_on_other_sources_are_not_the_step() {
        let mut set = ON_FOOT.to_vec();
        set.extend([(0x3011, STICK_X.1), (0x3010, STICK_Y.1)]);
        assert!(!is_snap_gun(&set));
    }

    #[test]
    fn the_garage_door_is_found_by_both_right_stick_controls_and_not_by_the_snap_guns() {
        let mut garage = ON_FOOT.to_vec();
        garage.extend([GARAGE_X, GARAGE_Y]);
        assert!(is_garage(&garage));
        assert!(!is_snap_gun(&garage));
        for one in [GARAGE_X, GARAGE_Y] {
            let mut set = ON_FOOT.to_vec();
            set.push(one);
            assert!(!is_garage(&set), "{one:x?} alone");
        }
        let mut snap = ON_FOOT.to_vec();
        snap.extend([STICK_X, STICK_Y]);
        assert!(!is_garage(&snap));
        // The same hashes on the other stick's sources are not the step.
        let swapped = [(0x3013, GARAGE_X.1), (0x3012, GARAGE_Y.1)];
        assert!(!is_garage(&swapped));
    }

    /// The steps and the prompts' device are shared by the whole process.
    static SHARED: Mutex<()> = Mutex::new(());

    #[test]
    fn a_rev_straight_after_a_car_start_shows_its_own_prompt() {
        use crate::revstep::{REV_CONTROLS, THROTTLE_SOURCE};
        use jaxe_game::prompts::{
            Device, GARAGE_DRIVING_FRAME, REV_FRAME, driving_keys, select_device, visible_frame,
        };
        let _shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        let waiting: Vec<Seen> = REV_CONTROLS
            .into_iter()
            .filter(|c| c.0 != THROTTLE_SOURCE)
            .collect();
        select_device(Device::Keyboard);
        driving_keys(true);
        update(&[GARAGE_X, GARAGE_Y], false, false);
        assert_eq!(visible_frame(), GARAGE_DRIVING_FRAME);
        // Until the rev itself runs, the car start's prompt fades out as usual.
        for controls in [&REV_CONTROLS[..], &waiting] {
            update(controls, false, false);
            assert!(!garage_active() && !crate::revstep::active());
            assert_eq!(visible_frame(), GARAGE_DRIVING_FRAME);
        }
        update(&REV_CONTROLS, false, false);
        assert!(crate::revstep::active());
        assert_eq!(visible_frame(), REV_FRAME);
        // The car start's prompt does not come back between two tries.
        update(&waiting, false, false);
        assert_eq!(visible_frame(), REV_FRAME);
        // A controller keeps its own prompts.
        select_device(Device::Xbox);
        update(&REV_CONTROLS, false, false);
        assert_eq!(visible_frame(), Device::Xbox as u32);
        update(&[], false, true);
        update(&[], false, false);
        driving_keys(false);
    }

    #[test]
    fn the_active_step_selects_the_stick_and_prompt_until_pause_or_driving() {
        use crate::modules::gameinput::right_stick_mouse_active;
        use jaxe_game::prompts::{
            Device, GARAGE_FRAME, SNAP_GUN_FRAME, select_device, visible_frame,
        };
        let _shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        select_device(Device::Keyboard);
        assert!(!right_stick_mouse_active());
        update(&[STICK_X, STICK_Y], true, false);
        assert!(active());
        assert!(!garage_active());
        assert_eq!(visible_frame(), SNAP_GUN_FRAME);
        assert!(right_stick_mouse_active());
        update(&[GARAGE_X, GARAGE_Y], true, false);
        assert!(garage_active());
        assert!(!active());
        assert_eq!(visible_frame(), GARAGE_FRAME);
        update(&[GARAGE_X, GARAGE_Y], true, true);
        assert!(!garage_active());
        assert_eq!(visible_frame(), Device::Keyboard as u32);
        update(&[STICK_X, STICK_Y], false, false);
        assert!(!active());
        assert!(!right_stick_mouse_active());
        assert_eq!(visible_frame(), Device::Keyboard as u32);
        // Starting a car asks for the garage door's controls from the seat.
        update(&[GARAGE_X, GARAGE_Y], false, false);
        assert!(garage_active());
        assert!(!active());
        assert_eq!(visible_frame(), GARAGE_FRAME);
        assert!(!two_sticks_active());
        // Hacking a car: the mouse has the right stick and the keys the left one.
        update(&TWO_STICKS, false, false);
        assert!(two_sticks_active());
        assert!(garage_active());
        assert!(!active());
        assert_eq!(visible_frame(), GARAGE_FRAME);
        for missing in 0..TWO_STICKS.len() {
            let mut three = TWO_STICKS.to_vec();
            three.remove(missing);
            update(&three, false, false);
            assert!(!two_sticks_active() && !garage_active(), "without {missing}");
        }
        update(&TWO_STICKS, false, false);
        update(&TWO_STICKS, false, true);
        assert!(!two_sticks_active() && !garage_active());
        // Other seated controls end a step, and a pause takes its prompt away.
        update(&[GARAGE_X, GARAGE_Y], false, false);
        update(&ON_FOOT, false, false);
        assert!(!garage_active());
        update(&[GARAGE_X, GARAGE_Y], false, true);
        assert!(!garage_active());
        assert_eq!(visible_frame(), Device::Keyboard as u32);
        select_device(Device::Xbox);
    }
}
