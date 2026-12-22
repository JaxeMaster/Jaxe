//! The benchmark tab: the exports the checkout wrote, the export the details page reads, and the one a
//! button starts. The run itself is the checkout's own `jaxe benchmark`, on the window's profile.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jaxe_core::paths;
use serde::Deserialize;

use super::details;

/// A shareable benchmark export in the data folder, named by its run ID.
pub(super) struct Export {
    pub run_id: String,
    pub modified: SystemTime,
}

/// The folder the checkout writes its exports to: `benchmarks/` under the data home.
pub(super) fn folder() -> PathBuf {
    paths::data_home().join("benchmarks")
}

/// Whether `name` is a run ID: 32 lowercase hex digits, optionally `-<index>` for an in-game run.
fn run_id_shaped(name: &str) -> bool {
    let (session, index) = match name.split_once('-') {
        Some((session, index)) => (session, Some(index)),
        None => (name, None),
    };
    session.len() == 32
        && session
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && index.is_none_or(|index| {
            index
                .parse::<u64>()
                .is_ok_and(|value| value != 0 && value.to_string() == index)
        })
}

/// Every export in `dir`, newest first. A benchmark CLI run is its 32-digit ID; an in-game run is
/// `<session-id>-<index>`, so the file name is the run ID in both cases. Only run-ID names are
/// listed, so a session or settings snapshot dropped in the folder is never offered as an export.
pub(super) fn exports(dir: &Path) -> Vec<Export> {
    let mut exports: Vec<Export> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "json" {
                return None;
            }
            let run_id = path.file_stem()?.to_str()?;
            if !run_id_shaped(run_id) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            Some(Export {
                run_id: run_id.to_owned(),
                modified: metadata.modified().ok()?,
            })
        })
        .collect();
    exports.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.run_id.cmp(&a.run_id)));
    exports
}

/// The export file Export saves for `run_id`.
pub(super) fn export_path(dir: &Path, run_id: &str) -> PathBuf {
    dir.join(format!("{run_id}.json"))
}

/// Saves the export exactly as the checkout wrote it, so a run that does not count is still exportable.
/// The bytes are checked as a shareable export of `run_id` first, and refused onto its own file.
pub(super) fn copy_export(source: &Path, destination: &Path) -> Result<(), String> {
    let run_id = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| run_id_shaped(stem))
        .ok_or_else(|| "not a benchmark run export".to_owned())?;
    crate::benchmark::export::copy_saved(source, run_id, destination)
}

/// Runs the benchmark on `profile` and `gpu`, its events (and the title's output) on `reporter`.
pub(super) fn run(
    config: Option<&Path>,
    profile: Option<&str>,
    gpu: Option<(u32, u32)>,
    reporter: &crate::run::Reporter,
) -> Result<std::process::ExitCode, String> {
    let cli = crate::benchmark::cli::from_gui(config, profile, gpu)?;
    crate::benchmark::cli::run_with(cli, reporter).map_err(|error| error.to_string())
}

pub(super) fn when(modified: SystemTime) -> String {
    let seconds = modified.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    crate::run::clock::journal(seconds as libc::time_t)
}

#[derive(Default)]
pub(super) struct Row {
    pub id: String,
    pub when: String,
    pub preset: String,
    pub output: String,
    pub fps: Option<f64>,
    pub low: Option<f64>,
    pub delta: Option<f64>,
    pub baseline: String,
    pub problem: String,
}

#[derive(Deserialize)]
struct Header {
    evidence: Evidence,
    statistics: Option<serde_json::Value>,
    #[serde(default)]
    diagnosis: serde_json::Value,
}

#[derive(Deserialize)]
struct Evidence {
    run_id: String,
    route_hash: Option<String>,
    provenance: Display,
    launch_snapshot: Option<Snapshot>,
}

#[derive(Deserialize)]
struct Snapshot {
    menu: Option<crate::benchmark::provenance::MenuGraphics>,
    settings: std::collections::BTreeMap<String, Setting>,
}

#[derive(Deserialize)]
struct Setting {
    value: serde_json::Value,
}

