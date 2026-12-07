//! The host's clock, kept running on the guest.
//!
//! The host says its time of day once a second. The game's clock runs several game
//! seconds a real second, and the guest's own runs at another rate (seen in the game:
//! 2 game minutes ahead after 40 s), so setting the guest's to what was last heard
//! leaves it seconds old and swinging. Instead the last reading is run on by the time
//! since it came, at the rate the readings themselves show.

/// Game seconds a real millisecond, until the readings show it (seen in the game:
/// about 8 game seconds a second).
pub const DEFAULT_RATE: f64 = 0.008;
/// A reading older than this says nothing about now.
pub const STALE_MS: u64 = 10_000;
const DAY: f64 = 86_400.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct HostClock {
    /// When the last reading came, and what it was (seconds of the day).
    last: Option<(u64, f64)>,
    rate: Option<f64>,
}

/// `a - b` in seconds of the day, the short way round midnight.
pub fn ahead_s(a: i32, b: i32) -> i32 {
    (a - b + 43_200).rem_euclid(86_400) - 43_200
}

impl HostClock {
    /// A reading of `seconds` of the day that came at `now_ms`.
    pub fn heard(&mut self, now_ms: u64, seconds: i32) {
        let seconds = f64::from(seconds.rem_euclid(86_400));
        if let Some((at, was)) = self.last {
            let real = now_ms.saturating_sub(at) as f64;
            let game = (seconds - was).rem_euclid(DAY);
            // A plain second or so of the clock running: not a skip, a pause or a late datagram.
            if (300.0..=5000.0).contains(&real) && game <= 600.0 {
                let shown = game / real;
                self.rate = Some(self.rate.map_or(shown, |rate| rate * 0.8 + shown * 0.2));
            }
        }
        self.last = Some((now_ms, seconds));
    }

    /// The host's seconds of the day at `now_ms`, if it was heard of late.
    pub fn now(&self, now_ms: u64) -> Option<i32> {
        let (at, seconds) = self.last?;
        let since = now_ms.saturating_sub(at);
        if since > STALE_MS {
            return None;
        }
        let rate = self.rate.unwrap_or(DEFAULT_RATE);
        Some((seconds + rate * since as f64).rem_euclid(DAY) as i32)
    }

    /// Game seconds a real millisecond, as the readings show (or the usual).
    pub fn rate(&self) -> f64 {
        self.rate.unwrap_or(DEFAULT_RATE)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_reading_runs_on_at_the_rate_the_readings_show() {
        let mut clock = HostClock::default();
        assert_eq!(clock.now(0), None);
        clock.heard(1000, 3600);
        // One reading: the usual rate.
        assert_eq!(clock.now(2000), Some(3608));
        // This host's clock runs 30 game seconds a second.
        for i in 1..=30 {
            clock.heard(1000 + i * 1000, 3600 + 30 * i as i32);
        }
        let now = clock.now(31_500).expect("heard of late");
        assert!((now - (3600 + 900 + 15)).abs() <= 1, "{now}");
        assert_eq!(clock.now(31_000 + STALE_MS + 1), None);
    }

    #[test]
    fn a_skip_of_the_clock_is_taken_but_not_as_its_rate() {
        let mut clock = HostClock::default();
        clock.heard(0, 100);
        clock.heard(1000, 108);
        clock.heard(2000, 40_000); // the host slept
        assert_eq!(clock.now(3000), Some(40_008));
        // Round midnight.
        clock.heard(3000, 86_396);
        assert_eq!(clock.now(4000), Some(4));
        assert_eq!(ahead_s(4, 86_396), 8);
        assert_eq!(ahead_s(86_396, 4), -8);
    }
}
