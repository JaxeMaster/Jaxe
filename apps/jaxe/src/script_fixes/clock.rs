//! Simulation-time rules adapted from EngineHook 3.2 script_fixes/clock.rs
//! and time.rs, GPL-3.0-or-later. Frame generation never advances this clock.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use super::data::RULES;

const BASE: f64 = 1.0 / 30.0;
const HISTORY: usize = 8192;

#[derive(Clone, Copy)]
pub(super) enum Rule {
    Count(f32),
    Mark(f32),
    Step(f32),
    Share(f32),
    Power(f32),
}

impl Rule {
    fn original(self) -> u32 {
        match self {
            Self::Count(k) | Self::Mark(k) => k as u32,
            Self::Step(k) | Self::Share(k) | Self::Power(k) => k.to_bits(),
        }
    }

    fn value(self, clock: &Clock, last: u32) -> u32 {
        let scale = clock.step / BASE;
        let f = match self {
            Self::Count(k) | Self::Mark(k) => {
                let mut n = clock.frames(f64::from(k) * BASE);
                if n.abs_diff(k as u32) <= k as u32 / 100 {
                    n = k as u32;
                }
                // Equality tests can miss a moving threshold. Keep the
                // previous mark while the estimate is within one eighth.
                if matches!(self, Self::Mark(_)) && n.abs_diff(last) <= last / 8 {
                    return last;
                }
                return n;
            }
            _ if (scale - 1.0).abs() <= 0.01 => return self.original(),
            Self::Step(k) => f64::from(k) * scale,
            Self::Share(k) => 1.0 - (1.0 - f64::from(k)).powf(scale),
            Self::Power(k) => f64::from(k).powf(scale),
        };
        (f as f32).to_bits()
    }
}

pub(super) struct Clock {
    end: Vec<f64>,
    head: usize,
    step: f64,
}

impl Clock {
    pub(super) fn new() -> Self {
        Self {
            end: (0..HISTORY)
                .map(|i| (i as f64 - HISTORY as f64 + 1.0) * BASE)
                .collect(),
            head: HISTORY - 1,
            step: BASE,
        }
    }

    fn tick(&mut self, step: f32) -> bool {
        if !(step > 0.0 && step < 1.0) {
            return false;
        }
        self.step = f64::from(step);
        let now = self.end[self.head] + self.step;
        self.head = (self.head + 1) % HISTORY;
        self.end[self.head] = now;
        true
    }

    fn frames(&self, duration: f64) -> u32 {
        let elapsed = |n| self.end[self.head] - self.end[(self.head + HISTORY - n) % HISTORY];
        let (mut lo, mut hi) = (1, HISTORY - 1);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if elapsed(mid) >= duration {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        // Round at the frame that straddles the requested duration. The
        // latest frame can be much longer or shorter than that frame.
        if lo > 1 && duration - elapsed(lo - 1) <= elapsed(lo) - duration {
            lo -= 1;
        }
        lo as u32
    }
}

// One byte selects a slot. The table covers the complete operand domain.
// Scripts read one aligned value at a time through the two interpreter handlers.
pub(super) static VALUES: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
static ACTIVE: AtomicU64 = AtomicU64::new(0);
const _: () = assert!(RULES.len() <= 64);

pub(super) fn activate(slot: u8) {
    ACTIVE.fetch_or(1_u64 << slot, Relaxed);
}

pub(super) fn initialize() -> Mutex<Clock> {
    for (place, rule) in VALUES.iter().zip(RULES) {
        place.store(rule.original(), Relaxed);
    }
    Mutex::new(Clock::new())
}

pub(super) fn advance(clock: &Mutex<Clock>, step: f32) {
    let mut clock = clock.lock().unwrap_or_else(|e| e.into_inner());
    if !clock.tick(step) {
        return;
    }
    let mut active = ACTIVE.load(Relaxed);
    while active != 0 {
        let i = active.trailing_zeros() as usize;
        active &= active - 1;
        let place = &VALUES[i];
        place.store(RULES[i].value(&clock, place.load(Relaxed)), Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_and_pause_preserve_durations_and_do_not_accumulate_generated_frames() {
        for rate in [30, 60, 120] {
            let mut clock = Clock::new();
            for _ in 0..9000 {
                clock.tick(1.0 / rate as f32);
            }
            let before = clock.head;
            for step in [0.0, -0.5, f32::NAN, f32::INFINITY, 1.0] {
                assert!(!clock.tick(step));
            }
            assert_eq!(clock.head, before);
            for &rule in RULES {
                let value = rule.value(&clock, rule.original());
                if rate == 30 {
                    assert_eq!(value, rule.original());
                }
                let k = f32::from_bits(value);
                let ticks = rate / 30;
                let equivalent = match rule {
                    Rule::Count(n) | Rule::Mark(n) => {
                        assert_eq!(value, n as u32 * ticks as u32);
                        continue;
                    }
                    Rule::Step(_) => k * ticks as f32,
                    Rule::Share(_) => 1.0 - (1.0 - k).powi(ticks),
                    Rule::Power(_) => k.powi(ticks),
                };
                assert!((equivalent - f32::from_bits(rule.original())).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn mixed_frame_times_count_elapsed_history_and_marks_resist_small_changes() {
        let mut clock = Clock::new();
        for _ in 0..100 {
            clock.tick(1.0 / 60.0);
            clock.tick(1.0 / 30.0);
        }
        assert_eq!(Rule::Count(30.0).value(&clock, 0), 40);
        assert_eq!(Rule::Mark(30.0).value(&clock, 41), 41);
        assert_eq!(Rule::Mark(30.0).value(&clock, 60), 40);
        clock.tick(1.0 / 60.0);
        assert_eq!(Rule::Count(30.0).value(&clock, 0), 40);
        assert_eq!(clock.frames(0.0), 1);
        assert_eq!(clock.frames(1000.0), HISTORY as u32 - 1);
    }
}
