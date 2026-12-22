use std::fmt;

use jaxe_core::bench_stats::summarize_intervals;
use jaxe_gpu::light::{Stage, Timing};
use serde::Serialize;

use super::{Capture, SECOND};

#[derive(Default, Serialize)]
pub struct Report {
    pub headline: String,
    pub evidence: String,
    pub confidence: String,
    pub fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub hitches: usize,
    pub facts: Vec<(&'static str, String)>,
    pub settings: Vec<(&'static str, String)>,
}

impl fmt::Display for Report {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(out, "{}", self.headline)?;
        if !self.evidence.is_empty() {
            writeln!(out, "{}", self.evidence)?;
        }
        if !self.confidence.is_empty() {
            writeln!(out, "Confidence: {}", self.confidence)?;
        }
        if let Some(fps) = self.fps {
            writeln!(out, "Native FPS: {fps:.1}")?;
        }
        if let Some(ms) = self.p99_ms {
            writeln!(out, "P99: {ms:.2} ms")?;
        }
        if let Some(ms) = self.max_ms {
            writeln!(out, "Worst frame: {ms:.2} ms")?;
        }
        writeln!(out, "Hitches: {}", self.hitches)?;
        for (label, value) in self.facts.iter().chain(&self.settings) {
            writeln!(out, "{label}: {value}")?;
        }
        Ok(())
    }
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = values.fold((0., 0u64), |(sum, n), v| (sum + v, n + 1));
    (n > 0).then(|| sum / n as f64)
}

impl Capture {
    pub fn intervals(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.frames
            .iter()
            .zip(self.frames.iter().skip(1))
            .map(|(a, b)| (b.at_us, b.at_us.saturating_sub(a.at_us)))
    }

