//! Per-meter-interval diagnostics. Workers may overlap or finish work
//! begun in an earlier interval. A GPU fence wait is not GPU execution time.
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Auto,
    All,
}

static MODE: OnceLock<Mode> = OnceLock::new();
static PRESENT_US: AtomicU64 = AtomicU64::new(0);
static PRESENT_CALLS: AtomicU64 = AtomicU64::new(0);
static PRESENT_FAILURES: AtomicU64 = AtomicU64::new(0);
static STORAGE_US: AtomicU64 = AtomicU64::new(0);
static STORAGE_BYTES: AtomicU64 = AtomicU64::new(0);
// The HUD reads a consistent pair of wrapping counts at its usual refresh.
static DEMAND: AtomicU64 = AtomicU64::new(0);

pub fn storage_demand(pending: bool) {
    DEMAND.fetch_add(1 + (u64::from(pending) << 32), Relaxed);
}

pub(crate) fn demand() -> (u32, u32) {
    let value = DEMAND.load(Relaxed);
    (value as u32, (value >> 32) as u32)
}
static RESIDENCY_US: AtomicU64 = AtomicU64::new(0);

/// Read once at each storage worker's start and on meter creation.
fn mode() -> Mode {
    *MODE.get_or_init(|| {
        if !tracing::enabled!(tracing::Level::INFO) {
            return Mode::Off;
        }
        match std::env::var("JAXE_FRAME_TRACE").as_deref() {
            Ok("1" | "on") => Mode::All,
            Ok("auto") | Err(std::env::VarError::NotPresent) => Mode::Auto,
            _ => Mode::Off,
        }
    })
}

pub fn enabled() -> bool {
    mode() != Mode::Off
}

/// Includes work on cache hits, decoding and uploading a finished mip.
pub fn storage(elapsed: Duration, bytes: u32) {
    if let Some(end) = crate::queue_trace::begin() {
        crate::queue_trace::span("storage", end - elapsed, end, 0);
        #[cfg(feature = "bench")]
        if crate::producer_trace::detailed() && bytes > 0 {
            crate::producer_trace::emit("storage_done", end, 0, u64::from(bytes), false);
        }
    }
    STORAGE_US.fetch_add(elapsed.as_micros() as u64, Relaxed);
    STORAGE_BYTES.fetch_add(u64::from(bytes), Relaxed);
}

// Durations from multiple threads cannot be added. Intersect completed
// foreground spans with this presentation interval and take their union.
// If the recorder is busy or saturated the residual stays conservative.
use std::time::Instant;
static SPANS: std::sync::Mutex<Vec<(Instant, Instant)>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn span(start: Instant, end: Instant) {
    if matches!(MODE.get(), Some(Mode::All | Mode::Auto))
        && end.saturating_duration_since(start).as_micros() >= 50
        && let Ok(mut spans) = SPANS.try_lock()
        && spans.len() < 512
    {
        spans.push((start, end));
    }
}

fn coverage(spans: &mut Vec<(Instant, Instant)>, begin: Instant, end: Instant) -> u64 {
    spans.sort_unstable_by_key(|s| s.0);
    let mut through = begin;
    let mut total = Duration::ZERO;
    for &(a, b) in spans.iter() {
        let until = b.min(end);
        total += until.saturating_duration_since(through.max(a));
        through = through.max(until);
    }
    spans.retain(|s| s.1 > end);
    total.as_micros() as u64
}

#[test]
fn overlapping_and_cross_frame_work_is_counted_once() {
    let now = Instant::now();
    let t = |us| now + Duration::from_micros(us);
    let mut spans = vec![
        (t(90), t(120)),
        (t(20), t(70)),
        (now, t(40)),
        (t(30), t(35)),
    ];
    assert_eq!(coverage(&mut spans, t(10), t(100)), 70);
    assert_eq!(coverage(&mut spans, t(100), t(200)), 20);
    assert!(spans.is_empty());
}

