//! Partial trigger pulls from mouse and keyboard, which are otherwise 0 or 1.
//!
//! - While the safe drill runs (`crate::drillhook`), holding LT or RT raises the
//!   trigger gradually and letting go lowers it.
//! - Holding a light-trigger key (`LightLT`, `LightRT`) holds its trigger at half,
//!   moved by the trim keys. This needs no detection.
//! - In the driver's seat LightRT starts at the configured percentage.
//!   A tap changes the throttle by
//!   a fixed amount so a short press cannot cut the revs to zero.
//! - In the car rev event (`crate::revstep`) the right trigger stays where it
//!   is put: the throttle raises it and the brake lowers it.
//! - `FullRT` is a full right trigger at once, during the drill only: hooking the
//!   cable reports the same controls as drilling, so a click there would ramp.
//!
//! Ported from VODKA (<https://github.com/skuza-oss/vodka>, GPL-3.0-or-later),
//! `AnalogTriggers` in its `mnk.rs`.

const RISE_PER_S: f32 = 0.8;
const FALL_PER_S: f32 = 0.6;
const LIGHT_START: f32 = 0.5;
/// Seconds for a trim key to take a light pull from nothing to full.
const TRIM_SWEEP_S: f32 = 0.8;
const MAX_STEP_S: f32 = 0.1;

/// One trigger's keys as held now, `[LT, RT]` in every array.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Keys {
    pub light: [bool; 2],
    pub less: [bool; 2],
    pub more: [bool; 2],
    pub full_rt: bool,
    pub light_rt_start: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Off,
    OnFoot,
    Drill,
    Throttle,
    /// The car rev event: the right trigger stays where it is put.
    Rev,
}

#[derive(Debug, Default)]
pub(super) struct AnalogTriggers {
    /// The ramp's level while a trigger is scripted.
    level: [f32; 2],
    scripted: [bool; 2],
    /// The light pull while its key is held.
    light: [Option<f32>; 2],
    throttle: Option<Throttle>,
    /// The rev event's level.
    rev: Option<Throttle>,
}

/// The repair gauge needs finer control than a drill. Allow one small step
/// per tap, then a slow continuous adjustment if the key stays down.
#[derive(Clone, Copy, Debug)]
struct Throttle {
    level: f32,
    direction: i8,
    delay_s: f32,
}

impl Throttle {
    fn adjust(&mut self, dt: f32, less: bool, more: bool) -> f32 {
        const TAP: f32 = 0.02;
        const HOLD_DELAY_S: f32 = 0.2;
        const SWEEP_S: f32 = 3.2;
        let direction = i8::from(more) - i8::from(less);
        if direction == 0 {
            self.direction = 0;
            return self.level;
        }
        let change = if direction != self.direction {
            self.direction = direction;
            self.delay_s = HOLD_DELAY_S;
            TAP
        } else {
            let dt = dt.clamp(0.0, MAX_STEP_S);
            let wait = self.delay_s.min(dt);
            self.delay_s -= wait;
            (dt - wait) / SWEEP_S
        };
        self.level = (self.level + f32::from(direction) * change).clamp(0.0, 1.0);
        self.level
    }
}

