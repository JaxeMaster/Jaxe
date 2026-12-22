//! Frame statistics over the measured flight, as the contract defines them.

use jaxe_core::bench_stats::{self, FrameSample, Summary};
use jaxe_core::measurement::lap;
use serde::Serialize;

use super::{
    EventKind, Evidence, GpuTimingStatus, MonotonicNs, PresentId, PresentOutcome, PresentTiming,
    PresentWork, Segment, ShownStatistics, Statistics,
};

/// The longest intervals a report names beside the summary.
const WORST_FRAMES: usize = 10;

pub(crate) use bench_stats::SegmentWindow as Window;

fn boundaries(evidence: &Evidence) -> impl Iterator<Item = bench_stats::SegmentBoundary> {
    evidence.events.iter().filter_map(|event| {
        let (segment, started) = match event.kind {
            EventKind::SegmentStarted { segment } => (segment, true),
            EventKind::SegmentEnded { segment } => (segment, false),
            _ => return None,
        };
        Some(bench_stats::SegmentBoundary { segment, started, at_ns: event.at_ns.0 })
    })
}

pub(crate) fn measured_window(evidence: &Evidence) -> Option<Window> {
    segment_window(evidence, Segment::Measured)
}

fn segment_window(evidence: &Evidence, wanted: Segment) -> Option<Window> {
    bench_stats::segment_window(boundaries(evidence), wanted)
}

/// Intervals between adjacent accepted presents with adjacent IDs, both timestamps in `window`.
pub(crate) fn intervals(evidence: &Evidence, window: Window) -> Vec<u64> {
    frames(evidence, window)
        .map(|(frame, _)| frame.interval_ns)
        .collect()
}

fn frames(
    evidence: &Evidence,
    window: Window,
) -> impl Iterator<Item = (Frame, FrameSample)> {
    let presents = evidence.events.iter().filter_map(|event| {
        let EventKind::Present {
            present_id,
            outcome,
            work,
            timing,
        } = event.kind
        else {
            return None;
        };
        Some((
            bench_stats::Present {
                id: present_id.0,
                at_ns: event.at_ns.0,
                accepted: outcome == PresentOutcome::Accepted,
            },
            (work, timing),
        ))
    });
    bench_stats::frame_intervals(presents, window).map(|(interval, (work, timing))| {
        let frame = Frame {
            present_id: PresentId(interval.present_id),
            at_ns: MonotonicNs(interval.at_ns),
            interval_ns: interval.frame_ns,
            work,
        };
        (frame, interval.sample(timing, work))
    })
}

pub(crate) fn measured(evidence: &Evidence) -> Option<Statistics> {
    let window = measured_window(evidence)?;
    segment_summary(evidence, window).statistics
}

/// One segment's frame times, for reports and diagnosis beyond the published summary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct SegmentSummary {
    pub segment: Segment,
    pub statistics: Option<Statistics>,
    pub stutter_count: Option<u64>,
    pub present_attempts: u64,
    pub work_samples: u64,
    pub observed_work: Option<PresentWork>,
    pub worst_frames: Vec<Frame>,
    pub timing: Timing,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Timing {
    sim_to_present_ns: Durations,
    cpu_busy_ns: Durations,
    gpu_busy_ns: Durations,
    gpu_span_ns: Durations,
    gfx_busy_ns: Durations,
    composition_gpu_span_ns: Durations,
    gpu_incomplete_windows: u64,
    gpu_missing_queries: u64,
    gpu_no_common_domain: u64,
    title_queries_lost: u64,
    composition_queries_lost: u64,
}

