//! The console and overlay use the same phase, denominator and ETA.
//! A shader lookup, a driver compile and a blob hit can differ by orders
//! of magnitude. Never extrapolate one stage's rate across the next.
use std::collections::VecDeque;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Listing,
    Shaders,
    Pipelines,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}

/// Shader and pipeline jobs overlap. Show both counters while translating
/// instead of hiding one of them until its last few jobs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Batch {
    pub active: Progress,
    pub concurrent: Option<Progress>,
}

impl Batch {
    pub fn new(listed: bool, shaders: (u64, u64), pipelines: (u64, u64)) -> Self {
        let pipes = Progress {
            phase: Phase::Pipelines,
            done: pipelines.0,
            total: pipelines.1,
        };
        if !listed {
            Self {
                active: Progress {
                    phase: Phase::Listing,
                    done: 0,
                    total: 0,
                },
                concurrent: None,
            }
        } else if shaders.0 < shaders.1 {
            Self {
                active: Progress {
                    phase: Phase::Shaders,
                    done: shaders.0,
                    total: shaders.1,
                },
                concurrent: Some(pipes),
            }
        } else {
            Self {
                active: pipes,
                concurrent: None,
            }
        }
    }

    pub fn rows(self) -> impl Iterator<Item = Progress> {
        std::iter::once(self.active).chain(self.concurrent)
    }

    /// Either row can advance while a few expensive shaders are in flight.
    pub fn should_print(self, previous: Option<(Self, Duration)>, now: Duration) -> bool {
        previous.is_none_or(|(last, then)| {
            now - then >= Duration::from_secs(2)
                || self.active.phase != last.active.phase
                || self.rows().zip(last.rows()).any(|(new, old)| {
                    new.total != old.total
                        || (new.total > 0
                            && new.done.saturating_sub(old.done) >= new.total.div_ceil(50))
                })
        })
    }

    pub fn console(self, eta: Option<&str>) -> String {
        self.rows()
            .map(|p| {
                let count = p.count();
                let time = if p == self.active { eta } else { None };
                let mut line = p.title().to_string();
                if !count.is_empty() {
                    line.push_str(&format!(" {count}"));
                }
                if let Some(t) = time {
                    line.push_str(&format!("  ETA {t}"));
                }
                line
            })
            .collect::<Vec<_>>()
            .join(" | ")
    }
}

impl Progress {
    pub fn complete(self) -> bool {
        self.phase == Phase::Pipelines && self.done == self.total
    }

    pub fn count(self) -> String {
        if self.total == 0 {
            return String::new();
        }
        let percent = 100 * self.done / self.total;
        format!("{} / {}  {percent}%", self.done, self.total)
    }

    pub fn fraction(self) -> u16 {
        (self.done * u64::from(u16::MAX))
            .checked_div(self.total)
            .unwrap_or(0) as u16
    }

    pub fn title(self) -> &'static str {
        jaxe_core::i18n::text(match self.phase {
            Phase::Listing => "overlay.listing_pipelines",
            Phase::Shaders => "overlay.translating_shaders",
            Phase::Pipelines => "overlay.compiling_pipelines",
        })
    }
}

/// Ignore initial queue building, previous batches, changing denominators
/// and stalls. Use recent completions, never jobs just picked up by workers.
#[derive(Default)]
pub(super) struct Estimate {
    baseline: Option<(Duration, u64)>,
    samples: VecDeque<(Duration, Progress)>,
}

impl Estimate {
    /// The queue handles graphics and deferred compute in separate waves.
    /// A fast graphics wave cannot tell us the cost of the compute backlog.
    pub fn remaining(&mut self, now: Duration, p: Progress, compute_left: u64) -> Option<String> {
        if p.phase == Phase::Pipelines
            && compute_left > 0
            && compute_left < p.total.saturating_sub(p.done)
        {
            *self = Self::default();
            return None;
        }
        self.update(now, p)
    }