pub(crate) fn residency(elapsed: Duration) {
    let end = Instant::now();
    crate::queue_trace::span("residency", end - elapsed, end, 0);
    span(end - elapsed, end);
    RESIDENCY_US.fetch_add(elapsed.as_micros() as u64, Relaxed);
}

/// A deferred Present is collected long after it returned, so its own times are given.
pub(crate) fn present(start: Instant, end: Instant, result: i32) {
    crate::queue_trace::span("dxgi", start, end, 0);
    if matches!(MODE.get(), Some(Mode::All | Mode::Auto)) {
        span(start, end);
        let elapsed = end.saturating_duration_since(start);
        PRESENT_US.fetch_add(elapsed.as_micros() as u64, Relaxed);
        PRESENT_CALLS.fetch_add(1, Relaxed);
        if result != 0 {
            PRESENT_FAILURES.fetch_add(1, Relaxed);
        }
    }
}

#[derive(Default)]
struct Counter {
    last: u64,
    carry: u64,
}

impl Counter {
    fn delta(&mut self, current: u64) -> u64 {
        let delta = current.saturating_sub(self.last) + std::mem::take(&mut self.carry);
        self.last = current;
        delta
    }

    fn reset(&mut self, final_value: u64) {
        self.carry = final_value.saturating_sub(self.last);
        self.last = 0;
    }
}

#[derive(Default)]
struct Sample {
    queue: Option<Box<crate::queue_trace::Snapshot>>,
    stages: [u64; 26],
    spike: bool,
    frame: u64,
    mark: u32,
    interval: u32,
    covered: u64,
    preparing: u64,
    gpu: u64,
    gpu_busy_est_us: Option<u64>,
    pipeline: u64,
    pending: u64,
    upload_pending: Option<u64>,
    delta: [u64; 17],
    skipped: u64,
}

impl Sample {
    // Work on different threads can overlap. Require a unique majority
    // signal and never infer a stall solely from bytes or worker activity.
    fn attribution(&self) -> (&'static str, u64) {
        let mut ranked = [
            ("cpu_prepare", self.preparing),
            ("gpu_wait", self.gpu),
            ("compilation", self.pipeline),
            ("streaming", self.delta[8]),
            ("present", self.delta[5]),
        ];
        ranked.sort_unstable_by_key(|&(_, us)| std::cmp::Reverse(us));
        let (name, us) = ranked[0];
        if us <= ranked[1].1 || us < u64::from(self.interval).div_ceil(2) {
            ("unexplained", us)
        } else {
            (name, us)
        }
    }

    fn log(&self) {
        if let Some(queue) = &self.queue {
            queue.log(self.frame, self.interval);
        }
        if self.interval >= 100_000 || self.spike {
            let (signal, strongest_us) = self.attribution();
            let slowest = self
                .stages
                .iter()
                .enumerate()
                .max_by_key(|(_, us)| *us)
                .unwrap()
                .0;
            let phase = if self.stages[slowest] == 0 {
                "none"
            } else {
                crate::submitzones::NAMES[slowest]
            };
            tracing::info!(
                frame = self.frame,
                interval_us = self.interval,
                signal = %signal,
                strongest_us,
                accounted_us = self.covered,
                unexplained_us = u64::from(self.interval).saturating_sub(self.covered),
                phase,
                phase_us = self.stages[slowest],
                submission_lock_us = self.stages[0],
                blocked_us = self.stages[2],
                texture_submit_us = self.stages[11],
                sync_us = self.stages[16],
                queue_wait_us = self.stages[24],
                frame_wait_us = self.stages[25],
                residency_us = self.delta[8],
                upload_pending_bytes = self.upload_pending,
                gpu_busy_est_us = self.gpu_busy_est_us,
                "hitch attribution"
            );
        }
        let [
            draws,
            compiled,
            misses,
            calls,
            non_ok,
            present_us,
            storage_us,
            bytes,
            residency_us,
            inline_copies,
            inline_copy_bytes,
            enhanced_barriers,
            upload_refunded_bytes,
            drain_read_bytes,
            pacing_hold_us,
            window_waits,
            inline_textures,
        ] = self.delta;
        tracing::info!(
            frame = self.frame,
            mark = self.mark,
            interval_us = self.interval,
            prepare_us = self.preparing,
            gpu_wait_us = self.gpu,
            pipeline_max_us = self.pipeline,
            gpu_busy_est_us = self.gpu_busy_est_us,
            draws,
            compiled,
            shader_misses = misses,
            pending = self.pending,
            base_presents = calls,
            non_ok,
            present_us,
            storage_us,
            storage_bytes = bytes,
            residency_us,
            inline_copies,
            inline_copy_bytes,
            enhanced_barriers,
            upload_refunded_bytes,
            drain_read_bytes,
            upload_pending_bytes = self.upload_pending,
            pacing_hold_us,
            window_waits,
            inline_textures,
            skipped = self.skipped,
            stages_us = ?self.stages,
            "frame trace"
        );
    }
}