impl Timing {
    fn record(&mut self, timing: PresentTiming) {
        self.sim_to_present_ns.record(timing.sim_to_present_ns);
        self.cpu_busy_ns.record(timing.cpu_busy_ns);
        self.gpu_busy_ns.record(timing.gpu_busy_ns);
        self.gpu_span_ns.record(timing.gpu_span_ns);
        self.gfx_busy_ns.record(timing.gfx_busy_ns);
        self.composition_gpu_span_ns.record(timing.composition_gpu_span_ns);
        self.title_queries_lost = self.title_queries_lost.saturating_add(timing.title_queries_lost);
        match timing.gpu_status {
            GpuTimingStatus::Measured => {}
            GpuTimingStatus::IncompleteWindow => self.gpu_incomplete_windows += 1,
            GpuTimingStatus::MissingQuery => self.gpu_missing_queries += 1,
            GpuTimingStatus::NoCommonDomain => self.gpu_no_common_domain += 1,
        }
        self.composition_queries_lost += u64::from(timing.composition_query_lost);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Durations {
    count: u64,
    min: u64,
    sum: u128,
    max: u64,
}

impl Durations {
    fn record(&mut self, value: Option<u64>) {
        if let Some(value) = value {
            self.min = if self.count == 0 { value } else { self.min.min(value) };
            self.max = self.max.max(value);
            self.count += 1;
            self.sum += u128::from(value);
        }
    }
}

impl Serialize for Durations {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Shown {
            count: u64,
            min: u64,
            avg: f64,
            max: u64,
        }
        (self.count > 0)
            .then(|| Shown {
                count: self.count,
                min: self.min,
                avg: self.sum as f64 / self.count as f64,
                max: self.max,
            })
            .serialize(serializer)
    }
}

pub(super) fn nearest_rank(sorted: &[u64], percent: usize) -> u64 {
    sorted[(sorted.len() * percent).div_ceil(100).saturating_sub(1)]
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Frame {
    pub present_id: PresentId,
    pub at_ns: MonotonicNs,
    pub interval_ns: u64,
    pub work: Option<PresentWork>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Diagnosis {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lap: Option<lap::Score>,
    pub segments: Vec<SegmentSummary>,
    pub reported_lost_events: Option<u64>,
}

pub(crate) fn diagnose(evidence: &Evidence) -> Diagnosis {
    Diagnosis {
        lap: lap_score(evidence),
        segments: per_segment(evidence),
        reported_lost_events: evidence
            .events
            .iter()
            .rev()
            .find_map(|event| match event.kind {
                EventKind::Flush { lost_events, .. } => Some(lost_events),
                _ => None,
            }),
    }
}

/// The benchmark lap's score. Authored routes have none.
pub(crate) fn lap_score(evidence: &Evidence) -> Option<lap::Score> {
    if evidence.route_hash.as_ref()?.0
        != jaxe_runtime::script_hook::builtin_benchmark_route_hash()
    {
        return None;
    }
    let window = measured_window(evidence)?;
    let samples = frames(evidence, window).map(|(_, sample)| sample).collect::<Vec<_>>();
    lap::score(&samples, window)
}

fn per_segment(evidence: &Evidence) -> Vec<SegmentSummary> {
    Segment::ALL.into_iter()
        .filter_map(|segment| segment_window(evidence, segment))
        .map(|window| segment_summary(evidence, window))
        .collect()
}

fn segment_summary(evidence: &Evidence, window: Window) -> SegmentSummary {
    let segment = window.segment;
    let (mut frames, samples): (Vec<_>, Vec<_>) = frames(evidence, window).unzip();
    frames.sort_unstable_by_key(|frame| {
        (frame.interval_ns, std::cmp::Reverse(frame.present_id.0))
    });
    let (ram, vram) = peaks(evidence, window);
    let stats = bench_stats::segment_stats(&samples, segment);
    let stutter_count = stats.as_ref().map(|stats| stats.hitches.len() as u64);
    let statistics = stats.map(|stats| statistics(stats.summary, ram, vram));
    let mut present_attempts = 0;
    let mut work_samples = 0;
    let mut observed_work = PresentWork {
        draws: 0,
        urgent_compiles: 0,
        urgent_links: 0,
        hold_ns: 0,
    };
    let mut timing = Timing::default();
    for event in &evidence.events {
        if let EventKind::Present {
            outcome,
            work,
            timing: sample,
            ..
        } = event.kind
            && window.contains(event.at_ns.0)
        {
            present_attempts += 1;
            if outcome == PresentOutcome::Accepted {
                timing.record(sample);
            }
            if let Some(work) = work {
                work_samples += 1;
                observed_work.draws = observed_work.draws.saturating_add(work.draws);
                observed_work.urgent_compiles = observed_work
                    .urgent_compiles
                    .saturating_add(work.urgent_compiles);
                observed_work.urgent_links =
                    observed_work.urgent_links.saturating_add(work.urgent_links);
                observed_work.hold_ns = observed_work.hold_ns.saturating_add(work.hold_ns);
            }
        }
    }
    SegmentSummary {
        segment,
        statistics,
        stutter_count,
        present_attempts,
        work_samples,
        observed_work: (work_samples > 0).then_some(observed_work),
        worst_frames: frames
            .into_iter()
            .rev()
            .take(WORST_FRAMES)
            .collect(),
        timing,
    }
}

fn peaks(evidence: &Evidence, window: Window) -> (Option<u64>, Option<u64>) {
    let mut ram = None;
    let mut vram = None;
    for event in &evidence.events {
        if let EventKind::Resources {
            ram_bytes,
            vram_bytes,
        } = event.kind
            && window.contains(event.at_ns.0)
        {
            ram = ram.max(ram_bytes);
            vram = vram.max(vram_bytes);
        }
    }
    (ram, vram)
}

fn statistics(summary: Summary, ram_bytes: Option<u64>, vram_bytes: Option<u64>) -> Statistics {
    Statistics {
        interval_count: summary.interval_count,
        mean_fps: summary.mean_fps,
        low_1_percent_fps: summary.low_1_percent_fps,
        low_0_1_percent_fps: summary.low_0_1_percent_fps,
        median_frame_ms: summary.median_frame_ms,
        p99_frame_ms: summary.p99_frame_ms,
        p999_frame_ms: summary.p999_frame_ms,
        max_frame_ms: summary.max_frame_ms,
        sampled_peak_ram_bytes: ram_bytes,
        sampled_peak_vram_bytes: vram_bytes,
    }
}

/// Summarizes presented/paced frame timestamps (real + generated) captured during `--allow-fg`.
pub(crate) fn summarize_shown(evidence: &Evidence) -> Option<ShownStatistics> {
    let mut timestamps: Vec<u64> = Vec::new();
    let mut generated_frames: Option<u64> = Some(0);
    for event in &evidence.events {
        if let EventKind::ShownRun {
            timestamps_ns,
            generated_count,
        } = &event.kind
        {
            timestamps.extend_from_slice(timestamps_ns);
            generated_frames = match (generated_frames, generated_count) {
                (Some(total), Some(count)) => Some(total.saturating_add(*count)),
                _ => None,
            };
        }
    }
    if timestamps.len() < 2 {
        return None;
    }
    timestamps.sort_unstable();
    let intervals: Vec<u64> = timestamps
        .windows(2)
        .filter_map(|w| w[1].checked_sub(w[0]).filter(|&dt| dt > 0))
        .collect();
    if intervals.is_empty() {
        return None;
    }
    let (pacing_jitter_ms, pacing_p95_delta_ms) = if intervals.len() >= 2 {
        let mut deltas: Vec<u64> = intervals
            .windows(2)
            .map(|w| w[1].abs_diff(w[0]))
            .collect();
        let sum: u128 = deltas.iter().map(|&d| u128::from(d)).sum();
        let mean_ms = (sum as f64 / deltas.len() as f64) / 1_000_000.0;
        deltas.sort_unstable();
        (mean_ms, nearest_rank(&deltas, 95) as f64 / 1_000_000.0)
    } else {
        (0.0, 0.0)
    };
    let summary = bench_stats::summarize_intervals(intervals)?;
    Some(ShownStatistics {
        interval_count: summary.interval_count,
        mean_fps: summary.mean_fps,
        low_1_percent_fps: summary.low_1_percent_fps,
        low_0_1_percent_fps: summary.low_0_1_percent_fps,
        median_frame_ms: summary.median_frame_ms,
        p99_frame_ms: summary.p99_frame_ms,
        p999_frame_ms: summary.p999_frame_ms,
        max_frame_ms: summary.max_frame_ms,
        generated_frames,
        pacing_jitter_ms,
        pacing_p95_delta_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::test_fixture::{complete_run, golden_intervals_ms, wall_ms};
    use super::{measured, measured_window};
    use crate::benchmark::{EventKind, Evidence, PresentOutcome};

    fn statistics(evidence: &Evidence) -> crate::benchmark::Statistics {
        measured(evidence).expect("a measured flight carries statistics")
    }

    #[test]
    fn summarize_shown_measures_pacing_jitter_and_fps() {
        let mut evidence = complete_run(&[16, 16, 16]);
        // Alternating 12 ms / 4 ms intervals -> mean 8 ms (125 FPS), every consecutive delta is 8 ms.
        let timestamps_ns = vec![
            1_000_000_000,
            1_012_000_000,
            1_016_000_000,
            1_028_000_000,
            1_032_000_000,
        ];
        evidence.events.push(crate::benchmark::Event {
            seq: 999,
            at_ns: crate::benchmark::MonotonicNs(1_040_000_000),
            kind: EventKind::ShownRun {
                timestamps_ns,
                generated_count: Some(2),
            },
        });
        let shown = super::summarize_shown(&evidence).expect("shown stats");
        assert_eq!(shown.interval_count, 4);
        assert_eq!(shown.generated_frames, Some(2));
        assert!((shown.mean_fps - 125.0).abs() < 1e-6);
        assert!((shown.pacing_jitter_ms - 8.0).abs() < 1e-6);
        assert!((shown.pacing_p95_delta_ms - 8.0).abs() < 1e-6);

        if let EventKind::ShownRun { generated_count, .. } = &mut evidence.events.last_mut().unwrap().kind {
            *generated_count = None;
        }
        let shown_unknown = super::summarize_shown(&evidence).expect("shown stats with unknown generated count");
        assert_eq!(shown_unknown.interval_count, 4);
        assert_eq!(shown_unknown.generated_frames, None);
    }

    #[test]
    fn report_averages_the_slowest_frame_times() {
        let evidence = complete_run(&golden_intervals_ms());
        let window = super::measured_window(&evidence).unwrap();
        assert_eq!((window.start_ns, window.end_ns), (1_000_000_000, 18_706_000_000));
        let statistics = statistics(&evidence);
        assert_eq!(statistics.interval_count, 1_000);
        assert!((statistics.mean_fps - 56.481_219_994_351_875).abs() < 1e-9);
        assert!(
            (statistics.low_1_percent_fps.expect("1% low") - 7.299_270_072_992_701).abs() < 1e-9
        );
        let low = statistics.low_0_1_percent_fps.expect("0.1% low");
        assert!((low - 3.333_333_333_333_333_5).abs() < 1e-9);
        assert_eq!(statistics.median_frame_ms, 17.0);
        assert_eq!(statistics.p99_frame_ms, Some(17.0));
        assert_eq!(statistics.p999_frame_ms, Some(220.0));
        assert_eq!(statistics.max_frame_ms, 300.0);
    }

    #[test]
    fn sampled_peaks_ignore_samples_outside_the_measured_segment() {
        let statistics = statistics(&complete_run(&wall_ms(8)));
        assert_eq!(statistics.sampled_peak_ram_bytes, Some(2 << 30));
        assert_eq!(statistics.sampled_peak_vram_bytes, Some(3 << 30));
    }

    #[test]
    fn short_runs_withhold_lows_and_high_percentiles() {
        let cases = [
            (99, None, None, None, None),
            (100, Some(1000.0 / 99.0), None, Some(99.0), None),
            (999, Some(1000.0 / 99.0), None, Some(99.0), None),
            (
                1_000,
                Some(1000.0 / 99.0),
                Some(1000.0 / 99.0),
                Some(99.0),
                Some(99.0),
            ),
        ];
        for (count, low_1, low_0_1, p99, p999) in cases {
            let statistics = statistics(&complete_run(&vec![99u32; count]));
            assert_eq!(statistics.low_1_percent_fps, low_1, "1% low at {count}");
            assert_eq!(
                statistics.low_0_1_percent_fps, low_0_1,
                "0.1% low at {count}"
            );
            assert_eq!(statistics.p99_frame_ms, p99, "p99 at {count}");
            assert_eq!(statistics.p999_frame_ms, p999, "p99.9 at {count}");
        }
    }

    #[test]
    fn only_the_benchmark_lap_is_scored() {
        // 50 even frames a second for 10 s, then the last second at 20.
        let mut intervals = vec![20; 500];
        intervals.extend([50; 20]);
        let mut evidence = complete_run(&intervals);
        let score = super::lap_score(&evidence).expect("a finished lap has a score");
        assert_eq!((score.seconds, score.low_1_percent_fps), (11, 20.0));
        assert_eq!(super::diagnose(&evidence).lap, Some(score));

        evidence.route_hash = Some(crate::benchmark::RouteHash("ab".repeat(32)));
        assert_eq!(super::lap_score(&evidence), None);
    }

    #[test]
    fn a_rejected_present_ends_the_stretch_of_intervals() {
        let mut evidence = complete_run(&wall_ms(8));
        for event in &mut evidence.events {
            if let EventKind::Present {
                present_id,
                outcome,
                ..
            } = &mut event.kind
                && present_id.0 == 4
            {
                *outcome = PresentOutcome::Rejected;
            }
        }
        let measured = measured_window(&evidence).expect("segments");
        assert_eq!(super::intervals(&evidence, measured).len(), 6);
    }
}

#[cfg(test)]
pub(crate) mod test_fixture {
    use super::super::{
        CacheState, Clock, Event, EventKind, Evidence, FlushOutcome, MonotonicNs, PresentId,
        PresentOutcome, PresentWork, Provenance, RouteHash, RunId, RunOutcome, Segment, provenance,
    };

    pub(crate) const MEASURED_START: u64 = 1_000_000_000;

    /// Frame times with ten stalls of different lengths among 1,000 intervals.
    pub(crate) fn golden_intervals_ms() -> Vec<u32> {
        let mut intervals = Vec::with_capacity(1_000);
        for _ in 0..495 {
            intervals.extend_from_slice(&[16, 17]);
        }
        intervals.extend_from_slice(&[60, 70, 80, 90, 100, 120, 150, 180, 220, 300]);
        intervals
    }

    pub(crate) fn wall_ms(count: usize) -> Vec<u32> {
        (0..count)
            .map(|index| if index % 5 == 0 { 20 } else { 16 })
            .collect()
    }

    fn started(segment: Segment) -> EventKind {
        EventKind::SegmentStarted { segment }
    }

    fn ended(segment: Segment) -> EventKind {
        EventKind::SegmentEnded { segment }
    }

    fn present(id: u64, outcome: PresentOutcome) -> EventKind {
        EventKind::Present {
            present_id: PresentId(id),
            outcome,
            work: Some(PresentWork {
                draws: 0,
                urgent_compiles: 0,
                urgent_links: 0,
                hold_ns: 0,
            }),
            timing: super::super::PresentTiming {
                hud_cpu_present_ns: Some(12),
                hud_gpu_compose_ns: Some(17),
                ..Default::default()
            },
        }
    }

    fn resources(ram: u64, vram: u64) -> EventKind {
        EventKind::Resources {
            ram_bytes: Some(ram),
            vram_bytes: Some(vram),
        }
    }

    /// A complete run: full route, no retakes, present progress, and every provenance field.
    pub(crate) fn complete_run(intervals_ms: &[u32]) -> Evidence {
        let mut events = vec![
            (0, started(Segment::Warmup)),
            (0, resources(9 << 30, 9 << 30)),
            (0, present(1, PresentOutcome::Rejected)),
            (MEASURED_START, ended(Segment::Warmup)),
            (MEASURED_START, started(Segment::Measured)),
        ];
        let mut at = MEASURED_START;
        events.push((at, present(2, PresentOutcome::Accepted)));
        events.push((at, resources(2 << 30, 3 << 30)));
        for (index, millis) in intervals_ms.iter().enumerate() {
            at += u64::from(*millis) * 1_000_000;
            events.push((at, present(index as u64 + 3, PresentOutcome::Accepted)));
        }
        events.push((at + 1_000_000, ended(Segment::Measured)));
        events.push((at + 1_000_000, started(Segment::Cooldown)));
        events.push((at + 2_000_000, resources(9 << 30, 9 << 30)));
        events.push((at + 2_000_000, ended(Segment::Cooldown)));
        events.push((
            at + 2_000_000,
            EventKind::HudRun {
                levels: vec![super::super::HudLevel {
                    at_ns: MEASURED_START,
                    level: jaxe_core::hud::Level::Full,
                }],
                sampler: Some(vec![super::super::HudSamplerSpan {
                    start_ns: MEASURED_START,
                    end_ns: MEASURED_START + 525,
                }]),
            },
        ));
        events.push((
            at + 3_000_000,
            EventKind::RunEnded {
                outcome: RunOutcome::Completed,
            },
        ));
        events.push((
            at + 4_000_000,
            EventKind::Flush {
                outcome: FlushOutcome::Complete,
                lost_events: 0,
            },
        ));
        let route_hash = RouteHash(jaxe_runtime::script_hook::builtin_benchmark_route_hash());
        Evidence {
            run_id: RunId("fixture".into()),
            route_hash: Some(route_hash),
            clock: Clock::Monotonic,
            launch_snapshot: Some(provenance::sanitize_snapshot(
                RunId("fixture".into()),
                [],
                [],
            )),
            provenance: Provenance {
                jaxe_revision: Some("fixture".into()),
                jaxe_dirty: Some(false),
                title_build_id: Some("fixture".into()),
                cpu: Some("fixture".into()),
                gpu: Some("fixture".into()),
                driver: Some("fixture".into()),
                kernel_release: Some("fixture".into()),
                cache: Some(CacheState::Cold),
                shader_object_cache: None,
                render_extent_px: Some([1920, 1080]),
                output_extent_px: Some([1920, 1080]),
                upscaler: Some("off".into()),
                frame_generation: Some(false),
            },
            events: events
                .into_iter()
                .enumerate()
                .map(|(index, (at_ns, kind))| Event {
                    seq: index as u64 + 1,
                    at_ns: MonotonicNs(at_ns),
                    kind,
                })
                .collect(),
        }
    }
}
