use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser as _;
use jaxe_core::config::Section as _;
use jaxe_gpu::console::Console;
use jaxe_gpu::settings::FrameStart;
use jaxe_runtime::flight_check;
use jaxe_game::frame_rate::Interval;
use jaxe_game::graphics_settings::{Graphics, Preset};
use jaxe_game::resolution::{Fsr4Preset, Output, Upscaler};
use serde::Serialize;

use super::{
    Event, EventKind, Evidence, FlushOutcome, MonotonicNs, Report, RunId, RunOutcome,
    SCHEMA_VERSION, Segment, export, stats,
};
use crate::run;
use crate::run::channel::Message;
use crate::run::child::{self, Exit, Ran, Stop, Supervision};
use crate::run::failure::{At, Failure};
use crate::run::precompile::{self, Passed};
use crate::run::report::{Event as Lifecycle, Phase as LifecyclePhase, Reporter, Stage as LifecycleStage};
use crate::run::session::{RouteSelection, Session, Setup, export_directory, valid_run_id};
use crate::settings::{AspectRatio, Display, Flag, FrameGeneration, Precompile, SettingsLayer};

#[derive(clap::Parser)]
pub(crate) struct Cli {
    #[command(flatten)]
    config: run::Config,
    /// Fly an authored camera route instead of the benchmark lap.
    #[arg(long, value_name = "FILE")]
    route: Option<PathBuf>,
    /// Which shaders compile before the title starts.
    #[arg(long, value_enum)]
    precompile: Option<Precompile>,
    /// Write the shareable JSON export to this path.
    #[arg(long, value_name = "FILE")]
    export: Option<PathBuf>,
    /// Keep frame generation enabled during the benchmark (diagnostic run; records both base and shown/paced FPS).
    #[arg(long)]
    allow_fg: bool,
    /// Capture real FG inputs (color, depth, motion vectors, camera) to a `.jxfg` file during the measured segment for deterministic `fg-replay`.
    #[arg(long, value_name = "FILE")]
    capture_fg: Option<PathBuf>,
    /// Number of real frames to capture when `--capture-fg` is set.
    #[arg(long, default_value_t = 120)]
    capture_fg_frames: u32,
    /// Number of measured frames to skip before `--capture-fg` starts recording.
    #[arg(long, default_value_t = 60)]
    capture_fg_skip: u32,
    /// Capture pre-upscale HDR inputs and reference output to a `.jxup` file during the measured segment for deterministic `upscaler-replay`.
    #[arg(long, value_name = "FILE")]
    capture_upscaler: Option<PathBuf>,
    /// Number of frames to capture when `--capture-upscaler` is set.
    #[arg(long, default_value_t = 60)]
    capture_upscaler_frames: u32,
    /// Number of measured frames to skip before `--capture-upscaler` starts recording.
    #[arg(long, default_value_t = 60)]
    capture_upscaler_skip: u32,
    /// Emit benchmark lifecycle and evidence events as JSON lines.
    #[arg(long, global = true)]
    json: bool,
    /// Seconds to wait for the title to load the world.
    #[arg(long, default_value_t = 600, value_parser = clap::value_parser!(u32).range(1..))]
    startup_timeout: u32,
    /// Maximum seconds for the run once the world has loaded.
    #[arg(long, default_value_t = 1500, value_parser = clap::value_parser!(u32).range(1..))]
    timeout: u32,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Check an authored camera route and its geometry offline.
    CheckRoute {
        route: PathBuf,
        /// The offline geometry evidence for this route.
        #[arg(long)]
        geometry: Option<PathBuf>,
    },
    /// Export the report for a specific completed attempt.
    Export {
        run_id: String,
        destination: PathBuf,
    },
    /// Run a deterministic matrix of upscalers, qualities, and frame generation modes.
    Matrix(super::matrix::MatrixArgs),
}

pub(crate) fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let reporter = Reporter::new(cli.json);
    run_with(cli, &reporter)
}

/// The benchmark `jaxe gui` starts: this program's own, on the profile and the graphics card the window shows.
pub(crate) fn from_gui(config: Option<&Path>, profile: Option<&str>, gpu: Option<(u32, u32)>) -> Result<Cli, String> {
    let mut args = vec!["jaxe benchmark".to_owned()];
    if let Some(config) = config {
        args.push(format!("--config={}", config.display()));
    }
    if let Some(profile) = profile {
        args.push(format!("--profile={profile}"));
    }
    if let Some(gpu) = gpu {
        args.extend(run::gpu_settings(config, profile, gpu).into_iter().map(|setting| format!("--set={setting}")));
    }
    Cli::try_parse_from(args).map_err(|error| error.to_string())
}

