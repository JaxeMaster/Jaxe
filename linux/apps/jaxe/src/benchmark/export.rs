use std::io::Write;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use super::{EventKind, Evidence, HudLevel, PresentOutcome, Report, SCHEMA_VERSION, ShownStatistics, stats};

const REPORT_KEYS: [&str; 8] = [
    "schema_version",
    "evidence",
    "statistics",
    "shown",
    "diagnosis",
    "lows_definition",
    "hud",
    "timing",
];
const SHOWN_STATISTICS_KEYS: [&str; 11] = [
    "interval_count",
    "mean_fps",
    "low_1_percent_fps",
    "low_0_1_percent_fps",
    "median_frame_ms",
    "p99_frame_ms",
    "p999_frame_ms",
    "max_frame_ms",
    "generated_frames",
    "pacing_jitter_ms",
    "pacing_p95_delta_ms",
];
const EVIDENCE_KEYS: [&str; 6] = [
    "run_id",
    "route_hash",
    "clock",
    "provenance",
    "launch_snapshot",
    "events",
];
const PROVENANCE_KEYS: [&str; 13] = [
    "jaxe_revision",
    "jaxe_dirty",
    "title_build_id",
    "cpu",
    "gpu",
    "driver",
    "kernel_release",
    "cache",
    "shader_object_cache",
    "render_extent_px",
    "output_extent_px",
    "upscaler",
    "frame_generation",
];
const BEFORE_SCHEMA_5_REPORT_KEYS: [&str; 1] = ["verdict"];
const BEFORE_SCHEMA_5_EVIDENCE_KEYS: [&str; 2] = ["checks", "requirements"];
const BEFORE_SCHEMA_5_STATISTICS_KEYS: [&str; 1] = ["diagnostic"];
const BEFORE_SCHEMA_5_REQUIREMENTS_KEYS: [&str; 2] = ["route_hash", "qualification"];
const BEFORE_SCHEMA_5_QUALIFICATION_KEYS: [&str; 3] = ["status", "geometry_hash", "offline_report_digest"];
const BEFORE_SCHEMA_5_VERDICT_KEYS: [&str; 2] = ["status", "reasons"];
const EVENT_KEYS: [&str; 16] = [
    "seq",
    "at_ns",
    "event",
    "segment",
    "present_id",
    "outcome",
    "ram_bytes",
    "vram_bytes",
    "lost_events",
    "work",
    "timing",
    "levels",
    "sampler",
    "losses",
    "timestamps_ns",
    "generated_count",
];
const TIMING_KEYS: [&str; 11] = [
    "sim_to_present_ns",
    "cpu_busy_ns", "gpu_busy_ns", "gpu_span_ns", "gfx_busy_ns", "composition_gpu_span_ns",
    "gpu_status", "title_queries_lost", "composition_query_lost",
    "hud_cpu_present_ns", "hud_gpu_compose_ns",
];
const HUD_TIMING_KEYS: [&str; 3] = ["cpu_present_ns", "cpu_sampler_ns", "gpu_compose_ns"];
const HUD_DURATION_KEYS: [&str; 3] = ["total", "p50", "p99"];
const TIMING_SUMMARY_KEYS: [&str; 11] = [
    "sim_to_present_ns",
    "cpu_busy_ns", "gpu_busy_ns", "gpu_span_ns", "gfx_busy_ns", "composition_gpu_span_ns",
    "gpu_incomplete_windows", "gpu_missing_queries", "gpu_no_common_domain",
    "title_queries_lost", "composition_queries_lost",
];
const DURATION_KEYS: [&str; 4] = ["count", "min", "avg", "max"];
const WORK_KEYS: [&str; 4] = ["draws", "urgent_compiles", "urgent_links", "hold_ns"];
const BEFORE_SCHEMA_5_CHECK_KEYS: [&str; 6] = [
    "instruments_off",
    "card_faults",
    "peak_psi_some_avg10",
    "peak_vram_percent",
    "peak_gtt",
    "display_changed",
];
const DIAGNOSIS_KEYS: [&str; 3] = ["segments", "reported_lost_events", "lap"];
const LAP_KEYS: [&str; 6] = [
    "average_fps",
    "low_1_percent_fps",
    "low_5_percent_fps",
    "full_speed_percent",
    "worst_p99_frame_ms",
    "seconds",
];
const SEGMENT_KEYS: [&str; 8] = [
    "segment",
    "statistics",
    "stutter_count",
    "present_attempts",
    "work_samples",
    "observed_work",
    "worst_frames",
    "timing",
];
const FRAME_KEYS: [&str; 4] = ["present_id", "at_ns", "interval_ns", "work"];
const STATISTICS_KEYS: [&str; 10] = [
    "interval_count",
    "mean_fps",
    "low_1_percent_fps",
    "low_0_1_percent_fps",
    "median_frame_ms",
    "p99_frame_ms",
    "p999_frame_ms",
    "max_frame_ms",
    "sampled_peak_ram_bytes",
    "sampled_peak_vram_bytes",
];
const MAX_TEXT: usize = 160;
const NOT_AN_EXPORT: &str = "not a shareable benchmark export";

