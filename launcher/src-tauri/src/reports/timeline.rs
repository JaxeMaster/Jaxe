//! `Add-ReportEvents`: an index of a run's log for those who read the report. Only what is in the log of the same zip,
//! and only fixed words and numbers: no names of threads, stacks or the rest of a crash line.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::logs::{units, without_colours};
use super::pattern;

/// The latest of each kind that stay, so that a burst of spikes takes no mark or stall away.
const PER_KIND: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Boot,
    Mark,
    Spike,
    Stall,
    Failure,
    Attribution,
}

#[derive(Default)]
pub struct Timeline {
    total: usize,
    /// In the order of the log.
    rows: Vec<(Kind, String)>,
    /// The whole run's, even when only the end of its log is there.
    totals: Option<String>,
    worst: Option<(f64, String)>,
}

impl Timeline {
    /// Adds the events of whole lines.
    pub fn add(&mut self, text: &str) {
        const SIGNS: [&str; 7] = [
            "perf log: mark",
            "frame spike ",
            "stall: no ",
            "jaxe: ",
            "hitch totals",
            "boot stage=",
            "hitch attribution",
        ];
        // A spike's line can carry other text in between. `$` is before the line's end, so `\r` may be in the match.
        static EVENT: LazyLock<Regex> = pattern!(concat!(
            r"(?m)^(?:(?<at>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,9})?Z) +(?:",
            r"INFO jaxe_gpu::perflog: perf log: mark mark=(?<mark>[0-9]{1,10})",
            r"(?<fields>(?: (?:frame|pipelines_pending|dropped_since_reset|shader_misses|errors|warnings)=[0-9]{1,20}){0,6}",
            r"(?: category=(?:general|visual|audio|stutter|input|streaming))?)\r?$",
            r"|INFO jaxe_gpu::session: boot stage=(?<boot>start|prepared|mapped|device|title|first_present|first_scene) elapsed_ms=(?<ms>[0-9]{1,20})\r?$",
            r"|INFO jaxe_gpu::host: hitch totals ge100_ms=(?<hitches>[0-9]{1,10}) ge500_ms=(?<freezes>[0-9]{1,10})\r?$",
            r"|INFO jaxe_gpu::frame_trace: hitch attribution frame=(?<hitch>[0-9]{1,20}) interval_us=(?<interval>[0-9]{1,10}) ",
            r"signal=(?<signal>cpu_prepare|gpu_wait|compilation|streaming|present|unexplained) strongest_us=(?<strongest>[0-9]{1,20})\r?$",
            r"|INFO jaxe_gpu::overlay::threads: frame spike (?<spike>[0-9]{1,10}\.[0-9]) ms \(recent median (?<median>[0-9]{1,10}\.[0-9]) ms\), ",
            r"GPU waits (?<gpu>[0-9]{1,20}\.[0-9]) ms, longest pipeline wait (?<pipeline>[0-9]{1,20}\.[0-9]) ms\. ",
            r"Nearby sample(?<sample>[^\r\n]*) frame=(?<slow>[0-9]{1,20})\r?$",
            r"|WARN jaxe_gpu::stall: stall: no (?<progress>frame begun|successful Present) for (?<stall>[0-9]{1,20}) s \(frame (?<still>[0-9]{1,20})\);)",
            r"|jaxe: (?<failure>host GPU failure|host GPU not responding|unhandled exception|panic on thread|host abort)\b)",
        ));
        if !SIGNS.iter().any(|sign| text.contains(sign)) {
            return;
        }
        for event in EVENT.captures_iter(&without_colours(text)) {
            self.event(&event);
        }
    }

    fn event(&mut self, found: &Captures) {
        let get = |name| found.name(name).map_or("", |m| m.as_str());
        let has = |name| found.name(name).is_some();
        let at = get("at");
        let (kind, line) = if has("hitches") {
            self.totals = Some(format!(
                "Run totals at {at}  >=100 ms {}  >=500 ms {}",
                get("hitches"),
                get("freezes")
            ));
            return;
        } else if has("signal") {
            let line = format!(
                "{at}  hitch frame={}  {} us  signal={}  strongest={} us",
                get("hitch"),
                get("interval"),
                get("signal"),
                get("strongest")
            );
            (Kind::Attribution, line)
        } else if has("boot") {
            (
                Kind::Boot,
                format!("{at}  boot {}  +{} ms", get("boot"), get("ms")),
            )
        } else if has("mark") {
            (
                Kind::Mark,
                format!("{at}  mark #{}{}", get("mark"), get("fields")),
            )
        } else if has("spike") {
            if units(get("sample")) > 2048 {
                return;
            }
            let line = format!(
                "{at}  spike frame={}  {} ms, median {} ms, GPU waits {} ms, longest pipeline wait {} ms",
                get("slow"),
                get("spike"),
                get("median"),
                get("gpu"),
                get("pipeline")
            );
            let length = get("spike").parse().unwrap_or(0.0);
            if self
                .worst
                .as_ref()
                .is_none_or(|(longest, _)| length > *longest)
            {
                self.worst = Some((length, line.clone()));
            }
            (Kind::Spike, line)
        } else if has("stall") {
            let line = format!(
                "{at}  stall frame={}  no {} for {} s",
                get("still"),
                get("progress"),
                get("stall")
            );
            (Kind::Stall, line)
        } else {
            (
                Kind::Failure,
                format!("time unavailable  {}", get("failure")),
            )
        };
        self.total += 1;
        if self.rows.iter().filter(|(k, _)| *k == kind).count() >= PER_KIND
            && let Some(oldest) = self.rows.iter().position(|(k, _)| *k == kind)
        {
            self.rows.remove(oldest);
        }
        self.rows.push((kind, line));
    }

    /// The text of `timeline-<stamp>.txt`, `None` without events. `excerpt`: the zip has only the end of the log.
    pub fn text(&self, log: &str, excerpt: bool) -> Option<String> {
        if self.total == 0 && self.totals.is_none() {
            return None;
        }
        let scope = if excerpt { "log excerpt" } else { "full log" };
        let mut lines = vec![
            format!(
                "{log} ({scope})  {} of {} events, latest {PER_KIND} per type",
                self.rows.len(),
                self.total
            ),
            "Log order, UTC. Spike reports can arrive late. Compare frame numbers. Waits can overlap."
                .to_owned(),
        ];
        lines.extend(self.totals.clone());
        if let Some((_, worst)) = &self.worst
            && !self.rows.iter().any(|(_, line)| line == worst)
        {
            lines.push(format!("Largest earlier logged spike  {worst}"));
        }
        lines.extend(self.rows.iter().map(|(_, line)| line.clone()));
        Some(lines.join("\r\n") + "\r\n")
    }
}