// Keep ordinary frames local to the meter. Only a capture wakes the writer.
// The cooldown limits automatic log volume even at sustained low frame rates.
const BEFORE: usize = 8;

struct Window {
    recent: VecDeque<Sample>,
    mark: u32,
    cooldown_us: u32,
    slow_us: u32,
    remaining: u8,
}

impl Window {
    fn new(mark: u32) -> Self {
        Self {
            recent: VecDeque::with_capacity(BEFORE),
            mark,
            cooldown_us: 0,
            slow_us: 0,
            remaining: 0,
        }
    }

    fn record(&mut self, sample: Sample, mut emit: impl FnMut(Sample)) {
        self.cooldown_us = self.cooldown_us.saturating_sub(sample.interval);
        let marked = self.mark != sample.mark;
        self.mark = sample.mark;
        let non_ok = sample.delta[4];
        let event = marked
            || (self.cooldown_us == 0
                && (sample.spike || sample.interval >= 100_000 || non_ok != 0));

        // One sample window per trace for consistently low FPS without a
        // hitch. Do not spend the real hitch budget on this extra capture.
        const CAPTURED: u32 = 1_000_000;
        let mut slow = false;
        if self.slow_us < CAPTURED {
            if self.cooldown_us == 0 && !event && (50_000..100_000).contains(&sample.interval) {
                self.slow_us += sample.interval;
                slow = self.slow_us >= CAPTURED;
            } else {
                self.slow_us = 0;
            }
        }
        if event || slow || sample.queue.is_some() {
            if event {
                self.cooldown_us = 5_000_000;
            }
            self.remaining = 3;
            for prior in self.recent.drain(..) {
                emit(prior);
            }
        } else if self.remaining > 0 {
            self.remaining -= 1;
        } else {
            if self.recent.len() == BEFORE {
                self.recent.pop_front();
            }
            self.recent.push_back(sample);
            return;
        }
        emit(sample);
    }
}

pub(crate) struct Trace {
    last_mark: u32,
    window: Option<Window>,
    tx: SyncSender<Sample>,
    #[cfg(test)]
    writer: Option<std::thread::JoinHandle<()>>,
    pub(crate) idle_taken: u64,
    last_idle: Option<u64>,
    preparing: Counter,
    stages: [u64; 26],
    previous: [u64; 17],
    skipped: u64,
}

impl Trace {
    pub(crate) fn open() -> Option<Box<Self>> {
        if !enabled() {
            return None;
        }
        let (tx, rx) = sync_channel::<Sample>(256);
        let _writer = std::thread::Builder::new()
            .name("jaxe-frame-trace".into())
            .spawn(move || {
                for sample in rx {
                    sample.log();
                }
            })
            .map_err(|e| tracing::warn!(error = %e, "frame trace: worker unavailable"))
            .ok()?;
        crate::queue_trace::start();
        let last_mark = crate::perflog::marks();
        Some(Box::new(Self {
            last_mark,
            window: (mode() == Mode::Auto).then(|| Window::new(last_mark)),
            #[cfg(test)]
            writer: Some(_writer),
            tx,
            preparing: Counter::default(),
            stages: crate::submitzones::totals(),
            previous: [0; 17],
            skipped: 0,
            idle_taken: 0,
            last_idle: None,
        }))
    }