    fn update(&mut self, now: Duration, p: Progress) -> Option<String> {
        if self.samples.back().is_some_and(|&(_, old)| {
            old.phase != p.phase || old.total != p.total || old.done > p.done
        }) {
            *self = Self::default();
        }
        let (began, initial) = *self.baseline.get_or_insert((now, p.done));
        self.samples.push_back((now, p));
        while self
            .samples
            .front()
            .is_some_and(|&(t, _)| now - t > Duration::from_secs(8))
        {
            self.samples.pop_front();
        }
        let &(start, first) = self.samples.front()?;
        let elapsed = (now - start).as_secs_f64();
        let advances = p.done - first.done;
        // The last wave is dominated by individual outliers. Don't predict its
        // duration from thousands of much faster lookups earlier in the batch.
        if elapsed < 3.0
            || advances < 8
            || p.total.saturating_sub(p.done) <= super::compile::MAX_IN_FLIGHT as u64
        {
            return None;
        }
        let &(mid, half) = self
            .samples
            .iter()
            .find(|(t, _)| (*t - start).as_secs_f64() >= elapsed * 0.5)?;
        if mid >= now {
            return None;
        }
        let early = (half.done - first.done) as f64 / (mid - start).as_secs_f64();
        let late = (p.done - half.done) as f64 / (now - mid).as_secs_f64();
        if early.max(late) > 2.0 * early.min(late) {
            return None;
        }
        // A single burst followed by a long stall is not a usable rate.
        let &(before, _) = self.samples.iter().rev().find(|(_, s)| s.done < p.done)?;
        if now - before > Duration::from_secs(3) {
            return None;
        }
        // An entire short window can be dominated by a cluster of unusually
        // expensive shaders. Compare it to the rate since this phase began.
        let observed = (now - began).as_secs_f64();
        let recent = advances as f64 / elapsed;
        let overall = (p.done - initial) as f64 / observed;
        if recent.max(overall) > 1.75 * recent.min(overall) {
            return None;
        }
        let rate = (recent + overall) / 2.0;
        let seconds = ((p.total - p.done) as f64 / rate).ceil() as u64;
        // Avoid projecting a few seconds of work into a multi-minute wait.
        // Longer stable samples can support estimates beyond that horizon.
        if seconds < 5 || (observed < 30.0 && seconds as f64 > (observed * 4.0).max(30.0)) {
            return None;
        }
        Some(if seconds >= 60 {
            format!("~{}m {:02}s", seconds / 60, seconds % 60)
        } else {
            format!("~{seconds}s")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pipes(done: u64, total: u64) -> Progress {
        Batch::new(true, (0, 0), (done, total)).active
    }
    #[test]
    fn only_finished_work_counts_and_phases_do_not_share_a_rate() {
        let mut eta = Estimate::default();
        let t = Duration::from_secs;
        let listing = Batch::new(false, (0, 0), (100, 100)).active;
        assert!(!listing.complete());
        assert_eq!(listing.fraction(), 0);
        assert!(eta.update(t(0), listing).is_none());
        let shaders = |done| Batch::new(true, (done, 100), (450, 10000)).active;
        assert!(eta.update(t(60), shaders(0)).is_none());
        assert!(eta.update(t(62), shaders(20)).is_none());
        assert_eq!(eta.update(t(64), shaders(40)).as_deref(), Some("~6s"));
        assert!(
            !Batch::new(true, (99, 100), (10000, 10000))
                .active
                .complete()
        );
        assert!(eta.update(t(70), pipes(450, 10000)).is_none());
        eta.update(t(72), pipes(2450, 10000));
        assert_eq!(
            eta.update(t(74), pipes(4450, 10000)).as_deref(),
            Some("~6s")
        );
        assert!(eta.update(t(76), pipes(10000, 10000)).is_none());
        assert!(pipes(10000, 10000).complete());
    }

    #[test]
    fn slow_last_wave_and_bursts_do_not_promise_a_short_wait() {
        let mut eta = Estimate::default();
        for (t, done) in [(0, 0), (2, 600), (4, 606), (6, 750)] {
            assert_eq!(eta.update(Duration::from_secs(t), pipes(done, 778)), None);
        }
        let running = Batch::new(true, (776, 778), (1430, 1700));
        let displayed = running.console(None);
        assert!(displayed.contains("776 / 778"));
        assert!(displayed.contains("1430 / 1700"));
        assert!(!displayed.contains("ETA"));
    }

    #[test]
    fn fast_graphics_dont_predict_slow_compute() {
        let mut eta = Estimate::default();
        for (t, done) in [(0, 2070), (2, 10225), (4, 13911)] {
            assert_eq!(
                eta.remaining(Duration::from_secs(t), pipes(done, 14600), 500),
                None
            );
        }
        for (t, done) in [(6, 14210), (8, 14230), (10, 14250), (12, 14270)] {
            assert_eq!(
                eta.remaining(Duration::from_secs(t), pipes(done, 14600), 14600 - done),
                None
            );
        }
        assert_eq!(
            eta.remaining(Duration::from_secs(14), pipes(14290, 14600), 310)
                .as_deref(),
            Some("~31s")
        );
    }

    #[test]
    fn either_counter_can_refresh_the_console() {
        let t = Duration::from_secs;
        let batch = |s, p| Batch::new(true, (s, 2425), (p, 14600));
        let last = Some((batch(2412, 3131), t(4)));
        assert!(!batch(2412, 3200).should_print(last, t(5)));
        assert!(batch(2412, 4000).should_print(last, t(5)));
        assert!(batch(2412, 3131).should_print(last, t(6)));
        assert!(batch(2425, 3131).should_print(last, t(5)));
        let last = Some((batch(1020, 1000), t(2)));
        assert!(batch(1100, 1000).should_print(last, t(3)));
    }

    #[test]
    fn a_slow_cluster_does_not_predict_minutes_for_the_other_shaders() {
        let mut eta = Estimate::default();
        for n in 0..=32 {
            let done = if n == 0 { 393 } else { 900 + n * 8 };
            let p = Batch::new(true, (done, 2425), (2080, 14600)).active;
            assert_eq!(eta.update(Duration::from_secs(n), p), None);
        }
    }

    #[test]
    fn no_false_finish_stale_eta_or_rounding_minutes_up() {
        let mut eta = Estimate::default();
        let t = Duration::from_secs;
        for n in 0..30 {
            let value = eta.update(t(n), pipes(n * 10, 1200));
            if n < 20 {
                assert!(value.is_none());
            }
        }
        assert_eq!(
            eta.update(t(30), pipes(300, 1200)).as_deref(),
            Some("~1m 30s")
        );
        assert!(eta.update(t(34), pipes(300, 1200)).is_none());
        assert!(eta.update(t(35), pipes(305, 1250)).is_none());
        assert!(pipes(9999, 10000).count().ends_with("99%"));
        assert!(pipes(9999, 10000).fraction() < u16::MAX);
        assert_eq!(pipes(10000, 10000).fraction(), u16::MAX);
    }
}