impl AnalogTriggers {
    /// Keep driver trim separate from the on-foot ramp. Releasing LightRT,
    /// losing focus or changing seats drops the previous throttle setting.
    pub(super) fn step(
        &mut self,
        dt: f32,
        mode: Mode,
        digital: [f32; 2],
        keys: Keys,
    ) -> [f32; 2] {
        if mode == Mode::Off {
            *self = Self::default();
            return digital;
        }
        if mode != Mode::Rev {
            self.rev = None;
        }
        // Light RT temporarily overrides the rev gauge without losing its W/S level.
        if mode == Mode::Throttle || (mode == Mode::Rev && keys.light[1]) {
            let throttle = self.throttle.get_or_insert_with(|| Throttle {
                level: f32::from(keys.light_rt_start) / 100.0,
                direction: 0,
                delay_s: 0.0,
            });
            let brake = if mode == Mode::Rev { 0.0 } else { digital[0] };
            return [brake, throttle.adjust(dt, keys.less[1], keys.more[1])];
        }
        if mode == Mode::Rev {
            // The throttle raises, the brake lowers and is not passed on, and
            // the level stays when both are let go.
            self.throttle = None;
            let rev = self.rev.get_or_insert(Throttle {
                level: 0.0,
                direction: 0,
                delay_s: 0.0,
            });
            return [0.0, rev.adjust(dt, digital[0] > 0.0, digital[1] > 0.0)];
        }
        if self.throttle.is_some() {
            *self = Self::default();
        }
        let drill = mode == Mode::Drill;
        let dt = dt.clamp(0.0, MAX_STEP_S);
        let mut out: [f32; 2] = std::array::from_fn(|i| {
            let held = digital[i] > 0.0;
            self.light[i] = keys.light[i].then(|| match self.light[i] {
                None => LIGHT_START,
                Some(p) => {
                    let dir = f32::from(i8::from(keys.more[i]) - i8::from(keys.less[i]));
                    (p + dir * dt / TRIM_SWEEP_S).clamp(0.0, 1.0)
                }
            });
            // A button still down when the drill ends stays on the ramp until it is
            // let go: it would otherwise jump to a full pull (or fire the gun).
            self.scripted[i] = drill || (self.scripted[i] && held);
            if self.scripted[i] {
                let rate = if held { RISE_PER_S } else { -FALL_PER_S };
                self.level[i] = (self.level[i] + rate * dt).clamp(0.0, 1.0);
                self.light[i].unwrap_or(self.level[i])
            } else {
                self.level[i] = 0.0;
                digital[i].max(self.light[i].unwrap_or(0.0))
            }
        });
        if drill && keys.full_rt {
            out[1] = 1.0;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Keys = Keys {
        light: [false; 2],
        less: [false; 2],
        more: [false; 2],
        full_rt: false,
        light_rt_start: 50,
    };
    const RT_DOWN: [f32; 2] = [0.0, 1.0];
    const UP: [f32; 2] = [0.0, 0.0];

    fn run(a: &mut AnalogTriggers, frames: u32, drill: bool, digital: [f32; 2], keys: Keys) -> [f32; 2] {
        let mut out = [0.0; 2];
        let mode = if drill { Mode::Drill } else { Mode::OnFoot };
        for _ in 0..frames {
            out = a.step(0.01, mode, digital, keys);
        }
        out
    }

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 0.001, "{a} is not {b}");
    }

    #[test]
    fn the_rev_level_starts_at_nothing_and_stays_when_the_keys_are_let_go() {
        let mut a = AnalogTriggers::default();
        near(a.step(0.01, Mode::Rev, UP, NONE)[1], 0.0);
        near(a.step(0.01, Mode::Rev, RT_DOWN, NONE)[1], 0.02);
        near(a.step(5.0, Mode::Rev, UP, NONE)[1], 0.02);
        near(a.step(0.01, Mode::Rev, RT_DOWN, NONE)[1], 0.04);
        near(a.step(0.01, Mode::Rev, UP, NONE)[1], 0.04);
        // The brake key lowers it and is not passed on.
        let out = a.step(0.01, Mode::Rev, [1.0, 0.0], NONE);
        near(out[0], 0.0);
        near(out[1], 0.02);
        // Leaving the event drops the level.
        a.step(0.01, Mode::Off, UP, NONE);
        near(a.step(0.01, Mode::Rev, UP, NONE)[1], 0.0);
    }

    #[test]
    fn light_rt_overrides_the_rev_level_only_while_held() {
        let mut a = AnalogTriggers::default();
        let hold = Keys {
            light: [false, true],
            light_rt_start: 25,
            ..NONE
        };
        let less = Keys { less: [false, true], ..hold };
        near(a.step(0.01, Mode::Rev, RT_DOWN, NONE)[1], 0.02);
        assert_eq!(a.step(0.01, Mode::Rev, [1.0, 0.0], hold), [0.0, 0.25]);
        near(a.step(0.01, Mode::Rev, UP, less)[1], 0.23);
        near(a.step(0.01, Mode::Rev, UP, hold)[1], 0.23);
        near(a.step(0.01, Mode::Rev, UP, NONE)[1], 0.02);
        near(a.step(0.01, Mode::Rev, UP, hold)[1], 0.25);
        near(a.step(0.01, Mode::Rev, RT_DOWN, NONE)[1], 0.04);
    }

    #[test]
    fn driver_trim_has_one_step_per_tap_then_sweeps_slowly_and_clamps() {
        let mut a = AnalogTriggers::default();
        let mut sample = |dt, less, more| {
            let keys = Keys {
                light: [false, true],
                less: [false, less],
                more: [false, more],
                ..NONE
            };
            a.step(dt, Mode::Throttle, UP, keys)[1]
        };
        near(sample(0.01, false, false), 0.5);
        near(sample(0.01, true, false), 0.48);
        for _ in 0..20 {
            near(sample(0.01, true, false), 0.48);
        }
        near(sample(5.0, true, false), 0.44875);
        near(sample(0.1, true, true), 0.44875);
        for _ in 0..40 {
            sample(0.1, true, false);
        }
        near(sample(0.1, false, false), 0.0);
        for _ in 0..40 {
            sample(0.1, false, true);
        }
        near(sample(0.1, false, false), 1.0);
    }