/// Runs a benchmark whose events go to `reporter` instead of the terminal, as the window wants them.
pub(crate) fn run_with(cli: Cli, reporter: &Reporter) -> anyhow::Result<ExitCode> {
    let result = match &cli.command {
        Some(Command::CheckRoute { route, geometry }) => {
            let report = flight_check::check_route(route, geometry.as_deref())?;
            println!("{}", serde_json::to_string(&report)?);
            return Ok(if report.passes() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        Some(Command::Export {
            run_id,
            destination,
        }) => export_run(&cli, run_id, destination),
        Some(Command::Matrix(args)) => {
            super::matrix::run(args)?;
            return Ok(ExitCode::SUCCESS);
        }
        None => launch(&cli, reporter),
    };
    Ok(result.unwrap_or_else(|failure| run::refused(reporter, &[failure])))
}

/// The settings every lap runs at, the Windows launcher's benchmark preset: Series X detail at 1080p, FSR 4 at
/// Native AA, 60 FPS. They beat the config file and the profile; `--set` beats them.
fn lap_settings() -> Flag {
    let mut layer = SettingsLayer {
        display: Display {
            output: Some(Output::Size(1920, 1080)),
            fullscreen: true,
            frame_interval: Interval::Ms(1000.0 / 60.0),
            upscaler: Upscaler::Fsr4,
            upscaler_quality: Fsr4Preset::NativeAA,
            vignette: false,
            depth_of_field: false,
            heat_haze: false,
            aspect_ratio: AspectRatio::Wide,
            frame_start: FrameStart::Off,
            ..Display::default()
        }
        .layer(),
        graphics: Graphics { preset: Preset::SeriesX, motion_blur: Some(false), ..Graphics::default() }.layer(),
        ..SettingsLayer::default()
    };
    // The computer's own: its screen and its desktop.
    layer.display.monitor = None;
    layer.display.window_system = None;
    layer.title.console = Some(Console::SeriesX);
    layer.title.mods = Some(None);
    Flag::new("jaxe benchmark", layer)
}

fn launch(cli: &Cli, reporter: &Reporter) -> Result<ExitCode, Failure> {
    let manual = cli.route.as_ref().map(jaxe_core::paths::Place::new);
    let route = manual.as_deref().map_or(RouteSelection::BuiltIn, RouteSelection::Manual);
    let mut asked = cli.config.asked(None, cli.precompile)?;
    let mut layer = SettingsLayer::default();
    if manual.is_none() {
        asked.flags.insert(0, lap_settings());
    } else {
        layer.display.depth_of_field = Some(true);
    }
    let keep_fg = cli.allow_fg || cli.capture_fg.is_some();
    layer.dev.benchmark_allow_fg = Some(keep_fg);
    if !keep_fg {
        layer.display.frame_generation = Some(FrameGeneration::Off);
    }
    if let Some(capture_path) = &cli.capture_fg {
        layer.dev.fg_capture = Some(Some(jaxe_core::paths::Place::new(capture_path)));
        layer.dev.fg_capture_frames = Some(cli.capture_fg_frames);
        layer.dev.fg_capture_skip = Some(cli.capture_fg_skip);
        layer.dev.fg_capture_on_measured = Some(true);
    }
    if let Some(capture_path) = &cli.capture_upscaler {
        layer.dev.upscaler_capture = Some(Some(jaxe_core::paths::Place::new(capture_path)));
        layer.dev.upscaler_capture_frames = Some(cli.capture_upscaler_frames);
        layer.dev.upscaler_capture_skip = Some(cli.capture_upscaler_skip);
        layer.dev.upscaler_capture_on_measured = Some(true);
    }
    layer.dev.script.benchmark_flight =
        Some(Some(manual.clone().unwrap_or_else(|| jaxe_core::paths::Place::new("benchmark-lap"))));
    asked.flags.push(Flag::new("jaxe benchmark", layer));
    let session = match Session::open(&asked, "jaxe benchmark", Setup::Benchmark(reporter)) {
        Ok(session) => session,
        Err(failures) => return Ok(run::refused(reporter, &failures)),
    };
    let steps = session.plan.steps();
    let wanted = steps.settings.run.precompile;
    let session_id = new_run_id()?.0;
    let logs = &session.plan.settings.paths.logs;
    let log_path = logs.join(format!("{session_id}.log"));
    let log = File::options()
        .write(true)
        .create_new(true)
        .open(&log_path)
        .at(log_path.display())?;
    reporter.event(Lifecycle::SessionStarted {
        session_id: session_id.clone(),
        profile: session.resolved.profile.clone(),
        log: log_path.clone(),
    });
    for note in &session.plan.notes {
        reporter.note(note.message());
    }
    let unit = format!("jaxe-shaders-{}", std::process::id());
    let passed = precompile::pass(&steps, wanted, Some(&unit), reporter, Some(&log), true);
    let host = session.arm(session_id, route, cli.export.as_deref(), reporter)?;
    let (ran, before_title) = match passed {
        Ok(Passed::Done) => {
            let mut title = run::title_spec(&session.plan, &session.resolved, &[], None);
            let _saves = manual
                .is_none()
                .then(|| run::benchmark_profile(&session.plan, &mut title.handoff))
                .transpose()?;
            host.wire(&mut title, Duration::from_secs(u64::from(cli.startup_timeout.min(cli.timeout))));
            reporter.event(Lifecycle::Phase {
                phase: LifecyclePhase::Title,
                state: LifecycleStage::Started,
                code: None,
            });
            let started = now_ns();
            let stop = || {
                // One snapshot: the phase and both clocks describe the same moment.
                let times = host.stop_times(started, now_ns());
                deadline(
                    child::stopped(),
                    times.attempt,
                    times.startup,
                    times.phase,
                    cli.startup_timeout,
                    cli.timeout,
                )
            };
            let ran = child::supervised(
                &title,
                reporter,
                Some(&log),
                Supervision {
                    heard: &|message, lost| host.heard(message, lost),
                    stop: &stop,
                },
            );
            (ran, None)
        }
        Ok(Passed::Interrupted) => (Ok(None), Some(Status::Cancelled)),
        Ok(Passed::Failed) => (Ok(None), Some(Status::PrecompileFailed)),
        Err(failure) => {
            reporter.note(failure.message());
            (Ok(None), Some(Status::PrecompileFailed))
        }
    };
    let code = host.finish(&ran, before_title).unwrap_or(1);
    if before_title.is_none() {
        reporter.event(Lifecycle::Phase {
            phase: LifecyclePhase::Title,
            state: LifecycleStage::Finished,
            code: ran
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map(|ran| ran.exit.code()),
        });
    }
    if let Err(failure) = ran {
        reporter.note(failure.message());
    }
    log.sync_all().at(log_path.display())?;
    Ok(ExitCode::from(code))
}

pub(crate) fn new_run_id() -> Result<RunId, Failure> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .at("benchmark run ID")?;
    Ok(RunId(format!("{:032x}", u128::from_be_bytes(bytes))))
}

fn record_path(logs: &Path, run_id: &str) -> Result<PathBuf, Failure> {
    if run_id.len() != 32
        || !run_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Failure::Config(
            "expected a 32-digit hexadecimal benchmark run ID".into(),
        ));
    }
    Ok(logs.join(format!("{run_id}.benchmark.json")))
}

