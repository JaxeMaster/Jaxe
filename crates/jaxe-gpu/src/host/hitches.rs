//! Correlate a long present interval with waits that finished during it.
//! Workers can overlap one another or span a present. These are clues, not
//! additive components of the frame time.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

// Keep both thresholds together across meter/swap-chain recreation. Even
// continuous 100 ms gaps take over 13 years to wrap the low word.
#[derive(Default)]
pub(super) struct Totals(AtomicU64);

pub(super) static TOTALS: Totals = Totals(AtomicU64::new(0));

impl Totals {
    #[inline]
    pub(super) fn count(&self, us: u32) {
        if us >= 100_000 {
            self.0
                .fetch_add(1 + (u64::from(us >= 500_000) << 32), Relaxed);
        }
    }

    pub(super) fn read(&self) -> (u32, u32) {
        let both = self.0.load(Relaxed);
        (both as u32, (both >> 32) as u32)
    }
}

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
    pub(super) fn baseline(&mut self, gpu: u64) {
        self.gpu_before = gpu;
    }

    pub(super) fn frame(&mut self, us: u32, gpu: u64, pipeline_max_us: u64) -> (u64, bool) {
        let mut spike = false;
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
                spike = true;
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
        (gpu_wait_us, spike)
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
    fn queue_history_needs_opt_in_and_reaches_the_frame_log() {
        const CHILD: &str = "JAXE_TEST_QUEUE_HISTORY";
        if std::env::var_os(CHILD).is_some() {
            jaxe_core::logging::init();
            let mut meter = super::super::Meter::new();
            let hwnd = windows::Win32::Foundation::HWND::default();
            meter.frame(hwnd);
            assert!(crate::queue_trace::title_wait().is_none());
            crate::submitahead::push_call(|| std::thread::sleep(Duration::from_millis(2)));
            crate::submitahead::drain(crate::submitahead::Drain::Present);
            if let Some(start) = crate::queue_trace::title_wait() {
                crate::queue_trace::waited(start - Duration::from_millis(1), false);
            }
            for _ in 0..2 {
                meter.presented = Some(Instant::now() - Duration::from_millis(55));
                meter.frame(hwnd);
            }
            crate::perflog::mark();
            meter.frame(hwnd);
            if let Some(trace) = meter.trace.take() {
                trace.drain();
            }
            jaxe_core::logging::flush();
            return;
        }
        for (queue, frame, captures) in [
            ("", "auto", 0),
            ("0", "auto", 0),
            ("1", "0", 0),
            ("1", "auto", 2),
            ("1", "1", 2),
        ] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.env_remove("JAXE_QUEUE_TRACE");
            if !queue.is_empty() {
                child.env("JAXE_QUEUE_TRACE", queue);
            }
            let output = child
                .args([
                    "--exact",
                    "--nocapture",
                    "host::hitches::tests::queue_history_needs_opt_in_and_reaches_the_frame_log",
                ])
                .env(CHILD, "1")
                .env("JAXE_LOG", "info,jaxe_gpu::overlay=warn")
                .env("JAXE_FRAME_TRACE", frame)
                .env("JAXE_PERF_LOG", "0")
                .env("JAXE_SUBMIT_AHEAD", "1")
                .env_remove("JAXE_GPU_TIMING")
                .env("NO_COLOR", "1")
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{log}");
            assert_eq!(log.matches("queue history frame=").count(), captures, "{log}");
            for site in ["worker_run", "enqueue", "title_wait"] {
                assert_eq!(log.contains(&format!("site={site} ")), captures > 0, "{log}");
            }
        }
    }

    #[test]
    fn count_every_interval_including_exact_thresholds_and_bursts() {
        let totals = Totals::default();
        for us in [99_999, 100_000, 499_999, 500_000, 500_001, 16_666] {
            totals.count(us);
        }
        assert_eq!(totals.read(), (4, 2));
        totals.count(700_000);
        assert_eq!(totals.read(), (5, 3));
    }

    #[test]
    fn meter_logs_totals_with_or_without_frame_trace() {
        use super::super::{Meter, SUBMISSION_US, presented};
        const CHILD: &str = "JAXE_TEST_INTERVALS";
        if std::env::var_os(CHILD).is_some() {
            jaxe_core::logging::init();
            crate::session::boot("start");
            let mut meter = Meter::new();
            let hwnd = windows::Win32::Foundation::HWND::default();
            // Generated pictures and a non-plain status cannot arm the watcher.
            presented(windows::core::HRESULT(0), false, Instant::now());
            presented(windows::core::HRESULT(1), true, Instant::now());
            assert_eq!(crate::session::presents(), 0);
            presented(windows::core::HRESULT(0), true, Instant::now());
            assert_eq!(crate::session::presents(), 1);
            meter.frame(hwnd);
            for gap in [150, 550, 650, 16, 16, 16, 16] {
                meter.presented = Some(Instant::now() - Duration::from_millis(gap));
                SUBMISSION_US[0].fetch_add(305, Relaxed);
                SUBMISSION_US[1].fetch_add(61, Relaxed);
                crate::frame_trace::storage(Duration::from_micros(898), 512);
                crate::frame_trace::residency(Duration::from_micros(71));
                crate::work::inline_copy(16, 2);
                crate::work::inline_texture();
                crate::work::refunded(12);
                crate::work::drain_read(24);
                crate::work::BARRIERS.fetch_add(3, Relaxed);
                presented(windows::core::HRESULT(0), true, Instant::now());
                meter.frame(hwnd);
            }
            if let Some(trace) = meter.trace.take() {
                trace.drain();
            }
            crate::session::finish();
            jaxe_core::logging::flush();
            return;
        }
        for (setting, expected) in [(None, 4), (Some("0"), 0), (Some("1"), 7), (Some("auto"), 4)] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            if let Some(value) = setting {
                child.env("JAXE_FRAME_TRACE", value);
            } else {
                child.env_remove("JAXE_FRAME_TRACE");
            }
            let result = child
                .args([
                    "--exact",
                    "--nocapture",
                    "host::hitches::tests::meter_logs_totals_with_or_without_frame_trace",
                ])
                .env(CHILD, "1")
                .env("JAXE_LOG", "info,jaxe_gpu::overlay=warn")
                .env("JAXE_PERF_OVERLAY", "0")
                .env("JAXE_PERF_LOG", "0")
                .env("NO_COLOR", "1")
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{log}");
            assert_eq!(log.matches("boot stage=first_present ").count(), 1, "{log}");
            assert!(log.contains("hitch totals ge100_ms=3 ge500_ms=2"), "{log}");
            let rows: Vec<_> = log.lines().filter(|l| l.contains("frame trace ")).collect();
            assert_eq!(rows.len(), expected, "setting={setting:?} {log}");
            for row in rows {
                assert!(
                    row.contains("prepare_us=305 gpu_wait_us=61 pipeline_max_us=0"),
                    "{row}"
                );
                assert!(row.contains("base_presents=1 non_ok=0"), "{row}");
                assert!(
                    row.contains("storage_us=898 storage_bytes=512 residency_us=71")
                        && row.contains("inline_copies=2 inline_copy_bytes=32 enhanced_barriers=3")
                        && row.contains("upload_refunded_bytes=12 drain_read_bytes=24")
                        && row.contains("inline_textures=1 skipped=0"),
                    "{row}"
                );
            }
        }
    }

    #[test]
    fn a_present_collected_late_counts_where_it_ran() {
        use super::super::{Meter, completed_present};
        const CHILD: &str = "JAXE_TEST_LATE_PRESENT";
        if std::env::var_os(CHILD).is_some() {
            jaxe_core::logging::init();
            let mut meter = Meter::new();
            let hwnd = windows::Win32::Foundation::HWND::default();
            meter.frame(hwnd);
            let now = Instant::now();
            let ago = |ms| now - Duration::from_millis(ms);
            meter.presented = Some(ago(200));
            // 40 ms of a submission and 20 ms of a Present, 10 ms of them shared.
            crate::frame_trace::span(ago(150), ago(110));
            completed_present(windows::core::HRESULT(1), true, ago(120), ago(100));
            meter.frame(hwnd);
            meter.trace.take().unwrap().drain();
            jaxe_core::logging::flush();
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "--nocapture",
                "host::hitches::tests::a_present_collected_late_counts_where_it_ran",
            ])
            .env(CHILD, "1")
            .env("JAXE_LOG", "info,jaxe_gpu::overlay=warn")
            .env("JAXE_FRAME_TRACE", "1")
            .env("JAXE_PERF_LOG", "0")
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        assert!(log.contains("accounted_us=50000 "), "{log}");
        assert!(log.contains("present_us=20000 "), "{log}");
    }

    #[test]
    fn relative_spike_captures_the_96ms_interval_with_attribution() {
        use super::super::{Meter, SUBMISSION_US};
        const CHILD: &str = "JAXE_TEST_SPIKE_ATTRIBUTION";
        if std::env::var_os(CHILD).is_some() {
            jaxe_core::logging::init();
            let mut meter = Meter::new();
            let hwnd = windows::Win32::Foundation::HWND::default();
            meter.frame(hwnd);
            for _ in 0..15 {
                meter.presented = Some(Instant::now() - Duration::from_millis(16));
                meter.frame(hwnd);
            }
            SUBMISSION_US[0].fetch_add(70_000, Relaxed);
            meter.presented = Some(Instant::now() - Duration::from_micros(96_539));
            meter.frame(hwnd);
            meter.trace.take().unwrap().drain();
            // The trace worker forwards rows to the asynchronous logger.
            // Let stderr catch up before this child process exits.
            jaxe_core::logging::flush();
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "--nocapture",
                "host::hitches::tests::relative_spike_captures_the_96ms_interval_with_attribution",
            ])
            .env(CHILD, "1")
            .env("JAXE_LOG", "info,jaxe_gpu::overlay=warn")
            .env("JAXE_FRAME_TRACE", "auto")
            .env("JAXE_PERF_LOG", "0")
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        assert_eq!(log.matches("frame trace frame=").count(), 9, "{log}");
        assert!(
            log.contains("hitch attribution") && log.contains("signal=cpu_prepare"),
            "{log}"
        );
    }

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