pub(crate) fn write(report: &Report, destination: &Path) -> Result<(), String> {
    let value = shareable(report)?;
    let mut bytes = serde_json::to_vec_pretty(&value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    persist(&bytes, destination)
}

pub(crate) fn copy_saved(source: &Path, run_id: &str, destination: &Path) -> Result<(), String> {
    let bytes = std::fs::read(source).map_err(|error| format!("{}: {error}", source.display()))?;
    validated_export(&bytes, run_id)?;
    if same_file(source, destination) {
        return Err("that is the run's own export file; choose another name".into());
    }
    persist(&bytes, destination).map_err(|error| format!("{}: {error}", destination.display()))
}

fn same_file(source: &Path, destination: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    if let (Ok(source), Ok(destination)) = (
        std::fs::canonicalize(source),
        std::fs::canonicalize(destination),
    ) && source == destination
    {
        return true;
    }
    let (Ok(source), Ok(destination)) = (std::fs::metadata(source), std::fs::metadata(destination))
    else {
        return false;
    };
    source.dev() == destination.dev() && source.ino() == destination.ino()
}

fn persist(bytes: &[u8], destination: &Path) -> Result<(), String> {
    crate::policy::ensure_outside_repo(destination).map_err(|error| error.to_string())?;
    let directory = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let written = || -> std::io::Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(bytes)?;
        temporary.as_file().sync_all()?;
        // The export is meant to be shared: readable like the old direct write, not owner-only.
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))?;
        temporary.persist(destination).map_err(|error| error.error)?;
        Ok(())
    };
    written().map_err(|error| error.to_string())
}

/// Confirms `bytes` is the shareable export of `run_id`, not a session or settings snapshot that
/// happens to sit in the benchmark folder. The version and the run the evidence belongs to must
/// match, and the document must carry only what the shareable export may publish.
fn validated_export(bytes: &[u8], run_id: &str) -> Result<(), String> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("{NOT_AN_EXPORT}: {error}"))?;
    let report = value.as_object().ok_or_else(|| NOT_AN_EXPORT.to_owned())?;
    let version = report.get("schema_version").and_then(Value::as_u64);
    let evidence_run = report
        .get("evidence")
        .and_then(Value::as_object)
        .and_then(|evidence| evidence.get("run_id"))
        .and_then(Value::as_str);
    let Some(version) = version.filter(|_| evidence_run == Some(run_id)) else {
        return Err(NOT_AN_EXPORT.to_owned());
    };
    check_allowlist(&value, version < u64::from(SCHEMA_VERSION)).map_err(|error| format!("{NOT_AN_EXPORT}: {error}"))?;
    check_text(&value).map_err(|error| format!("{NOT_AN_EXPORT}: {error}"))?;
    Ok(())
}