    #[cfg(test)]
    pub(crate) fn drain(self) {
        drop(self.tx);
        self.writer.unwrap().join().unwrap();
    }

    fn counters() -> [u64; 17] {
        [
            crate::draw::drawn(),
            crate::pipeline::host_counts()[0],
            crate::shader_cache::counts().1,
            PRESENT_CALLS.load(Relaxed),
            PRESENT_FAILURES.load(Relaxed),
            PRESENT_US.load(Relaxed),
            STORAGE_US.load(Relaxed),
            STORAGE_BYTES.load(Relaxed),
            RESIDENCY_US.load(Relaxed),
            crate::work::INLINE_COPIES.load(Relaxed),
            crate::work::INLINE_BYTES.load(Relaxed),
            crate::work::BARRIERS.load(Relaxed),
            crate::work::REFUNDS.load(Relaxed),
            crate::work::DRAIN.load(Relaxed),
            crate::work::HELD_US.load(Relaxed),
            crate::work::WINDOWS.load(Relaxed),
            crate::work::INLINE_TEXTURES.load(Relaxed),
        ]
    }

    pub(crate) fn baseline(&mut self, preparing: u64) {
        self.stages = crate::submitzones::totals();
        self.previous = Self::counters();
        self.preparing.last = preparing;
        self.last_idle = crate::host::trace_idle_us();
    }

    fn busy(&mut self, us: u32, idle: Option<u64>) -> Option<u64> {
        let now = idle.map(|part| self.idle_taken + part);
        let last = std::mem::replace(&mut self.last_idle, now);
        Some(u64::from(us).saturating_sub(now?.checked_sub(last?)?))
    }

    pub(crate) fn reset_preparing(&mut self, taken: u64) {
        self.preparing.reset(taken);
    }