    pub fn report(&self) -> Report {
        let mut report = Report {
            headline: "Too few frames".into(),
            ..Report::default()
        };
        let Some(summary) =
            summarize_intervals(self.intervals().map(|(_, us)| us.saturating_mul(1000)))
        else {
            return report;
        };
        report.fps = Some(summary.mean_fps);
        report.max_ms = Some(summary.max_frame_ms);
        report.p99_ms = summary.p99_frame_ms;
        let threshold = (2. * summary.median_frame_ms).max(summary.median_frame_ms + 8.);
        report.hitches = self
            .intervals()
            .filter(|(_, us)| *us as f64 > threshold * 1000.)
            .count();
        let first = &self.frames[0];
        let last = &self.frames[self.frames.len() - 1];
        let duration = last.at_us.saturating_sub(first.at_us);
        let third = duration / 3;
        let fps = |a, b| {
            mean(
                self.intervals()
                    .filter(|(end, _)| *end >= a && *end <= b)
                    .map(|(_, us)| us as f64),
            )
            .filter(|v| *v > 0.)
            .map(|us| 1e6 / us)
        };
        let trend = fps(first.at_us, first.at_us + third).zip(fps(last.at_us - third, last.at_us));
        let times = || self.frames.iter().skip(1).filter_map(|f| f.timing);
        let compiles = times()
            .map(|t| u64::from(t.urgent_compiles) + u64::from(t.urgent_links))
            .sum::<u64>();
        let late_compiles = self
            .intervals()
            .zip(self.frames.iter().skip(1))
            .filter(|((_, us), f)| {
                *us as f64 > threshold * 1000.
                    && f.timing
                        .is_some_and(|t| t.urgent_compiles != 0 || t.urgent_links != 0)
            })
            .count();
        let avg = |value: fn(Timing) -> u32| mean(times().map(|t| value(t) as f64 / 1000.));
        let gap = self
            .samples
            .back()
            .map_or(0, |(at, _)| at.saturating_sub(last.at_us));
        let samples = || {
            self.samples
                .iter()
                .filter(|(at, _)| (first.at_us..=last.at_us).contains(at))
                .map(|(_, s)| s)
        };
        let loads = samples().filter_map(|s| s.gpu_percent.filter(|p| *p <= 100));
        let gpu_samples = loads.clone().count();
        let gpu = mean(loads.map(|v| v as f64));
        let min_free = samples().filter_map(|s| s.vram_free_mib).min();
        let start = samples().next();
        let end = samples().next_back();
        let skips = start.zip(end).map_or(0, |(a, b)| {
            b.pager_budget_skips.saturating_sub(a.pager_budget_skips)
        });
        let pressure = samples()
            .filter(|s| s.vram_free_mib.is_some_and(|m| m < 512))
            .count();
        let frame_ms = 1000. / summary.mean_fps;
        let limiter = avg(|t| t.limiter_us).unwrap_or_default();
        let cpu = avg(|t| t.sim_cpu_us).unwrap_or_default();
        let (missing, missed_gpu) = self
            .losses
            .iter()
            .fold((0_u64, 0_u64), |(a, b), (_, x, y)| {
                (a.saturating_add(*x), b.saturating_add(*y))
            });
        let mut tail = (gap >= 2 * SECOND).then(|| format!("{:.1} s", gap as f64 / SECOND as f64));
        let (title, confidence, evidence) = if missing > 0 {
            (
                "Parts are missing",
                "",
                format!("{missing} frames were not recorded, so the timings can have gaps."),
            )
        } else if self.interrupted {
            (
                "The recording was cut short",
                "",
                "The game closed before the recording was done.".into(),
            )
        } else if duration < SECOND * 2 || summary.interval_count < 30 {
            (
                "A short recording",
                "",
                "There are too few frames to say what limits the fps.".into(),
            )
        } else if pressure >= 3 && skips > 0 {
            (
                "Video memory may be short",
                "Moderate",
                format!(
                    "VRAM fell to {} MiB free. Streaming skipped {skips} allocations to stay within budget.",
                    min_free.unwrap_or_default()
                ),
            )
        } else if late_compiles > 0 && late_compiles * 2 >= report.hitches {
            (
                "Shaders were built during the hitches",
                "Moderate",
                format!(
                    "Urgent compiles or links occurred in {late_compiles} of {} late frames.",
                    report.hitches
                ),
            )
        } else if limiter > frame_ms * 0.25 {
            (
                "The fps cap is the limit",
                "High",
                format!("The cap waited {limiter:.1} ms a frame on average."),
            )
        } else if let Some(busy) = gpu.filter(|p| *p >= 95. && gpu_samples >= 4) {
            (
                "The graphics card is the likely limit",
                "Moderate",
                format!("The card was {busy:.0}% busy on average, all programs together."),
            )
        } else if cpu > frame_ms * 0.85 && gpu_samples >= 4 && gpu.is_some_and(|p| p < 85.) {
            (
                "The processor is the likely limit",
                "Moderate",
                format!(
                    "The game's main thread worked {cpu:.1} ms of each {frame_ms:.1} ms frame."
                ),
            )
        } else if let Some((early, late)) =
            trend.filter(|(a, b)| *b < a * 0.85 && duration >= 12 * SECOND)
        {
            (
                "The fps fell over time",
                "Low",
                format!(
                    "{early:.1} fps in the first third, {late:.1} in the last. Why is not clear."
                ),
            )
        } else if let Some(time) = tail.take() {
            (
                "Frames stopped",
                "",
                format!("No frames in the last {time}."),
            )
        } else {
            ("Nothing stands out", "", {
                let n = self.intervals().filter(|(_, us)| *us > 50_000).count();
                let frames = match n {
                    0 => "No frames".into(),
                    1 => "One frame".into(),
                    _ => format!("{n} frames"),
                };
                format!(
                    "Median frame time was {:.1} ms. {frames} exceeded 50 ms.",
                    summary.median_frame_ms
                )
            })
        };
        report.headline = title.into();
        report.confidence = confidence.into();
        report.evidence = evidence;
        let facts = &mut report.facts;
        if let Some(time) = tail {
            facts.push(("No frames at the end", time));
        }
        if missed_gpu > 0 {
            facts.push(("Card readings that failed", missed_gpu.to_string()));
        }
        if self.reduced {
            facts.push(("Detail", "Thinned out to keep the file small".into()));
        }
        if let Some((a, b)) = trend {
            facts.push(("First and last third", format!("{a:.1} → {b:.1} FPS")));
        }
        if let Some((a, b)) = self
            .session
            .iter()
            .find(|w| w.frames >= 30)
            .zip(self.session.iter().rev().find(|w| w.frames >= 30))
            && a.end_us < b.start_us
            && a.end_us > a.start_us
            && b.end_us > b.start_us
        {
            let rate = |w: &super::Window| w.frames as f64 * 1e6 / (w.end_us - w.start_us) as f64;
            facts.push(("Fps of the whole session", format!("{:.1} → {:.1}", rate(a), rate(b))));
        }
        facts.push((
            "Generated",
            last.generated.saturating_sub(first.generated).to_string(),
        ));
        let confirmed = last.confirmed.saturating_sub(first.confirmed);
        facts.push((
            "Seen on the screen",
            if confirmed > 0 {
                confirmed.to_string()
            } else {
                "Not seen".into()
            },
        ));
        if times().next().is_some() {
            facts.push(("Shaders built in a hurry", compiles.to_string()));
        }
        for (label, ms) in [
            ("Simulation CPU", avg(|t| t.sim_cpu_us)),
            ("Sim to present", avg(|t| t.sim_to_present_us)),
            ("Queue wait", avg(|t| t.queue_us)),
            ("Display wait", avg(|t| t.display_wait_us)),
            ("GPU flip wait", avg(|t| t.flip_wait_us)),
            ("GPU fence wait", avg(|t| t.fence_us)),
            ("Acquire", avg(|t| t.acquire_us)),
            ("Present call", avg(|t| t.present_us)),
            ("Limiter", Some(limiter)),
            ("Anti-Lag", avg(|t| t.anti_lag_us)),
        ] {
            if let Some(ms) = ms.filter(|ms| *ms >= 0.001) {
                facts.push((label, format!("{ms:.2} ms/frame")));
            }
        }
        if let Some(us) = mean(times().filter_map(|t| t.feed_host_us).map(f64::from)) {
            facts.push(("Mean Feed host time", format!("{:.2} ms/frame", us / 1000.)));
        }
        if let Some(calls) = mean(times().filter_map(|t| t.dispatch_x_calls).map(f64::from)) {
            facts.push(("Mean DispatchX", format!("{calls:.2} calls/frame")));
        }
        for (stage, label) in [
            (Stage::Pacer, "GPU busy (pacer)"),
            (Stage::GraphicsBatch, "Graphics batch"),
            (Stage::ComputeBatch, "Compute batch"),
            (Stage::Composition, "Present pass"),
        ] {
            if let Some(us) = mean(
                self.gpu
                    .iter()
                    .filter(|s| s.stage == stage)
                    .map(|s| s.duration_us as f64),
            ) {
                facts.push((label, format!("{:.3} ms/sample", us / 1000.)));
            }
        }
        if let Some(delay) = mean(
            self.gpu
                .iter()
                .filter_map(|g| g.queue_delay_us)
                .map(|us| us as f64 / 1000.),
        ) {
            facts.push(("GPU queue delay", format!("{delay:.2} ms/sample")));
        }
        if let Some(p) = gpu {
            facts.push(("GPU busy", format!("{p:.0}%")));
        }
        if let Some(mib) = min_free {
            facts.push(("Least free video memory", format!("{mib} MiB")));
        }
        for (label, value, unit) in [
            (
                "GPU clock",
                (|s: &super::System| s.gpu_mhz) as fn(&super::System) -> Option<u64>,
                "MHz",
            ),
            ("GPU power", |s| s.gpu_watts, "W"),
            ("GPU temperature", |s| s.gpu_celsius, "°C"),
        ] {
            if let Some(v) = mean(samples().filter_map(value).map(|v| v as f64)) {
                facts.push((label, format!("{v:.0} {unit}")));
            }
        }
        let settings = &mut report.settings;
        settings.push(("Jaxe", format!("{} ({})", self.version, self.build)));
        settings.push(("CPU", self.cpu.clone()));
        if let Some(s) = end.or_else(|| self.samples.back().map(|(_, s)| s)) {
            settings.push(("CPU affinity", s.affinity.clone()));
            settings.push(("Console", s.console.clone()));
            settings.push(("GPU", s.gpu.clone()));
            if let Some(v) = s.driver_version {
                settings.push(("Vulkan driver", format!("{v:#x}")));
            }
            let dims = |[w, h]: [u32; 2]| format!("{w} × {h}");
            if s.output[0] > 0 {
                settings.push(("Output", dims(s.output)));
            }
            if s.interval_us > 0 {
                settings.push((
                    "Target rate",
                    format!("{:.1} FPS", 1e6 / s.interval_us as f64),
                ));
            }
            if s.render[0] > 0 {
                settings.push(("Render", dims(s.render)));
            }
            settings.push((
                "Upscaler",
                s.upscaler.clone().unwrap_or_else(|| "Not detected".into()),
            ));
            settings.push((
                "Frame generation",
                s.frame_generation.clone().unwrap_or_else(|| "Off".into()),
            ));
            settings.push(("Frame start", s.frame_start.clone()));
            settings.push(("HDR", if s.hdr { "On" } else { "Off" }.into()));
            settings.push(("VSync", if s.vsync { "On" } else { "Off" }.into()));
            let changes = samples()
                .zip(samples().skip(1))
                .filter(|(a, b)| {
                    a.output != b.output
                        || a.render != b.render
                        || a.frame_start != b.frame_start
                        || a.upscaler != b.upscaler
                        || a.frame_generation != b.frame_generation
                        || a.interval_us != b.interval_us
                        || a.vsync != b.vsync
                        || a.hdr != b.hdr
                })
                .count();
            if changes > 0 {
                settings.push(("Display changes", changes.to_string()));
            }
            if let Some(a) = start {
                for (key, pair) in [
                    ("Read from disk", a.disk_read_bytes.zip(s.disk_read_bytes)),
                    (
                        "Uploaded to VRAM",
                        Some((a.pager_upload_bytes, s.pager_upload_bytes)),
                    ),
                    (
                        "CPU copies to VRAM",
                        Some((a.pager_cpu_bytes, s.pager_cpu_bytes)),
                    ),
                ] {
                    if let Some((from, to)) = pair
                        && to > from
                    {
                        facts.push((key, format!("{:.1} MiB", (to - from) as f64 / 1048576.)));
                    }
                }
                for (key, pair) in [
                    ("Free video memory", a.vram_free_mib.zip(s.vram_free_mib)),
                    ("GTT", a.gtt_mib.zip(s.gtt_mib)),
                    (
                        "Read buffers",
                        a.stream_buffers_mib.zip(s.stream_buffers_mib),
                    ),
                    ("Process VRAM", a.process_vram_mib.zip(s.process_vram_mib)),
                    (
                        "Texture gaps",
                        a.texture_fragmented_mib.zip(s.texture_fragmented_mib),
                    ),
                    ("Process RAM", a.rss_mib.zip(s.rss_mib)),
                ] {
                    if let Some((from, to)) = pair {
                        facts.push((key, format!("{from} → {to} MiB")));
                    }
                }
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jaxe_gpu::light::Frame;

    #[test]
    fn workload_means_include_idle_intervals_and_skip_missing_measurements() {
        let old: Timing = serde_json::from_value(serde_json::json!({
            "sim_cpu_us": 0, "sim_to_present_us": 0, "queue_us": 0,
            "display_wait_us": 0, "flip_wait_us": 0, "fence_us": 0,
            "acquire_us": 0, "present_us": 0, "limiter_us": 0, "anti_lag_us": 0,
            "urgent_compiles": 0, "urgent_links": 0, "draws": 0
        }))
        .unwrap();
        let measured = |us, calls| Timing {
            feed_host_us: Some(us),
            dispatch_x_calls: Some(calls),
            ..old
        };
        let mut clip = Capture::new();
        let mut push = |timing| {
            clip.frames.push_back(Frame {
                interval_ns: None,
                output: [0; 2],
                at_us: clip.frames.len() as u64 * 10_000,
                generated: 0,
                confirmed: 0,
                timing,
            });
        };
        push(Some(measured(90_000, 99)));
        push(Some(old));
        push(None);
        push(Some(measured(3_000, 5)));
        push(Some(measured(0, 0)));

        let facts = |clip: &Capture| {
            clip.report()
                .facts
                .into_iter()
                .collect::<std::collections::HashMap<_, _>>()
        };
        let mixed = facts(&clip);
        assert_eq!(mixed["Mean Feed host time"], "1.50 ms/frame");
        assert_eq!(mixed["Mean DispatchX"], "2.50 calls/frame");

        clip.frames.truncate(3);
        let missing = facts(&clip);
        assert!(!missing.contains_key("Mean Feed host time"));
        assert!(!missing.contains_key("Mean DispatchX"));
    }
}
