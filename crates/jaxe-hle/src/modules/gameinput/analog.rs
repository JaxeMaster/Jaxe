//! Partial trigger pulls from mouse and keyboard, which are otherwise 0 or 1.
//!
//! - While the safe drill runs (`crate::drillhook`), holding LT or RT raises the
//!   trigger gradually and letting go lowers it.
//! - Holding a light-trigger key (`LightLT`, `LightRT`) holds its trigger at half,
//!   moved by the trim keys. This needs no detection.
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
}

#[derive(Debug, Default)]
pub(super) struct AnalogTriggers {
    /// The ramp's level while a trigger is scripted.
    level: [f32; 2],
    scripted: [bool; 2],
    /// The light pull while its key is held.
    light: [Option<f32>; 2],
}

impl AnalogTriggers {
    /// `digital` is what mouse and keyboard ask of LT and RT by their ordinary
    /// bindings; the result is what the title gets instead.
    pub(super) fn step(
        &mut self,
        dt: f32,
        active: bool,
        drill: bool,
        digital: [f32; 2],
        keys: Keys,
    ) -> [f32; 2] {
        if !active {
            *self = Self::default();
            return digital;
        }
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
    };
    const RT_DOWN: [f32; 2] = [0.0, 1.0];
    const UP: [f32; 2] = [0.0, 0.0];

    fn run(a: &mut AnalogTriggers, frames: u32, drill: bool, digital: [f32; 2], keys: Keys) -> [f32; 2] {
        let mut out = [0.0; 2];
        for _ in 0..frames {
            out = a.step(0.01, true, drill, digital, keys);
        }
        out
    }

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 0.001, "{a} is not {b}");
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
        near(a.step(5.0, true, true, RT_DOWN, NONE)[1], 0.08);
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
        assert_eq!(a.step(0.01, false, true, UP, NONE), UP);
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