impl Snapshot {
    fn graphics(self) -> Option<std::collections::BTreeMap<String, serde_json::Value>> {
        let menu = self.menu?;
        // The public snapshot records presence, never the settings XML or a local path.
        if ["dev.title_set", "dev.audio_capture"].iter().any(|key| self.settings.get(*key).is_some_and(|s| s.value == "set")) {
            return None;
        }
        let recorded = self.settings.into_iter().filter_map(|(key, setting)| Some((key, toml::Value::try_from(setting.value).ok()?)));
        let (now, differs) = crate::settings::retired::current(recorded);
        let mut settings = std::collections::BTreeMap::new();
        dotted("", now, &mut settings);
        if !settings.contains_key("display.frame_interval") || !settings.contains_key("title.console") { return None; }
        let plain = crate::settings::experiments::plain();
        let mut defaults = Vec::new();
        jaxe_core::config::Section::entries(&crate::settings::Settings::default(), "", &Default::default(), &mut defaults);
        let ran = |key: &str, value: &toml::Value| {
            value.as_str() != Some("auto") && !plain.iter().any(|(plain, was)| plain == key && was == value)
        };
        let default = |key: &str, value: &toml::Value| defaults.iter().any(|entry| entry.key == key && entry.value.as_ref() == Some(value));
        let mut graphics: std::collections::BTreeMap<_, _> = settings.into_iter()
            .filter(|(key, value)| {
                (key.starts_with("display.") || key.starts_with("graphics.")
                    || matches!(key.as_str(), "title.console" | "title.menu" | "run.warm_objects"))
                    && !default(key, value)
                    || (key.starts_with("experiments.") && ran(key, value))
            })
            .chain(differs.into_iter().map(|(key, value)| (key.to_owned(), value)))
            .filter_map(|(key, value)| Some((key, serde_json::to_value(value).ok()?)))
            .collect();
        graphics.insert("menu".into(), serde_json::to_value(menu).ok()?);
        Some(graphics)
    }
}

fn dotted(at: &str, table: toml::Table, out: &mut std::collections::BTreeMap<String, toml::Value>) {
    for (name, value) in table {
        let key = if at.is_empty() { name } else { format!("{at}.{name}") };
        match value {
            toml::Value::Table(inner) => dotted(&key, inner, out),
            value => {
                out.insert(key, value);
            }
        }
    }
}

#[derive(Deserialize, Hash, PartialEq, Eq)]
struct Display {
    gpu: Option<String>,
    title_build_id: Option<String>,
    cpu: Option<String>,
    output_extent_px: Option<[u32; 2]>,
    render_extent_px: Option<[u32; 2]>,
    upscaler: Option<String>,
    frame_generation: Option<bool>,
}

