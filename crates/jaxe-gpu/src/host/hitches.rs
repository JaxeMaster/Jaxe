//! Correlate a long present interval with waits that finished during it.
//! Workers can overlap one another or span a present. These are clues, not
//! additive components of the frame time.

use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Tracker {
    history: [u32; 31],
    filled: usize,
    next: usize,
    gpu_before: u64,
    gpu_carry: u64,
    worst: Option<Hitch>,
    last_report: Option<Instant>,
}

pub(crate) struct Hitch {
    pub frame: u64,
    pub interval_us: u32,
    pub median_us: u32,
    pub gpu_wait_us: u64,
    pub pipeline_max_us: u64,
}

impl Tracker {
    pub(super) fn frame(&mut self, us: u32, gpu: u64, pipeline_max_us: u64) {
        let gpu_wait_us = gpu.saturating_sub(self.gpu_before) + std::mem::take(&mut self.gpu_carry);
        self.gpu_before = gpu;
        // Only sort the fixed window for a candidate. Steady low FPS should
        // never fill the log. Ignore startup until there is a baseline.
        if us >= 50_000
            && self.filled >= 12
            && self.worst.as_ref().is_none_or(|h| us > h.interval_us)
        {
            let mut history = self.history;
            let (_, &mut median_us, _) =
                history[..self.filled].select_nth_unstable(self.filled / 2);
            if us > median_us.saturating_mul(2) {
                self.worst = Some(Hitch {
                    frame: crate::frame::current(),
                    interval_us: us,
                    median_us,
                    gpu_wait_us,
                    pipeline_max_us,
                });
            }
        }
        self.history[self.next] = us;
        self.next = (self.next + 1) % self.history.len();
        self.filled = (self.filled + 1).min(self.history.len());
    }

    /// The frame meter just reset the GPU counter. Carry any time added
    /// between the last present and that reset into the following interval.
    pub(super) fn second(&mut self, now: Instant, gpu_total: u64) -> Option<Hitch> {
        self.gpu_carry = gpu_total.saturating_sub(self.gpu_before);
        self.gpu_before = 0;
        let worst = self.worst.take()?;
        if self
            .last_report
            .is_some_and(|last| now.duration_since(last) < Duration::from_secs(5))
        {
            return None;
        }
        self.last_report = Some(now);
        Some(worst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_startup_and_steady_low_fps() {
        let mut t = Tracker::default();
        t.frame(1_000_000, 0, 0);
        for _ in 0..50 {
            t.frame(70_000, 0, 0);
        }
        t.frame(140_000, 0, 0);
        assert!(t.second(Instant::now(), 0).is_none());
    }

    #[test]
    fn worst_interval_keeps_its_own_waits_and_reports_are_limited() {
        let now = Instant::now();
        let mut t = Tracker::default();
        for _ in 0..32 {
            t.frame(16_667, 0, 0);
        }
        t.frame(49_999, 300, 123);
        assert!(t.second(now, 500).is_none());
        t.frame(180_000, 12_000, 104_000);
        t.frame(90_000, 16_000, 2_000);
        let hit = t.second(now, 16_000).unwrap();
        assert_eq!((hit.interval_us, hit.median_us), (180_000, 16_667));
        assert_eq!((hit.gpu_wait_us, hit.pipeline_max_us), (12_200, 104_000));
        t.frame(80_000, 100, 0);
        assert!(t.second(now + Duration::from_secs(1), 100).is_none());
        assert!(t.second(now + Duration::from_secs(5), 0).is_none());
        t.frame(50_000, 0, 0);
        assert!(t.second(now + Duration::from_secs(6), 0).is_some());
    }
}