/// The versioned object, checked against the shareable allowlist before it leaves the process.
fn shareable(report: &Report) -> Result<Value, String> {
    if report.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "schema version {} is not {SCHEMA_VERSION}",
            report.schema_version
        ));
    }
    if report
        .evidence
        .launch_snapshot
        .as_ref()
        .is_some_and(|snapshot| {
            !snapshot.belongs_to(&report.evidence.run_id) || !snapshot.is_shareable()
        })
    {
        return Err("invalid benchmark launch snapshot".into());
    }
    let value = serde_json::to_value(Shareable {
        report,
        lows_definition: jaxe_core::bench_stats::LOWS_DEFINITION,
        hud: Hud {
            levels: report.evidence.hud_run().map_or(&[][..], |(levels, _)| levels),
            overhead_included: true,
        },
        timing: ReportTiming {
            hud: hud_timing(&report.evidence),
        },
        shown: stats::summarize_shown(&report.evidence),
        diagnosis: stats::diagnose(&report.evidence),
    })
    .map_err(|error| error.to_string())?;
    check_allowlist(&value, false)?;
    check_text(&value)?;
    Ok(value)
}

#[derive(Serialize)]
struct Shareable<'a> {
    #[serde(flatten)]
    report: &'a Report,
    lows_definition: &'static str,
    hud: Hud<'a>,
    timing: ReportTiming,
    #[serde(skip_serializing_if = "Option::is_none")]
    shown: Option<ShownStatistics>,
    diagnosis: stats::Diagnosis,
}

#[derive(Serialize)]
struct Hud<'a> {
    levels: &'a [HudLevel],
    overhead_included: bool,
}

#[derive(Serialize)]
struct ReportTiming {
    hud: HudTiming,
}

#[derive(Serialize, Default)]
struct HudTiming {
    cpu_present_ns: Option<HudDuration>,
    cpu_sampler_ns: Option<HudDuration>,
    gpu_compose_ns: Option<HudDuration>,
}

#[derive(Serialize)]
struct HudDuration {
    total: u64,
    p50: u64,
    p99: u64,
}

impl HudDuration {
    fn summarize(mut values: Vec<u64>) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        values.sort_unstable();
        Some(Self {
            total: values.iter().try_fold(0u64, |sum, &value| sum.checked_add(value))?,
            p50: stats::nearest_rank(&values, 50),
            p99: stats::nearest_rank(&values, 99),
        })
    }
}

fn hud_timing(evidence: &Evidence) -> HudTiming {
    let Some(window) = stats::measured_window(evidence) else {
        return HudTiming::default();
    };
    let Some((levels, sampler)) = evidence.hud_run() else {
        return HudTiming::default();
    };
    if !levels.first().is_some_and(|level| level.at_ns == window.start_ns)
        || levels.windows(2).any(|pair| pair[0].at_ns > pair[1].at_ns || pair[1].at_ns >= window.end_ns)
    {
        return HudTiming::default();
    }
    let mut frames: Vec<_> = evidence.events.iter().filter_map(|event| match event.kind {
        EventKind::Present { outcome: PresentOutcome::Accepted, timing, .. }
            if window.contains(event.at_ns.0) => Some((event.at_ns.0, timing)),
        _ => None,
    }).collect();
    frames.sort_unstable_by_key(|(at, _)| *at);
    let present = frames.iter().map(|(_, timing)| timing.hud_cpu_present_ns)
        .collect::<Option<Vec<_>>>().and_then(HudDuration::summarize);
    let gpu = frames.iter().map(|(_, timing)| timing.hud_gpu_compose_ns)
        .collect::<Option<Vec<_>>>().and_then(HudDuration::summarize);
    let sampler = sampler
        .filter(|samples| !frames.is_empty() && (!samples.is_empty() || gpu.as_ref().is_some_and(|gpu| gpu.total == 0)))
        .and_then(|samples| {
            let mut buckets = vec![0u64; frames.len()];
            for sample in samples {
                if sample.start_ns < window.start_ns || sample.end_ns > window.end_ns || sample.start_ns >= sample.end_ns {
                    return None;
                }
                let index = frames.partition_point(|(at, _)| *at < sample.end_ns).min(buckets.len() - 1);
                buckets[index] = buckets[index].checked_add(sample.end_ns - sample.start_ns)?;
            }
            HudDuration::summarize(buckets)
        });
    HudTiming { cpu_present_ns: present, cpu_sampler_ns: sampler, gpu_compose_ns: gpu }
}

