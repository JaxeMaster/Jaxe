//! The radio on the scroll wheel, as the Windows build has it (its `native_mouse.rs`, ported there
//! from another GPL-3.0 project, GPL-3.0-or-later): a notch at the wheel of a car holds d-pad left
//! until the radio wheel shows, each notch then steps one station, and the wheel closes by itself.

use super::{LEFT, LEFT_SHOULDER, RIGHT_SHOULDER};
use std::collections::VecDeque;

/// A radio wheel that has not come up by then is not coming (no radio in this vehicle).
const OPEN_MS: u64 = 750;
/// The wheel takes no station step in its first moments.
const SETTLE_MS: u64 = 100;
/// How long it stays up after the last step.
const STAY_MS: u64 = 1000;
const STEP_MS: u64 = 70;
const GAP_MS: u64 = 40;
const QUEUED: usize = 16;

#[derive(Default)]
pub(super) struct RadioScroll {
    /// The button of each notch not stepped yet.
    notches: VecDeque<u32>,
    step: Option<(u32, u64)>,
    free_at: u64,
    opening: Option<u64>,
    shown: Option<u64>,
    close_at: u64,
    /// Let go of, and its wheel still on screen: notches wait for it to go.
    closing: bool,
}

impl RadioScroll {
    /// The buttons the pad holds for it now; `None` when the notches are not the radio's: not
    /// `driving`, or a wheel is `up` that the player opened with its key.
    pub(super) fn poll(&mut self, notches: i32, up: bool, driving: bool, ms: u64) -> Option<u32> {
        self.closing &= up;
        if !driving || (up && self.opening.is_none() && !self.closing) {
            *self = Self::default();
            return None;
        }
        let gone = self.shown.is_some() && !up;
        let late = self.shown.is_none() && self.opening.is_some_and(|at| ms.saturating_sub(at) >= OPEN_MS);
        if gone || late {
            *self = Self::default();
        }
        let button = if notches > 0 { RIGHT_SHOULDER } else { LEFT_SHOULDER };
        let room = QUEUED - self.notches.len();
        self.notches.extend(std::iter::repeat_n(button, room.min(notches.unsigned_abs() as usize)));
        if gone || late || self.closing {
            return Some(0);
        }
        if !up {
            if self.notches.is_empty() {
                return Some(0);
            }
            self.opening.get_or_insert(ms);
            return Some(LEFT);
        }
        if ms.saturating_sub(*self.shown.get_or_insert(ms)) < SETTLE_MS {
            return Some(LEFT);
        }
        if let Some(button) = self.step(ms) {
            self.close_at = ms + STAY_MS;
            return Some(LEFT | button);
        }
        if self.notches.is_empty() && ms >= self.close_at {
            *self = Self { closing: true, ..Self::default() };
            return Some(0);
        }
        Some(LEFT)
    }

    fn step(&mut self, ms: u64) -> Option<u32> {
        if let Some((button, until)) = self.step {
            if ms < until {
                return Some(button);
            }
            self.step = None;
            self.free_at = until + GAP_MS;
        }
        if ms < self.free_at {
            return None;
        }
        let button = self.notches.pop_front()?;
        self.step = Some((button, ms + STEP_MS));
        Some(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_for_the_wheel_then_steps_and_lets_go() {
        let mut radio = RadioScroll::default();
        assert_eq!(radio.poll(0, false, true, 0), Some(0));
        assert_eq!(radio.poll(1, false, true, 1), Some(LEFT));
        assert_eq!(radio.poll(-1, true, true, 100), Some(LEFT));
        for (ms, buttons) in [
            (199, LEFT),
            (200, LEFT | RIGHT_SHOULDER),
            (280, LEFT),
            (320, LEFT | LEFT_SHOULDER),
            (400, LEFT),
            (1319, LEFT),
            (1320, 0),
        ] {
            assert_eq!(radio.poll(0, true, true, ms), Some(buttons), "at {ms} ms");
        }
    }

    #[test]
    fn a_notch_while_it_is_up_keeps_it_up() {
        let mut radio = RadioScroll::default();
        assert_eq!(radio.poll(1, false, true, 1), Some(LEFT));
        assert_eq!(radio.poll(0, true, true, 20), Some(LEFT));
        assert_eq!(radio.poll(0, true, true, 120), Some(LEFT | RIGHT_SHOULDER));
        assert_eq!(radio.poll(0, true, true, 500), Some(LEFT));
        assert_eq!(radio.poll(-1, true, true, 900), Some(LEFT | LEFT_SHOULDER));
        assert_eq!(radio.poll(0, true, true, 1200), Some(LEFT));
        assert_eq!(radio.poll(0, true, false, 1201), None, "a menu, or out of the seat");
    }

    #[test]
    fn no_wheel_in_time_gives_up_and_leaves_the_next_notch_free() {
        let mut radio = RadioScroll::default();
        assert_eq!(radio.poll(1, false, true, 1), Some(LEFT));
        assert_eq!(radio.poll(0, false, true, 750), Some(LEFT));
        assert_eq!(radio.poll(0, false, true, 751), Some(0));
        assert_eq!(radio.poll(0, false, true, 760), Some(0));
        assert_eq!(radio.poll(1, false, true, 800), Some(LEFT));
    }

    #[test]
    fn a_wheel_opened_by_its_key_keeps_its_notches() {
        let mut radio = RadioScroll::default();
        assert_eq!(radio.poll(1, true, true, 1), None);
        assert_eq!(radio.poll(1, false, false, 2), None);
    }

    #[test]
    fn a_notch_while_it_closes_opens_it_again() {
        let mut radio = RadioScroll::default();
        for (notches, up, ms) in [(1, false, 0), (0, true, 10), (0, true, 110), (0, true, 180)] {
            radio.poll(notches, up, true, ms);
        }
        assert_eq!(radio.poll(0, true, true, 1110), Some(0), "closes");
        assert_eq!(radio.poll(1, true, true, 1120), Some(0), "still on screen");
        assert_eq!(radio.poll(0, false, true, 1180), Some(LEFT), "gone: d-pad left again");
    }
}
