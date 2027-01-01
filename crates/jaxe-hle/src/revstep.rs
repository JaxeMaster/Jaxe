//! The car rev event (build 1.0.2.1), found from the title's own controls, so
//! that on mouse and keyboard the throttle can be left at one level: W raises
//! it, S lowers it (`modules::gameinput::analog`), and the throttle's prompt
//! shows both keys.
//!
//! In the event the title has exactly [`REV_CONTROLS`] up, in a car. The hold
//! to start the car just before it has the very same controls, and the title
//! takes the throttle away between the two, so the first time it is up in the
//! scene is taken as the start and left alone.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::snapgun::Linger;

/// One active control: the pad source it is read from and the control's hash.
type Seen = (u32, u32);

pub(crate) const THROTTLE_SOURCE: u32 = 0x300c;

/// Every stick and trigger control of the event, sorted as the snapshot is.
/// None of them alone is particular to it, so the whole set is matched.
pub(crate) const REV_CONTROLS: [Seen; 21] = [
    (0x3001, 0x9e9c_0ee4),
    (0x3002, 0xcf8a_4eca),
    (0x3004, 0x9efb_5650),
    (0x3004, 0xfefa_b9b4),
    (0x3006, 0xcdc4_e4e9),
    (0x3007, 0x7f8d_09b8),
    (0x3008, 0x098c_0832),
    (0x300b, 0xbdb8_d6f3),
    (0x300c, 0x5b9f_d4e2),
    (0x300c, 0xb9f5_44b0),
    (0x300d, 0x0b7b_f12d),
    (0x300d, 0x9959_a6f0),
    (0x300e, 0x064d_1698),
    (0x300e, 0xe31c_6a41),
    (0x300f, 0xd82e_0bd2),
    (0x3012, 0x08f8_bc6d),
    (0x3012, 0xa1eb_1353),
    (0x3012, 0xa987_235f),
    (0x3013, 0x8ed9_2e16),
    (0x3013, 0xc065_1d40),
    (0x3013, 0xd204_7988),
];

#[derive(Debug)]
struct Scene {
    throttle_up: bool,
    started: bool,
}

impl Scene {
    const fn new() -> Self {
        Self {
            throttle_up: false,
            started: false,
        }
    }

    /// Whether the rev is running now.
    fn step(&mut self, controls: &[Seen], on_foot: bool) -> bool {
        // The scene without its throttle, as between the start and the rev.
        let waiting = controls
            .iter()
            .eq(REV_CONTROLS.iter().filter(|c| c.0 != THROTTLE_SOURCE));
        if on_foot || (controls != REV_CONTROLS && !waiting) {
            *self = Self::new();
            return false;
        }
        if waiting {
            self.started |= self.throttle_up;
        }
        self.throttle_up = !waiting;
        self.throttle_up && self.started
    }
}

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether the rev event is running now.
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn set_active(on: bool) {
    if ACTIVE.swap(on, Ordering::Relaxed) != on {
        tracing::info!(on, "car rev: step {}", if on { "started" } else { "ended" });
    }
}

/// Takes the input-update hook's snapshot. A pause keeps what the scene has
/// seen, so the rev goes on after it.
pub(crate) fn update(controls: &[Seen], on_foot: bool, paused: bool) {
    static STATE: Mutex<(Scene, Linger)> = Mutex::new((Scene::new(), Linger::new()));
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let (scene, prompt) = &mut *state;
    if paused {
        prompt.clear();
        jaxe_game::prompts::set_rev(false);
        return;
    }
    let rev = scene.step(controls, on_foot);
    set_active(rev);
    // The prompt keeps both keys while it fades out, as for the break-ins.
    jaxe_game::prompts::set_rev(prompt.shows(rev, Instant::now()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting() -> Vec<Seen> {
        REV_CONTROLS
            .iter()
            .copied()
            .filter(|c| c.0 != THROTTLE_SOURCE)
            .collect()
    }

    #[test]
    fn the_first_throttle_is_the_start_and_the_next_ones_are_the_rev() {
        assert!(REV_CONTROLS.is_sorted());
        assert_eq!(waiting().len(), 19);
        let mut scene = Scene::new();
        assert!(!scene.step(&waiting(), false));
        assert!(!scene.step(&REV_CONTROLS, false), "the hold to start");
        assert!(!scene.step(&REV_CONTROLS, false), "still starting");
        assert!(!scene.step(&waiting(), false));
        assert!(scene.step(&REV_CONTROLS, false), "the rev");
        assert!(!scene.step(&waiting(), false));
        assert!(scene.step(&REV_CONTROLS, false), "another try");
    }

    #[test]
    fn leaving_the_scene_forgets_the_start() {
        let mut more = REV_CONTROLS.to_vec();
        more.push((0x3013, 0xffff_ffff));
        for (controls, on_foot) in [
            (&REV_CONTROLS[..], true),
            (&REV_CONTROLS[1..], false),
            (&more[..], false),
            (&[][..], false),
        ] {
            let mut scene = Scene::new();
            scene.step(&REV_CONTROLS, false);
            scene.step(&waiting(), false);
            assert!(!scene.step(controls, on_foot));
            assert!(!scene.step(&REV_CONTROLS, false), "a new start");
        }
    }
}