    pub(crate) fn record(
        &mut self,
        interval: u32,
        end: Instant,
        preparing: u64,
        gpu: u64,
        pipeline: u64,
        spike: bool,
    ) {
        let now = Self::counters();
        let delta = std::array::from_fn(|i| now[i].saturating_sub(self.previous[i]));
        self.previous = now;
        let stages = crate::submitzones::totals();
        let elapsed = std::array::from_fn(|i| stages[i].saturating_sub(self.stages[i]));
        self.stages = stages;
        let begin = end - Duration::from_micros(interval.into());
        // Never delay the presenting thread behind another producer.
        let covered = SPANS
            .try_lock()
            .map_or(0, |mut spans| coverage(&mut spans, begin, end));
        let mark = crate::perflog::marks();
        let marked = mark != std::mem::replace(&mut self.last_mark, mark);
        let sample = Sample {
            queue: crate::queue_trace::capture(end, interval, marked),
            covered,
            stages: elapsed,
            spike,
            frame: crate::frame::current(),
            mark,
            interval,
            preparing: self.preparing.delta(preparing),
            gpu,
            pipeline,
            gpu_busy_est_us: self.busy(interval, crate::host::trace_idle_us()),
            pending: crate::pipeline::making(),
            upload_pending: crate::texevents::pending_bytes(),
            delta,
            skipped: 0,
        };
        // Always advance the baseline. A missed row must never inflate the next one.
        let mut send = |mut row: Sample| {
            row.skipped = self.skipped;
            self.skipped = if self.tx.try_send(row).is_ok() {
                0
            } else {
                self.skipped + 1
            };
        };
        if let Some(window) = &mut self.window {
            window.record(sample, send);
        } else {
            send(sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribution_requires_clear_evidence_and_excludes_background_io() {
        let mut sample = Sample {
            interval: 100_000,
            ..Sample::default()
        };
        sample.delta[6] = 900_000;
        sample.gpu = 49_999;
        assert_eq!(sample.attribution().0, "unexplained");
        sample.gpu = 52_000;
        assert_eq!(sample.attribution().0, "gpu_wait");
        sample.pipeline = 52_000;
        assert_eq!(sample.attribution().0, "unexplained");
        sample.pipeline += 10_000;
        assert_eq!(sample.attribution().0, "compilation");
        sample.delta[8] = 73_000;
        assert_eq!(sample.attribution().0, "streaming");
        sample.delta[5] = 90_000;
        assert_eq!(sample.attribution().0, "present");
    }

    #[test]
    fn automatic_capture_keeps_context_and_manual_marks_bypass_cooldown() {
        let mut window = Window::new(0);
        let mut frames = Vec::new();
        for frame in 1..=25 {
            let mut sample = Sample {
                frame,
                mark: u32::from(frame >= 21),
                interval: if frame == 18 { 110_000 } else { 16_000 },
                ..Sample::default()
            };
            if frame == 12 {
                sample.delta[4] = 1;
            }
            window.record(sample, |row| frames.push(row.frame));
            match frame {
                11 => assert!(frames.is_empty()),
                12 => assert_eq!(frames, (4..=12).collect::<Vec<_>>()),
                20 => assert_eq!(frames, (4..=15).collect::<Vec<_>>()),
                25 => assert_eq!(frames, (4..=24).collect::<Vec<_>>()),
                _ => {}
            }
        }
    }

    #[test]
    fn steady_low_fps_captures_once_without_masking_a_real_hitch() {
        let mut window = Window::new(0);
        let mut frames = Vec::new();
        for frame in 1..=201 {
            let interval = match frame {
                1..=30 => 33_333,
                31..=42 => 66_667,
                43 => 16_666,
                201 => 100_000,
                _ => 66_667,
            };
            window.record(Sample { frame, interval, ..Sample::default() }, |s| frames.push(s.frame));
        }
        // Fifteen consecutive intervals at 15 FPS, eight prior and three following.
        assert_eq!(frames, (50..=61).chain(193..=201).collect::<Vec<_>>());
    }

    #[test]
    fn sustained_hitches_are_rate_limited_and_rearm_after_five_seconds() {
        let mut window = Window::new(0);
        let mut frames = Vec::new();
        for frame in 1..=51 {
            window.record(
                Sample {
                    frame,
                    interval: 100_000,
                    ..Sample::default()
                },
                |row| frames.push(row.frame),
            );
        }
        assert_eq!(frames, (1..=4).chain(43..=51).collect::<Vec<_>>());
    }

    #[test]
    fn full_channel_skips_without_combining_frames_or_losing_reset_carry() {
        let (tx, rx) = sync_channel(1);
        let mut trace = Trace {
            last_mark: 0,
            stages: [0; 26],
            window: None,
            tx,
            writer: None,
            preparing: Counter::default(),
            previous: [0; 17],
            skipped: 0,
            idle_taken: 0,
            last_idle: None,
        };
        assert_eq!(trace.busy(100, Some(40)), None);
        trace.idle_taken = 45;
        assert_eq!(trace.busy(100, Some(12)), Some(83));
        assert_eq!(trace.busy(100, None), None);
        assert_eq!(trace.busy(100, Some(40)), None);
        trace.baseline(900);
        trace.record(16_000, Instant::now(), 1_000, 800, 4_000, false);
        trace.record(80_000, Instant::now(), 1_500, 300, 8_000, false);
        trace.reset_preparing(1_570);
        let first = rx.try_recv().unwrap();
        assert_eq!(
            (first.preparing, first.gpu, first.pipeline),
            (100, 800, 4_000)
        );
        trace.record(17_000, Instant::now(), 120, 450, 700, false);
        let last = rx.try_recv().unwrap();
        assert_eq!(
            (last.interval, last.preparing, last.skipped),
            (17_000, 190, 1)
        );
    }
}