fn check_allowlist(value: &Value, before_schema_5: bool) -> Result<(), String> {
    let report = object(value, "the report")?;
    let or_older = |keys: &[&'static str], older: &[&'static str]| {
        let mut keys = keys.to_vec();
        if before_schema_5 {
            keys.extend_from_slice(older);
        }
        keys
    };
    allowed(report, &or_older(&REPORT_KEYS, &BEFORE_SCHEMA_5_REPORT_KEYS), "the report")?;
    let statistics_keys = or_older(&STATISTICS_KEYS, &BEFORE_SCHEMA_5_STATISTICS_KEYS);
    let hud = object(member(report, "hud")?, "hud")?;
    allowed(hud, &["levels", "overhead_included"], "hud")?;
    allow_array_entries(hud, "levels", &["at_ns", "level"])?;
    let timing = object(member(report, "timing")?, "timing")?;
    allowed(timing, &["hud"], "timing")?;
    let hud_timing = object(member(timing, "hud")?, "HUD timing")?;
    allowed(hud_timing, &HUD_TIMING_KEYS, "HUD timing")?;
    for metric in HUD_TIMING_KEYS {
        allow_optional(hud_timing, metric, &HUD_DURATION_KEYS)?;
    }
    let evidence = object(member(report, "evidence")?, "evidence")?;
    allowed(evidence, &or_older(&EVIDENCE_KEYS, &BEFORE_SCHEMA_5_EVIDENCE_KEYS), "evidence")?;
    let provenance = object(member(evidence, "provenance")?, "provenance")?;
    allowed(provenance, &PROVENANCE_KEYS, "provenance")?;
    allow_optional(provenance, "shader_object_cache", &["key", "listed"])?;
    if let Some(cache) = provenance.get("shader_object_cache").and_then(Value::as_object) {
        let key = cache.get("key").and_then(Value::as_str);
        // The store names its own directory (`v2-<hash>` today); a later version bump renames it.
        if !key.is_some_and(|key| {
            (1..=64).contains(&key.len())
                && key.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'z' | b'-'))
        }) || cache.get("listed").and_then(Value::as_u64).is_none()
        {
            return Err("invalid shader-object cache observation".into());
        }
    }
    allow_optional(evidence, "checks", &BEFORE_SCHEMA_5_CHECK_KEYS)?;
    if let Some(checks) = evidence.get("checks").and_then(Value::as_object) {
        allow_optional(checks, "peak_gtt", &["status", "percent"])?;
    }
    allow_optional(evidence, "requirements", &BEFORE_SCHEMA_5_REQUIREMENTS_KEYS)?;
    if let Some(requirements) = evidence.get("requirements").and_then(Value::as_object) {
        allow_optional(requirements, "qualification", &BEFORE_SCHEMA_5_QUALIFICATION_KEYS)?;
    }
    allow_optional(report, "verdict", &BEFORE_SCHEMA_5_VERDICT_KEYS)?;
    let events = member(evidence, "events")?
        .as_array()
        .ok_or_else(|| "evidence events are not a list".to_owned())?;
    for event in events {
        let event = object(event, "an event")?;
        allowed(event, &EVENT_KEYS, "an event")?;
        allow_optional(event, "work", &WORK_KEYS)?;
        allow_optional(event, "timing", &TIMING_KEYS)?;
        allow_array_entries(event, "levels", &["at_ns", "level"])?;
        allow_array_entries(event, "sampler", &["start_ns", "end_ns"])?;
        allow_array_entries(event, "losses", &["start_ns", "end_ns"])?;
    }
    let diagnosis = object(member(report, "diagnosis")?, "diagnosis")?;
    allowed(diagnosis, &DIAGNOSIS_KEYS, "diagnosis")?;
    allow_optional(diagnosis, "lap", &LAP_KEYS)?;
    let segments = member(diagnosis, "segments")?
        .as_array()
        .ok_or_else(|| "diagnosis segments are not a list".to_owned())?;
    for segment in segments {
        let segment = object(segment, "a segment diagnosis")?;
        allowed(segment, &SEGMENT_KEYS, "a segment diagnosis")?;
        check_statistics(segment, &statistics_keys)?;
        allow_optional(segment, "timing", &TIMING_SUMMARY_KEYS)?;
        if let Some(timing) = segment.get("timing").and_then(Value::as_object) {
            for metric in &TIMING_SUMMARY_KEYS[..6] {
                allow_optional(timing, metric, &DURATION_KEYS)?;
            }
        }
        allow_optional(segment, "observed_work", &WORK_KEYS)?;
        let frames = member(segment, "worst_frames")?
            .as_array()
            .ok_or_else(|| "worst frames are not a list".to_owned())?;
        for frame in frames {
            let frame = object(frame, "a worst frame")?;
            allowed(frame, &FRAME_KEYS, "a worst frame")?;
            allow_optional(frame, "work", &WORK_KEYS)?;
        }
    }
    allow_optional(report, "shown", &SHOWN_STATISTICS_KEYS)?;
    check_statistics(report, &statistics_keys)
}