pub(super) fn history(dir: &Path) -> Vec<Row> {
    let mut previous = std::collections::HashMap::new();
    let mut rows = Vec::new();
    for export in exports(dir).into_iter().rev() {
        let path = export_path(dir, &export.run_id);
        let mut row = Row { id: export.run_id, when: when(export.modified), ..Row::default() };
        let header = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Header>(&bytes).ok());
        if let Some(header) = header.filter(|h| h.evidence.run_id == row.id) {
            let p = header.evidence.provenance;
            if let Some([w, h]) = p.output_extent_px { row.output = format!("{w} × {h}"); }
            if let Some(upscaler) = &p.upscaler { row.preset = details::upscaler(upscaler); }
            let measured = header.statistics.as_ref().map(details::measurements_from_summary)
                .or_else(|| details::read(&path).ok().map(|report| report.measurements));
            if let Some(lap) = details::lap(&header.diagnosis) {
                (row.fps, row.low) = (Some(lap.average_fps), Some(lap.low_1_percent_fps));
            } else if let Some(measured) = measured {
                row.fps = measured.mean_fps.filter(|fps| *fps > 0.0);
                row.low = measured.low_1_percent_fps;
            }
            if p.cpu.is_some() && p.title_build_id.is_some() && p.gpu.is_some() && p.output_extent_px.is_some() && p.render_extent_px.is_some()
                && p.upscaler.is_some() && p.frame_generation.is_some()
                && let (Some(route), Some(fps)) = (header.evidence.route_hash, row.fps)
                && let Some(graphics) = header.evidence.launch_snapshot.and_then(Snapshot::graphics)
                && let Some((base, when)) = previous.insert((route, p, graphics), (fps, row.when.clone()))
            {
                row.delta = Some((fps / base - 1.0) * 100.0);
                row.baseline = format!("{when}: {base:.1} FPS");
            }
        } else {
            row.problem = "Unreadable report".into();
        }
        rows.push(row);
    }
    rows.reverse();
    rows
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{copy_export, export_path, exports};

    const CLI_RUN: &str = "0123456789abcdef0123456789abcdef";
    const GAME_RUN: &str = "0123456789abcdef0123456789abcdef-2";

    /// The smallest document `copy_export` accepts: the envelope plus every derived key an
    /// `export::write` document carries, with empty evidence.
    fn export_body(run_id: &str) -> Vec<u8> {
        format!(
            concat!(
                r#"{{"schema_version":5,"#,
                r#""evidence":{{"run_id":"{run_id}","provenance":{{}},"events":[]}},"#,
                r#""diagnosis":{{"segments":[]}},"#,
                r#""hud":{{"levels":[],"overhead_included":true}},"#,
                r#""timing":{{"hud":{{}}}},"#,
                r#""lows_definition":"worst_frame_time_mean_v1"}}"#
            ),
            run_id = run_id
        )
        .into_bytes()
    }

    #[test]
    fn only_run_id_files_are_listed_as_exports() {
        let dir = tempfile::tempdir().unwrap();
        for id in [CLI_RUN, GAME_RUN] {
            std::fs::write(export_path(dir.path(), id), export_body(id)).unwrap();
        }
        for name in [
            "dev.script.benchmark_session.json",
            "notes.json",
            "0123456789ABCDEF0123456789abcdef.json",
            "0123456789abcdef0123456789abcdef-0.json",
            "0123456789abcdef0123456789abcdef-02.json",
        ] {
            let snapshot = r#"{"dev.script.benchmark_session":"/home/someone/run"}"#;
            std::fs::write(dir.path().join(name), snapshot).unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), "not an export").unwrap();
        let mut ids: Vec<String> = exports(dir.path())
            .into_iter()
            .map(|export| export.run_id)
            .collect();
        ids.sort();
        assert_eq!(ids, [CLI_RUN, GAME_RUN]);
    }

    #[test]
    fn export_saves_exactly_the_chosen_run_and_never_over_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(export_path(dir.path(), CLI_RUN), export_body(CLI_RUN)).unwrap();
        let source = export_path(dir.path(), GAME_RUN);
        std::fs::write(&source, export_body(GAME_RUN)).unwrap();
        let saved = dir.path().join("saved.json");
        copy_export(&source, &saved).unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), export_body(GAME_RUN));
        assert_eq!(
            std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777,
            0o644,
            "an exported copy is meant to be shared, not owner-only"
        );
        assert!(
            copy_export(&source, &source).is_err(),
            "saving over the export itself must not truncate it"
        );
        assert_eq!(std::fs::read(&source).unwrap(), export_body(GAME_RUN));
    }

    #[test]
    fn copy_export_refuses_a_hard_link_of_the_source_and_leaves_it_whole() {
        let dir = tempfile::tempdir().unwrap();
        let source = export_path(dir.path(), CLI_RUN);
        std::fs::write(&source, export_body(CLI_RUN)).unwrap();
        let link = dir.path().join("saved.json");
        std::fs::hard_link(&source, &link).unwrap();

        assert!(copy_export(&source, &link).is_err(), "a hard link is the export itself");
        assert_eq!(std::fs::read(&source).unwrap(), export_body(CLI_RUN));
        assert_eq!(std::fs::read(&link).unwrap(), export_body(CLI_RUN));
    }

    #[test]
    fn copy_export_refuses_documents_that_are_not_shareable_exports() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("saved.json");
        let session = dir.path().join("dev.script.benchmark_session.json");
        let snapshot = r#"{"dev.script.benchmark_session":"/home/someone/run.json"}"#;
        std::fs::write(&session, snapshot).unwrap();
        std::fs::write(&destination, "the file the user picked").unwrap();
        assert!(copy_export(&session, &destination).is_err(), "a session file is not an export");
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "the file the user picked");

        for snapshot in [
            r#"{"dev.script.benchmark_session":"/home/someone/run.json"}"#,
            r#"{"schema_version":4,"dev.script.benchmark_settings":{"game":"/home/someone"}}"#,
            r#"{"schema_version":5,"evidence":{"run_id":"other"}}"#,
        ] {
            let source = export_path(dir.path(), CLI_RUN);
            std::fs::write(&source, snapshot).unwrap();
            assert!(copy_export(&source, &destination).is_err(), "case {snapshot:?}");
            assert_eq!(
                std::fs::read_to_string(&destination).unwrap(),
                "the file the user picked",
                "case {snapshot:?}"
            );
        }

        // A recognised export still may not smuggle a private field or a local path into the copy.
        let valid: serde_json::Value = serde_json::from_slice(&export_body(CLI_RUN)).unwrap();
        type Change = fn(&mut serde_json::Value);
        let cases: [(&str, Change); 3] = [
            ("a private top-level key", |document| {
                document["dev.script.benchmark_session"] = serde_json::json!("/home/x");
            }),
            ("a private provenance key", |document| {
                document["evidence"]["provenance"]["dev.script.benchmark_session"] =
                    serde_json::json!("/home/x");
            }),
            ("a local path in an allowed provenance field", |document| {
                document["evidence"]["provenance"]["gpu"] = serde_json::json!("/home/x/gpu");
            }),
        ];
        for (case, change) in cases {
            let mut document = valid.clone();
            change(&mut document);
            let source = export_path(dir.path(), CLI_RUN);
            std::fs::write(&source, serde_json::to_vec(&document).unwrap()).unwrap();
            assert!(copy_export(&source, &destination).is_err(), "{case}");
            assert_eq!(
                std::fs::read_to_string(&destination).unwrap(),
                "the file the user picked",
                "{case}"
            );
        }
    }
}