fn export_run(cli: &Cli, run_id: &str, destination: &Path) -> Result<ExitCode, Failure> {
    if valid_run_id(run_id) {
        export::copy_saved(
            &export_directory().join(format!("{run_id}.json")),
            run_id,
            destination,
        )
        .map_err(tool_failure)?;
    } else {
        let resolved = cli.config.asked(None, None)?.resolve()?;
        export_record(&resolved.settings.paths.logs, run_id, destination)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn export_record(logs: &Path, run_id: &str, destination: &Path) -> Result<(), Failure> {
    export_path(&record_path(logs, run_id)?, run_id, destination)
}

fn export_path(path: &Path, run_id: &str, destination: &Path) -> Result<(), Failure> {
    let file = File::open(path).at(path.display())?;
    let report: Report = serde_json::from_reader(file).map_err(tool_failure)?;
    if report.evidence.run_id.0 != run_id {
        return Err(Failure::Tool(
            "benchmark report does not match the requested run ID".into(),
        ));
    }
    export::write(&report, destination).map_err(tool_failure)
}

fn deadline(
    cancelled: bool,
    attempt_elapsed: Duration,
    startup_elapsed: Duration,
    phase: Option<Segment>,
    startup: u32,
    limit: u32,
) -> Option<Stop> {
    if cancelled {
        return Some(Stop::Cancelled);
    }
    if phase.is_none() && startup_elapsed >= Duration::from_secs(u64::from(startup.min(limit))) {
        return Some(Stop::StartupTimeout);
    }
    if attempt_elapsed >= Duration::from_secs(u64::from(limit)) {
        return Some(if phase == Some(Segment::Warmup) {
            Stop::WarmupTimeout
        } else {
            Stop::Timeout
        });
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Completed,
    Cancelled,
    TimedOut,
    NoGameplay,
    WarmupTimeout,
    WarmupIncomplete,
    TitleFailed,
    PrecompileFailed,
    DeviceLost,
    FlightInterrupted,
    NoPresentProgress,
    IncompleteEvidence,
    ExportFailed,
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

pub(crate) fn collect(
    evidence: &mut Evidence,
    ran: Option<Ran>,
    cancelled: bool,
    at_ns: u64,
) -> Status {
    let (exit, stop, messages, transport_errors) = ran.map_or((None, None, Vec::new(), 0), |ran| {
        (Some(ran.exit), ran.stop, ran.said, ran.transport_errors)
    });
    let mut device_lost = false;
    let mut loaded_title = None;
    let mut flight = None;
    let mut flush = None;
    let mut phase = None;
    let mut startup_timed_out = false;
    let mut malformed = transport_errors != 0;
    for message in messages {
        match message {
            Message::BenchmarkRoute { hash } => {
                malformed |= evidence.route_hash.replace(hash).is_some()
            }
            Message::BenchmarkTitle { build_id } => {
                malformed |= loaded_title.replace(build_id).is_some()
            }
            Message::BenchmarkEvent { event } => {
                match event.kind {
                    EventKind::SegmentStarted { segment } => phase = Some(segment),
                    EventKind::RunEnded { outcome } => {
                        malformed |= flight.replace(outcome).is_some()
                    }
                    _ => {}
                }
                malformed |= flush.is_some();
                evidence.events.push(event);
            }
            Message::BenchmarkFlush {
                seq,
                at_ns,
                lost_events,
                no_present_progress,
            } => {
                malformed |= flush
                    .replace((seq, at_ns, lost_events, no_present_progress))
                    .is_some();
            }
            Message::DeviceLost { .. } => device_lost = true,
            Message::BenchmarkStartupTimedOut => startup_timed_out = true,
            Message::BenchmarkMenu { graphics } => {
                if let Some(snapshot) = evidence.launch_snapshot.as_mut() {
                    malformed |= snapshot.menu.replace(graphics).is_some();
                }
            }
            Message::BenchmarkDisplay {
                output,
                render,
                upscaler,
                frame_generation,
            } => evidence.provenance.record_display(output, render, upscaler, frame_generation),
            Message::BenchmarkFrameGeneration { active } => {
                evidence.provenance.frame_generation = Some(active);
            }
            _ => {}
        }
    }
    evidence.provenance.title_build_id = loaded_title;
    evidence.events.sort_by_key(|event| event.seq);
    let (status, forced) = match (stop, exit, phase, flight, flush) {
        _ if device_lost => (Status::DeviceLost, Some(RunOutcome::DeviceLost)),
        _ if cancelled || stop == Some(Stop::Cancelled) => {
            (Status::Cancelled, Some(RunOutcome::Interrupted))
        }
        (Some(Stop::StartupTimeout), ..) => (Status::NoGameplay, Some(RunOutcome::Interrupted)),
        _ if startup_timed_out => (Status::NoGameplay, Some(RunOutcome::Interrupted)),
        (Some(Stop::WarmupTimeout), ..) => (Status::WarmupTimeout, Some(RunOutcome::Interrupted)),
        (Some(Stop::Timeout), ..) => (Status::TimedOut, Some(RunOutcome::Interrupted)),
        (_, Some(Exit::Signal(_) | Exit::Code(1..)), ..) | (_, None, ..) => {
            (Status::TitleFailed, Some(RunOutcome::TitleFailed))
        }
        (_, _, _, Some(RunOutcome::Interrupted), _) => (Status::FlightInterrupted, None),
        (_, _, _, Some(RunOutcome::Completed), Some((_, _, _, true))) => {
            (Status::NoPresentProgress, None)
        }
        (_, _, None, _, _) => (Status::NoGameplay, None),
        (_, _, Some(Segment::Warmup), _, _) => (Status::WarmupIncomplete, None),
        (_, _, _, Some(RunOutcome::Completed), Some(_)) if !malformed => (Status::Completed, None),
        _ => (Status::IncompleteEvidence, None),
    };
    if let Some(outcome) = forced
        && !force_end(&mut evidence.events, at_ns, outcome)
    {
        malformed |= flush.is_some();
    }
    if let Some((seq, at_ns, lost_events, no_progress)) = flush {
        let conflicting_progress = no_progress
            && stats::measured_window(evidence)
                .is_some_and(|window| !stats::intervals(evidence, window).is_empty());
        let outcome = if malformed || conflicting_progress || flight.is_none() || stop.is_some() {
            FlushOutcome::Incomplete
        } else {
            FlushOutcome::Complete
        };
        evidence.events.push(Event {
            seq,
            at_ns,
            kind: EventKind::Flush {
                outcome,
                lost_events: lost_events
                    .max(transport_errors)
                    .max(sequence_gaps(&evidence.events, seq)),
            },
        });
    } else {
        incomplete_flush(&mut evidence.events, at_ns, transport_errors);
    }
    status
}

fn sequence_gaps(events: &[Event], terminal_seq: u64) -> u64 {
    let mut previous: u64 = 0;
    let mut missing = 0;
    for seq in events
        .iter()
        .map(|event| event.seq)
        .chain(std::iter::once(terminal_seq))
    {
        missing += seq.saturating_sub(previous.saturating_add(1));
        previous = previous.max(seq);
    }
    missing
}

pub(crate) fn incomplete_flush(events: &mut Vec<Event>, at_ns: u64, transport_errors: u64) {
    let seq = next_after(events);
    let lost_events = transport_errors.max(sequence_gaps(events, seq));
    events.push(Event {
        seq,
        at_ns: MonotonicNs(at_ns),
        kind: EventKind::Flush {
            outcome: FlushOutcome::Incomplete,
            lost_events,
        },
    });
}

fn next_after(events: &[Event]) -> u64 {
    events.last().map_or(1, |event| event.seq.saturating_add(1))
}

pub(crate) fn force_end(events: &mut Vec<Event>, at_ns: u64, outcome: RunOutcome) -> bool {
    if let Some(end) = events
        .iter_mut()
        .rfind(|event| matches!(event.kind, EventKind::RunEnded { .. }))
    {
        end.kind = EventKind::RunEnded { outcome };
        return true;
    }
    let seq = next_after(events);
    events.push(Event {
        seq,
        at_ns: MonotonicNs(at_ns),
        kind: EventKind::RunEnded { outcome },
    });
    false
}

pub(crate) fn exit_code(status: Status) -> u8 {
    match status {
        Status::Completed => 0,
        Status::Cancelled => 130,
        Status::TimedOut | Status::WarmupTimeout => 124,
        _ => 1,
    }
}

pub(crate) fn report(evidence: Evidence) -> Report {
    Report {
        schema_version: SCHEMA_VERSION,
        statistics: stats::measured(&evidence),
        evidence,
    }
}

pub(crate) fn tool_failure(error: impl std::fmt::Display) -> Failure {
    Failure::Tool(error.to_string())
}

pub(crate) fn now_ns() -> u64 {
    jaxe_linux::clock::monotonic().as_nanos() as u64
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::benchmark::provenance;
    use crate::benchmark::stats::test_fixture::complete_run;
    use crate::run::session::take_run_lock;
    use crate::run::spec::Spec;

    const BUILD: &str = "pe-00000001-00000002-fixture";

    #[test]
    fn the_gui_benchmarks_its_own_config_file_and_a_profile_with_a_leading_hyphen() {
        let file = std::path::Path::new("/bundle/-mods/jaxe.toml");
        let cli = from_gui(Some(file), Some("-fixture"), Some((0x1002, 0x7550))).unwrap();
        let asked = cli.config.asked(None, None).unwrap();

        assert_eq!(asked.profile.as_deref(), Some("-fixture"));
        assert_eq!(asked.file.as_deref(), Some(file));
        let cards: Vec<_> = asked.flags.iter().filter_map(|flag| flag.layer.driver.gpu.flatten()).collect();
        assert_eq!(cards, [jaxe_gpu::settings::Card { vendor: 0x1002, device: 0x7550 }]);
    }

    #[test]
    fn a_lap_runs_at_the_windows_preset_whatever_the_player_set_and_a_set_flag_still_wins() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        fs::write(
            &file,
            "game = '/games/title'\n[display]\nmonitor = 'DP-3'\nvsync = true\nrender_scale = 0.5\nframe_generation = 'fsr'\n\
             lens_flare = 0.5\nstarbursts = 0.5\nlens_ghosts = 0.5\nexposure = 1.0\n\
             [graphics]\npreset = 'ps5_pro'\nlod_scale = 1.35\n\
             [profile.mine.display]\nframe_start = 'anti_lag'\nupscaler = 'title'\noutput = '3840x2160'\nray_tracing = 'off'\n\
             [profile.mine.title]\nconsole = 'series-s'\n",
        )
        .unwrap();
        let settings = |sets: &[&str]| {
            let mut flags = vec![lap_settings()];
            flags.extend(sets.iter().map(|set| Flag::set(set).unwrap()));
            crate::settings::resolve(Some(&file), Some("mine"), &flags).unwrap().settings
        };

        let lap = settings(&[]);
        let display = Display {
            monitor: lap.display.monitor.clone(),
            frame_start: FrameStart::Off,
            output: Some(Output::Size(1920, 1080)),
            fullscreen: true,
            frame_interval: Interval::Ms(1000.0 / 60.0),
            upscaler: Upscaler::Fsr4,
            upscaler_quality: Fsr4Preset::NativeAA,
            vignette: false,
            depth_of_field: false,
            heat_haze: false,
            aspect_ratio: AspectRatio::Wide,
            ..Display::default()
        };
        assert_eq!(lap.display, display);
        assert!(lap.display.monitor.is_some(), "the player's screen is kept");
        assert_eq!(lap.graphics, Graphics { motion_blur: Some(false), ..Graphics::default() });
        assert_eq!(lap.title.console, Console::SeriesX);
        assert!(lap.title.mods.is_none());

        let other = settings(&["display.output=2560x1440", "display.upscaler=title"]);
        assert_eq!(other.display.output, Some(Output::Size(2560, 1440)));
        assert_eq!(other.display.upscaler, Upscaler::Title);
        assert_eq!(other.display.frame_interval, Interval::Ms(1000.0 / 60.0));
    }

    #[test]
    fn a_fresh_host_clock_still_times_the_first_startup_window() {
        // Until the title says the run started, the startup window counts from the launch, so a title that hangs
        // at boot is killed.
        let times = crate::run::session::HostClock::default().stop_times(0, 181_000_000_000);
        assert_eq!(times.phase, None);
        assert_eq!(
            deadline(false, times.attempt, times.startup, times.phase, 180, 900),
            Some(Stop::StartupTimeout)
        );
    }

    #[test]
    fn startup_and_the_run_have_their_own_limits() {
        let cases = [
            (
                "inside the startup window",
                Duration::from_secs(5),
                Duration::from_secs(5),
                None,
                180,
                600,
                None,
            ),
            (
                "past the startup window",
                Duration::from_secs(5),
                Duration::from_secs(181),
                None,
                180,
                600,
                Some(Stop::StartupTimeout),
            ),
            (
                "measuring past the overall limit",
                Duration::from_secs(700),
                Duration::from_secs(5),
                Some(Segment::Measured),
                180,
                600,
                Some(Stop::Timeout),
            ),
        ];
        for (case, elapsed, startup_elapsed, phase, startup, limit, expected) in cases {
            assert_eq!(
                deadline(false, elapsed, startup_elapsed, phase, startup, limit),
                expected,
                "{case}"
            );
        }
    }

    fn fake_child(messages: &[Message], action: &str, watch: Supervision<'_>) -> Ran {
        let _serial = crate::run::TEST_SERIAL
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("fake-title");
        let mut script = String::from("#!/bin/sh\n");
        for message in messages {
            let line = serde_json::to_string(message)
                .unwrap()
                .replace('\'', "'\\''");
            script.push_str(&format!("printf '%s\\n' '{line}' >\"/proc/self/fd/$5\"\n"));
        }
        script.push_str(action);
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let spec = Spec {
            unit: None,
            exe: executable,
            command: "title",
            env: Default::default(),
            handoff: (),
            channel: true,
            inherit: vec![],
            tail: vec![],
        };
        child::supervised(&spec, &Reporter::new(false), None, watch)
            .unwrap()
            .unwrap()
    }

    fn simulated_flight(evidence: &mut Evidence, no_present_progress: bool) -> Vec<Message> {
        let mut messages = vec![
            Message::BenchmarkRoute {
                hash: evidence.route_hash.take().unwrap(),
            },
            Message::BenchmarkTitle {
                build_id: BUILD.into(),
            },
        ];
        for event in std::mem::take(&mut evidence.events) {
            messages.push(match event.kind {
                EventKind::Flush { lost_events, .. } => Message::BenchmarkFlush {
                    seq: event.seq,
                    at_ns: event.at_ns,
                    lost_events,
                    no_present_progress,
                },
                _ => Message::BenchmarkEvent { event },
            });
        }
        messages
    }

    #[test]
    fn the_display_the_title_reported_replaces_the_requested_extents_in_its_evidence() {
        let cases = [
            ("fsr4 applied", "fsr4:quality", true),
            ("the game's own upscaler", "title", false),
        ];
        for (case, want, boot_fg) in cases {
            let mut evidence = complete_run(&[16]);
            evidence.provenance.output_extent_px = Some([1920, 1080]);
            evidence.provenance.render_extent_px = Some([1280, 720]);
            evidence.provenance.upscaler = Some("ultra_quality".into());
            evidence.provenance.frame_generation = Some(true);
            let mut messages = simulated_flight(&mut evidence, false);
            messages.push(Message::BenchmarkDisplay {
                output: [2560, 1440],
                render: [1706, 960],
                upscaler: want.to_owned(),
                frame_generation: boot_fg,
            });
            if boot_fg {
                messages.push(Message::BenchmarkFrameGeneration { active: false });
            }

            let status = collect(
                &mut evidence,
                Some(Ran {
                    exit: Exit::Code(0),
                    said: messages,
                    stop: None,
                    transport_errors: 0,
                }),
                false,
                5_000_000_000,
            );

            assert_eq!(status, Status::Completed, "case {case}");
            assert_eq!(
                evidence.provenance.output_extent_px,
                Some([2560, 1440]),
                "case {case}"
            );
            assert_eq!(
                evidence.provenance.render_extent_px,
                Some([1706, 960]),
                "case {case}"
            );
            assert_eq!(evidence.provenance.upscaler.as_deref(), Some(want), "case {case}");
            assert_eq!(
                evidence.provenance.frame_generation,
                Some(false),
                "case {case}"
            );
        }
    }

    #[test]
    fn benchmark_child_outcomes_and_evidence_survive_supervision() {
        let cases = [
            ("success", Status::Completed),
            ("cancel", Status::Cancelled),
            ("timeout", Status::TimedOut),
            ("warmup", Status::WarmupTimeout),
            ("warmup_exit", Status::WarmupIncomplete),
            ("crash", Status::TitleFailed),
            ("no_gameplay", Status::NoGameplay),
            ("no_new_presents", Status::NoPresentProgress),
            ("missing_flush", Status::IncompleteEvidence),
        ];
        for (case, expected) in cases {
            let mut evidence = complete_run(if case == "no_new_presents" {
                &[]
            } else {
                &[16]
            });
            let mut messages = simulated_flight(&mut evidence, case == "no_new_presents");
            let action = match case {
                "cancel" | "timeout" => {
                    let before_present = messages
                        .iter()
                        .position(|message| {
                            matches!(
                                message,
                                Message::BenchmarkEvent {
                                    event: Event {
                                        kind: EventKind::SegmentStarted {
                                            segment: Segment::Measured
                                        },
                                        ..
                                    }
                                }
                            )
                        })
                        .unwrap();
                    messages.truncate(before_present + 1);
                    "exec /bin/sleep 30\n"
                }
                "warmup" | "warmup_exit" => {
                    messages.truncate(3);
                    if case == "warmup" {
                        "exec /bin/sleep 30\n"
                    } else {
                        "exit 0\n"
                    }
                }
                "no_gameplay" => {
                    messages.clear();
                    "exit 0\n"
                }
                "crash" => "kill -KILL $$\n",
                "missing_flush" => {
                    messages.pop();
                    "exit 0\n"
                }
                _ => "exit 0\n",
            };
            let phase = Mutex::new(None);
            let heard = |message: &Message, _: u64| {
                if let Message::BenchmarkEvent {
                    event:
                        Event {
                            kind: EventKind::SegmentStarted { segment },
                            ..
                        },
                } = message
                {
                    *phase.lock().unwrap() = Some(*segment);
                }
            };
            let stop = || {
                let phase = *phase.lock().unwrap();
                let elapsed = if phase.is_some() && matches!(case, "timeout" | "warmup") {
                    Duration::from_secs(60)
                } else {
                    Duration::ZERO
                };
                deadline(
                    case == "cancel" && phase == Some(Segment::Measured),
                    elapsed,
                    elapsed,
                    phase,
                    10,
                    60,
                )
            };
            let ran = fake_child(
                &messages,
                action,
                Supervision {
                    heard: &heard,
                    stop: &stop,
                },
            );
            let status = collect(&mut evidence, Some(ran), false, 5_000_000_000);
            let report = report(evidence);
            assert_eq!(status, expected, "{case}");
            let has_intervals = matches!(
                case,
                "success" | "crash" | "missing_flush"
            );
            assert_eq!(report.statistics.is_some(), has_intervals, "{case}");
            assert!(
                matches!(
                    report.evidence.events.last().map(|event| &event.kind),
                    Some(EventKind::Flush { .. })
                ),
                "{case}"
            );
        }
    }

    #[test]
    fn a_stopped_run_records_whether_the_terminal_flush_completed() {
        let cases = [
            ("the game failed after a complete flush", true, FlushOutcome::Complete),
            ("the game stopped before the terminal flush", false, FlushOutcome::Incomplete),
        ];
        for (case, flushed, expected) in cases {
            let mut evidence = complete_run(&[16]);
            let mut messages = simulated_flight(&mut evidence, false);
            if !flushed {
                messages.retain(|message| !matches!(message, Message::BenchmarkFlush { .. }));
            }
            let status = collect(
                &mut evidence,
                Some(Ran {
                    exit: Exit::Code(1),
                    said: messages,
                    stop: None,
                    transport_errors: 0,
                }),
                false,
                5_000_000_000,
            );
            let flush = evidence.events.last().map(|event| &event.kind);

            assert_eq!(status, Status::TitleFailed, "{case}");
            assert!(
                matches!(flush, Some(EventKind::Flush { outcome, .. }) if *outcome == expected),
                "{case}: {flush:?}"
            );
        }
    }

    #[test]
    fn benchmark_export_uses_only_the_requested_record() {
        let directory = tempfile::tempdir().unwrap();
        let logs = directory.path();
        let first = new_run_id().unwrap();
        let second = new_run_id().unwrap();
        for id in [&first, &second] {
            let mut evidence = complete_run(&[16]);
            evidence.run_id = id.clone();
            evidence.launch_snapshot = Some(provenance::sanitize_snapshot(id.clone(), [], []));
            let report = report(evidence);
            export::write(&report, &record_path(logs, &id.0).unwrap()).unwrap();
        }
        let destination = logs.join("shared.json");
        export_record(logs, &first.0, &destination).unwrap();
        let shared: Report = serde_json::from_reader(File::open(&destination).unwrap()).unwrap();
        assert_eq!(shared.evidence.run_id, first);
        assert!(export_record(logs, "../last", &destination).is_err());
        fs::copy(
            record_path(logs, &second.0).unwrap(),
            record_path(logs, &first.0).unwrap(),
        )
        .unwrap();
        assert!(export_record(logs, &first.0, &destination).is_err());
        assert_eq!(
            serde_json::from_reader::<_, Report>(File::open(destination).unwrap())
                .unwrap()
                .evidence
                .run_id,
            first
        );
    }

    #[test]
    fn benchmark_holds_the_shared_run_lock_until_after_the_child_drains() {
        let state = tempfile::tempdir().unwrap();
        let lock = take_run_lock(state.path(), "jaxe benchmark", None).unwrap();
        let refused = AtomicBool::new(false);
        let heard = |message: &Message, _: u64| {
            if !matches!(message, Message::Started) {
                return;
            }
            refused.store(
                matches!(
                    take_run_lock(state.path(), "jaxe run", None),
                    Err(Failure::Locked(_))
                ),
                Ordering::Release,
            );
        };
        let stop = || refused.load(Ordering::Acquire).then_some(Stop::Cancelled);
        let ran = fake_child(
            &[],
            r#"sigblk=$(awk '$1 == "SigBlk:" { print $2 }' /proc/self/status)
printf '{"message":"failed","why":"SigBlk=%s"}\n' "$sigblk" >"/proc/self/fd/$5"
trap 'printf "%s\n" "{\"message\":\"checkpoint\"}" >"/proc/self/fd/$5"; exit 0' TERM
printf '%s\n' '{"message":"started"}' >"/proc/self/fd/$5"
/bin/sleep 30 &
wait
"#,
            Supervision {
                heard: &heard,
                stop: &stop,
            },
        );
        assert_eq!(ran.stop, Some(Stop::Cancelled));
        assert!(ran.said.contains(&Message::Checkpoint), "{:?}", ran.said);
        drop(lock);
        assert!(take_run_lock(state.path(), "jaxe benchmark", None).is_ok());
    }

}