fn allow_array_entries(parent: &Map<String, Value>, key: &str, keys: &[&str]) -> Result<(), String> {
    if let Some(value) = parent.get(key).filter(|value| !value.is_null()) {
        let entries = value.as_array().ok_or_else(|| format!("{key} is not a list"))?;
        for entry in entries {
            allowed(object(entry, key)?, keys, key)?;
        }
    }
    Ok(())
}

fn allow_optional(parent: &Map<String, Value>, key: &str, keys: &[&str]) -> Result<(), String> {
    if let Some(value) = parent.get(key).filter(|value| !value.is_null()) {
        allowed(object(value, key)?, keys, key)?;
    }
    Ok(())
}

fn check_statistics(parent: &Map<String, Value>, keys: &[&str]) -> Result<(), String> {
    if let Some(statistics) = parent.get("statistics").filter(|value| !value.is_null()) {
        let statistics = object(statistics, "statistics")?;
        allowed(statistics, keys, "statistics")?;
        for key in ["mean_fps", "median_frame_ms", "max_frame_ms"] {
            number(statistics, key)?;
        }
        for key in [
            "low_1_percent_fps",
            "low_0_1_percent_fps",
            "p99_frame_ms",
            "p999_frame_ms",
        ] {
            if statistics.get(key).is_some_and(|value| !value.is_null()) {
                number(statistics, key)?;
            }
        }
    }
    Ok(())
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object"))
}

fn member<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a Value, String> {
    object
        .get(key)
        .ok_or_else(|| format!("{key} is missing"))
}

fn allowed(object: &Map<String, Value>, allowlist: &[&str], what: &str) -> Result<(), String> {
    match object.keys().find(|key| !allowlist.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "{what} carries {key}, which is not in the shareable allowlist"
        )),
        None => Ok(()),
    }
}

fn number(object: &Map<String, Value>, key: &str) -> Result<(), String> {
    member(object, key)?
        .is_number()
        .then_some(())
        .ok_or_else(|| format!("statistics {key} is not a finite number"))
}

fn check_text(value: &Value) -> Result<(), String> {
    match value {
        Value::String(text) if !shareable_text(text, MAX_TEXT) => {
            Err("a string in the report would carry a path or nonprintable text".to_owned())
        }
        Value::Array(items) => items.iter().try_for_each(check_text),
        Value::Object(map) => map.values().try_for_each(check_text),
        _ => Ok(()),
    }
}