    #[test]
    fn losing_focus_or_switching_to_on_foot_controls_clears_driver_trim() {
        let mut a = AnalogTriggers::default();
        let hold = Keys {
            light: [false, true],
            ..NONE
        };
        let less = Keys {
            less: [false, true],
            ..hold
        };
        near(a.step(0.01, Mode::Throttle, UP, less)[1], 0.48);
        assert_eq!(a.step(0.01, Mode::Off, UP, hold), UP);
        near(a.step(0.01, Mode::Throttle, UP, hold)[1], 0.5);
        near(a.step(0.01, Mode::Throttle, UP, less)[1], 0.48);
        near(a.step(0.01, Mode::OnFoot, UP, hold)[1], 0.5);
        near(a.step(0.01, Mode::OnFoot, UP, less)[1], 0.4875);
        near(a.step(0.01, Mode::Throttle, UP, hold)[1], 0.5);
    }

    #[test]
    fn outside_the_drill_triggers_are_as_bound() {
        let mut a = AnalogTriggers::default();
        assert_eq!(run(&mut a, 1, false, RT_DOWN, NONE), RT_DOWN);
        assert_eq!(run(&mut a, 1, false, UP, NONE), UP);
    }

    #[test]
    fn a_held_trigger_rises_and_a_released_one_falls() {
        let mut a = AnalogTriggers::default();
        near(run(&mut a, 50, true, RT_DOWN, NONE)[1], 0.4);
        near(run(&mut a, 50, true, UP, NONE)[1], 0.1);
    }

    #[test]
    fn the_ramp_stops_at_both_ends() {
        let mut a = AnalogTriggers::default();
        near(run(&mut a, 300, true, RT_DOWN, NONE)[1], 1.0);
        near(run(&mut a, 300, true, UP, NONE)[1], 0.0);
    }

    #[test]
    fn the_triggers_ramp_apart() {
        let mut a = AnalogTriggers::default();
        let out = run(&mut a, 50, true, RT_DOWN, NONE);
        near(out[0], 0.0);
    }

    #[test]
    fn a_long_frame_is_capped() {
        let mut a = AnalogTriggers::default();
        near(a.step(5.0, Mode::Drill, RT_DOWN, NONE)[1], 0.08);
    }

    #[test]
    fn a_button_held_past_the_end_of_the_drill_does_not_jump_to_full() {
        let mut a = AnalogTriggers::default();
        run(&mut a, 50, true, RT_DOWN, NONE);
        let out = run(&mut a, 1, false, RT_DOWN, NONE);
        assert!(out[1] > 0.4 && out[1] < 0.42);
        assert_eq!(run(&mut a, 1, false, UP, NONE), UP);
        assert_eq!(run(&mut a, 1, false, RT_DOWN, NONE), RT_DOWN);
    }

    #[test]
    fn going_inactive_resets() {
        let mut a = AnalogTriggers::default();
        run(&mut a, 100, true, RT_DOWN, NONE);
        assert_eq!(a.step(0.01, Mode::Off, UP, NONE), UP);
        near(run(&mut a, 1, true, RT_DOWN, NONE)[1], 0.008);
    }

    #[test]
    fn a_light_key_starts_at_half_and_trims() {
        let mut a = AnalogTriggers::default();
        let hold = Keys { light: [false, true], ..NONE };
        near(run(&mut a, 1, false, UP, hold)[1], 0.5);
        let more = Keys { more: [false, true], ..hold };
        near(run(&mut a, 16, false, UP, more)[1], 0.7);
        let less = Keys { less: [false, true], ..hold };
        near(run(&mut a, 32, false, UP, less)[1], 0.3);
        near(run(&mut a, 20, false, UP, hold)[1], 0.3);
        near(run(&mut a, 1, false, UP, NONE)[1], 0.0);
        near(run(&mut a, 1, false, UP, hold)[1], 0.5);
    }

    #[test]
    fn full_rt_is_immediate_in_the_drill_and_nothing_outside_it() {
        let full = Keys { full_rt: true, ..NONE };
        let mut a = AnalogTriggers::default();
        assert_eq!(run(&mut a, 1, true, UP, full), [0.0, 1.0]);
        assert_eq!(run(&mut a, 1, true, UP, NONE), UP);
        assert_eq!(run(&mut a, 1, false, UP, full), UP);
    }

    #[test]
    fn a_light_key_overrides_the_ramp_in_the_drill() {
        let mut a = AnalogTriggers::default();
        let hold = Keys { light: [false, true], ..NONE };
        near(run(&mut a, 200, true, RT_DOWN, hold)[1], 0.5);
    }
}
