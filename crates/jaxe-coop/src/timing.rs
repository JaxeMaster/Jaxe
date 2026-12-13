//! How long each step of the tick takes. The tick runs inside the game's
//! frame, so a slow step is a stutter: each one over [`SLOW_US`] is reported
//! (a few per window), and every window ends with each step's mean and worst.

/// A step slower than this is reported.
pub const SLOW_US: u32 = 1000;
/// Slow steps reported per window before the rest are only counted.
const REPORTS_PER_WINDOW: u32 = 5;

pub struct Timing<const N: usize> {
    names: [&'static str; N],
    sum_us: [u64; N],
    max_us: [u32; N],
    slow: [u32; N],
    ticks: u32,
    reported: u32,
}

impl<const N: usize> Timing<N> {
    pub fn new(names: [&'static str; N]) -> Self {
        Self {
            names,
            sum_us: [0; N],
            max_us: [0; N],
            slow: [0; N],
            ticks: 0,
            reported: 0,
        }
    }

    /// Notes that `step` took `us`; the text to log if it was slow and this
    /// window still reports.
    pub fn add(&mut self, step: usize, us: u32) -> Option<String> {
        self.sum_us[step] += u64::from(us);
        self.max_us[step] = self.max_us[step].max(us);
        if us < SLOW_US {
            return None;
        }
        self.slow[step] += 1;
        self.reported += 1;
        (self.reported <= REPORTS_PER_WINDOW)
            .then(|| format!("{} took {:.2} ms", self.names[step], f64::from(us) / 1000.0))
    }

    pub fn end_tick(&mut self) {
        self.ticks += 1;
    }

    pub fn ticks(&self) -> u32 {
        self.ticks
    }

    /// The window's figures, as `step mean/worst µs (slow n)`, and a new window.
    pub fn take(&mut self) -> String {
        let ticks = u64::from(self.ticks.max(1));
        let mut text = String::new();
        for i in 0..N {
            if !text.is_empty() {
                text.push_str(", ");
            }
            text.push_str(&format!(
                "{} {}/{}",
                self.names[i],
                self.sum_us[i] / ticks,
                self.max_us[i]
            ));
            if self.slow[i] != 0 {
                text.push_str(&format!(" (slow {})", self.slow[i]));
            }
        }
        *self = Self::new(self.names);
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_steps_are_reported_a_few_times_and_all_counted() {
        let mut t = Timing::new(["read", "ghost"]);
        assert_eq!(t.add(0, 40), None);
        assert_eq!(t.add(1, 1500).as_deref(), Some("ghost took 1.50 ms"));
        t.end_tick();
        for _ in 0..10 {
            t.add(0, 60);
            let _ = t.add(1, 2000);
            t.end_tick();
        }
        assert_eq!(t.add(1, 9000), None, "past the window's reports");
        assert_eq!(t.ticks(), 11);
        assert_eq!(t.take(), "read 58/60, ghost 2772/9000 (slow 12)");
        assert_eq!(t.ticks(), 0);
        assert_eq!(t.take(), "read 0/0, ghost 0/0");
    }
}