pub(super) fn shareable_text(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.len() <= limit
        && text.chars().all(|c| c.is_ascii_graphic() || c == ' ')
        && !text.contains(['/', '\\', '~', '@'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::benchmark::stats::test_fixture::complete_run;
    use crate::benchmark::{PresentId, RunId, cli, provenance};

    fn report(intervals_ms: &[u32]) -> Report {
        cli::report(complete_run(intervals_ms))
    }

    #[test]
    fn statistics_are_exported_only_when_measured_intervals_exist() {
        for intervals in [&[16][..], &[]] {
            let json = shareable(&report(intervals)).unwrap();

            if intervals.is_empty() {
                assert_eq!(json["statistics"], Value::Null);
            } else {
                assert_eq!(json["statistics"]["interval_count"], 1);
                assert_eq!(json["statistics"]["max_frame_ms"], 16.0);
            }
        }
    }

    #[test]
    fn a_lap_is_exported_with_its_score() {
        use crate::benchmark::{cli, stats::test_fixture::complete_run};

        let json = shareable(&cli::report(complete_run(&vec![16; 1_000]))).unwrap();
        assert_eq!(json["diagnosis"]["lap"]["average_fps"], 62.5);
        assert_eq!(json["diagnosis"]["lap"]["full_speed_percent"], 100.0);
        let bytes = serde_json::to_vec(&json).unwrap();
        validated_export(&bytes, "fixture").unwrap();
    }

    #[test]
    fn an_extra_key_is_refused_by_the_allowlist() {
        let mut value = shareable(&report(&[16])).unwrap();
        value["evidence"]["provenance"]["hostname"] = Value::String("bench-host".to_owned());
        assert!(check_allowlist(&value, false).is_err());
        value["evidence"]["provenance"]
            .as_object_mut()
            .unwrap()
            .remove("hostname");
        assert!(check_allowlist(&value, false).is_ok());
    }

    #[test]
    fn paths_and_control_characters_in_report_text_are_refused() {
        let cases = [
            ("AMD Navi 48 [Radeon RX 9070 9070 XT]", true),
            ("radv library 0123456789abcdef", true),
            ("/home/user/.cache/mesa", false),
            ("/home/USER/GAME", false),
            ("a\nsecond line", false),
        ];
        for (text, want) in cases {
            let mut report = report(&[16]);
            report.evidence.provenance.gpu = Some(text.to_owned());
            assert_eq!(shareable(&report).is_ok(), want, "case {text:?}");
        }
    }

    #[test]
    fn a_report_with_a_non_finite_statistic_is_refused() {
        let mut report = report(&[16, 20]);
        report.statistics.as_mut().unwrap().mean_fps = f64::NAN;
        assert!(shareable(&report).is_err());
    }

    #[test]
    fn the_export_reports_hud_cost_only_for_the_measured_window() {
        let json = shareable(&report(&[16, 20])).unwrap();
        assert_eq!(json["schema_version"], SCHEMA_VERSION);
        assert_eq!(json["lows_definition"], jaxe_core::bench_stats::LOWS_DEFINITION);
        assert_eq!(json["hud"]["overhead_included"], true);
        assert_eq!(json["hud"]["levels"][0]["level"], "full");
        assert_eq!(json["timing"]["hud"], serde_json::json!({
            "cpu_present_ns": { "total": 36, "p50": 12, "p99": 12 },
            "cpu_sampler_ns": { "total": 525, "p50": 0, "p99": 525 },
            "gpu_compose_ns": { "total": 51, "p50": 17, "p99": 17 },
        }));
        let mut legacy = json;
        legacy["schema_version"] = 3.into();
        for field in ["lows_definition", "hud", "timing"] {
            legacy.as_object_mut().unwrap().remove(field);
        }
        let events = legacy["evidence"]["events"].as_array_mut().unwrap();
        events.retain(|event| event["event"] != "hud_run");
        for event in events {
            if let Some(timing) = event["timing"].as_object_mut() {
                timing.remove("hud_cpu_present_ns");
                timing.remove("hud_gpu_compose_ns");
            }
        }
        assert_eq!(serde_json::from_value::<Report>(legacy).unwrap().schema_version, 3);
    }

    #[test]
    fn a_written_export_is_one_shared_file_that_validates_for_its_own_run_only() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("benchmark.json");
        std::fs::write(&destination, b"old").unwrap();
        write(&report(&[16]), &destination).unwrap();
        let bytes = std::fs::read(&destination).unwrap();
        let written: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(written["schema_version"], SCHEMA_VERSION);
        assert_eq!(written["evidence"]["clock"], "monotonic");
        assert_eq!(
            std::fs::read_dir(directory.path()).unwrap().count(),
            1,
            "the export left a temporary file behind"
        );
        assert!(validated_export(&bytes, "fixture").is_ok());
        assert!(validated_export(&bytes, "0123456789abcdef0123456789abcdef").is_err());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
            0o644,
            "an export is meant to be shared, not owner-only"
        );
    }

    #[test]
    fn the_export_stays_bound_to_the_run_and_uses_the_captured_launch_values() {
        let mut report = report(&[16]);
        let mut env = std::collections::BTreeMap::from([("MANGOHUD".into(), "0".into())]);
        let mut settings = [jaxe_core::config::Entry {
            key: "display.hdr".into(),
            value: Some(toml::Value::Boolean(false)),
            source: jaxe_core::config::Source::Default,
            title: String::new(),
            help: "",
            group: "",
            diagnostic: false,
            shape: jaxe_core::config::Shape::Switch,
        }];
        report.evidence.launch_snapshot = Some(provenance::sanitize_snapshot(
            report.evidence.run_id.clone(),
            env.clone(),
            settings.clone(),
        ));
        env.insert("MANGOHUD".into(), "1".into());
        settings[0].value = Some(toml::Value::Boolean(true));
        let later = provenance::sanitize_snapshot(RunId("later".into()), env, settings);

        let launch = &shareable(&report).unwrap()["evidence"]["launch_snapshot"];
        assert_eq!(launch["env"]["MANGOHUD"], false);
        assert_eq!(launch["settings"]["display.hdr"]["value"], false);
        report.evidence.launch_snapshot = Some(later);
        assert!(shareable(&report).is_err());
    }

    #[test]
    fn a_tampered_snapshot_cannot_export_a_secret_under_an_allowed_key() {
        let mut report = report(&[16]);
        report.evidence.launch_snapshot = Some(
            serde_json::from_value(serde_json::json!({
                "run_id": report.evidence.run_id,
                "env": {"RADV_DEBUG": ["nocache", "private-host"]},
                "dropped_env": 0,
                "settings": {},
                "dropped_settings": 0,
            }))
            .unwrap(),
        );
        assert!(shareable(&report).is_err());
    }

    #[test]
    fn the_export_keeps_segment_work_worst_frames_and_known_loss() {
        use jaxe_gpu::frame::{PresentOutcome as GpuOutcome, PresentSample};

        let mut evidence = complete_run(&[16, 200, 16, 16, 16, 16, 16, 16, 16, 16, 16]);
        let events = &mut evidence.events;
        let frame = events
            .iter_mut()
            .find(|event| {
                matches!(
                    event.kind,
                    EventKind::Present {
                        present_id: PresentId(4),
                        ..
                    }
                )
            })
            .unwrap();
        *frame = PresentSample {
            epoch: 1,
            seq: frame.seq,
            at_ns: frame.at_ns.0,
            present_id: 4,
            outcome: GpuOutcome::Accepted,
            draws: 93,
            urgent_compiles: 2,
            urgent_links: 3,
            hold_ns: 150_000_000,
            timing: jaxe_gpu::frame::PresentTiming {
                cpu_busy_ns: Some(23),
                composition_gpu_span_ns: Some(17),
                ..Default::default()
            },
        }
        .into();
        let EventKind::Flush { lost_events, .. } = &mut events.last_mut().unwrap().kind else {
            panic!("expected fixture flush");
        };
        *lost_events = 7;

        let json = shareable(&cli::report(evidence)).unwrap();
        assert_eq!(json["statistics"]["interval_count"], 11);
        assert_eq!(json["diagnosis"]["reported_lost_events"], 7);
        let segments = json["diagnosis"]["segments"].as_array().unwrap();
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0]["statistics"], Value::Null);
        assert_eq!(segments[2]["observed_work"], Value::Null);
        let measured = &segments[1];
        assert_eq!(measured["work_samples"], 12);
        assert_eq!(measured["stutter_count"], 1);
        assert_eq!(measured["timing"]["cpu_busy_ns"], serde_json::json!({
            "count": 1, "min": 23, "avg": 23.0, "max": 23,
        }));
        assert_eq!(measured["timing"]["gpu_busy_ns"], Value::Null);
        assert_eq!(measured["timing"]["composition_gpu_span_ns"]["max"], 17);
        assert_eq!(
            measured["observed_work"],
            serde_json::json!({
                "draws": 93, "urgent_compiles": 2, "urgent_links": 3, "hold_ns": 150_000_000,
            })
        );
        let worst = measured["worst_frames"].as_array().unwrap();
        assert_eq!(worst.len(), 10);
        assert_eq!(worst[0]["present_id"], 4);
        assert_eq!(worst[0]["interval_ns"], 200_000_000);
        assert_eq!(worst[0]["work"]["urgent_links"], 3);
    }
}
