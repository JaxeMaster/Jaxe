use std::fs;
use std::io::Write;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use jaxe_core::bench_stats::ShaderObjectCache;
use jaxe_core::paths::{self, Place};
use serde::{Deserialize, Serialize};

use crate::benchmark::{
    Clock, EventKind, Evidence, RouteHash, RunId, RunOutcome, Segment, Statistics, cli, export,
    provenance, stats,
};

use super::TitleHandoff;
use super::channel::Message;
use super::child::{self, Exit, Ran, Stop};
use super::clock;
use super::failure::{At, Failure};
use super::lock::{self, Holder, Lock};
use super::plan::{Note, Plan};
use super::report::{Event, Phase, Reporter, Stage};
use super::spec::{self, Spec};
use crate::settings::{self, Flag, Resolved};

pub struct Asked {
    pub file: Option<PathBuf>,
    pub profile: Option<String>,
    pub flags: Vec<Flag>,
}

impl Asked {
    pub fn resolve(&self) -> Result<Resolved, Failure> {
        settings::resolve(self.file.as_deref(), self.profile.as_deref(), &self.flags)
    }
}

pub enum Setup<'a> {
    Skip,
    Gameplay(&'a Reporter),
    Benchmark(&'a Reporter),
}

pub struct Session {
    pub resolved: Resolved,
    pub plan: Plan,
    _lock: Lock,
    _watch: child::Watch,
}

impl Session {
    pub fn open(asked: &Asked, command: &str, setup: Setup<'_>) -> Result<Self, Vec<Failure>> {
        let mut resolved = asked.resolve().map_err(|failure| vec![failure])?;
        let mut plan = Plan::new(&resolved)?;
        let lock = take_run_lock(
            &jaxe_core::paths::state_home(),
            command,
            resolved.profile.as_deref(),
        )
        .map_err(|failure| vec![failure])?;
        // Under the lock, so no running title's menu writes config.toml at the same time. An ini that cannot be
        // read stops the run, as a later menu save would replace it unread; a config.toml or saves folder that
        // cannot be written only leaves the move to the next run.
        if let Some(planned) = crate::jaxe_menu::config::ini_move(&resolved).map_err(|failure| vec![failure])? {
            let ini = planned.ini.clone();
            let note = match crate::jaxe_menu::config::apply_ini_move(&resolved.file, planned) {
                Ok(made) => made.note(),
                // The failure may come after config.toml got some keys; the ini keeps them all either way.
                Err(failure) => format!(
                    "{}: moving its display settings into config.toml did not finish ({}); this run uses config.toml as it is, the ini keeps them, and the next run tries again",
                    ini.display(),
                    failure.message()
                ),
            };
            resolved = asked.resolve().map_err(|failure| vec![failure])?;
            plan = Plan::new(&resolved)?;
            plan.notes.push(Note::Settings(note));
        }
        let watch = child::watch();
        if let Setup::Gameplay(reporter) | Setup::Benchmark(reporter) = setup {
            use crate::setup::{Step, install};

            let mut pending: Vec<_> = plan.notes.iter().filter_map(|note| match note {
                Note::Graphics(step, _) => Some(*step),
                _ => None,
            }).collect();
            let optional = matches!(setup, Setup::Gameplay(_)) && pending.contains(&Step::RayRegeneration);
            if optional {
                pending.retain(|step| *step != Step::RayRegeneration);
            }
            if !pending.is_empty() {
                install(&resolved, &pending, command, reporter).map_err(|failure| vec![failure])?;
            }
            if optional && let Err(failure) = install(&resolved, &[Step::RayRegeneration], command, reporter) {
                if child::stopped() || matches!(failure, Failure::Config(_) | Failure::Locked(_)) {
                    return Err(vec![failure]);
                }
                tracing::warn!(reason = failure.message(), "AMD Ray Regeneration setup failed");
                reporter.note("AMD Ray Regeneration is unavailable, so the game will use its original reflection filter.");
                plan.settings.display.ray_regeneration = false;
            }
            plan.notes.retain(|note| !matches!(note, Note::Graphics(..)));
        }
        let paths = &plan.settings.paths;
        for dir in [
            paths.saves.to_path_buf(),
            paths.cache.to_path_buf(),
            paths.logs.to_path_buf(),
            plan.driver.cache(&plan.settings),
        ] {
            std::fs::create_dir_all(&dir)
                .at(dir.display())
                .map_err(|failure| vec![failure])?;
        }
        Ok(Self {
            resolved,
            plan,
            _lock: lock,
            _watch: watch,
        })
    }
}

pub(crate) fn take_run_lock(
    state: &Path,
    command: &str,
    profile: Option<&str>,
) -> Result<Lock, Failure> {
    let holder = Holder {
        pid: std::process::id(),
        command: command.to_owned(),
        profile: profile.map(str::to_owned),
        started: clock::iso(clock::now()),
    };
    lock::acquire(&state.join("run.lock"), &holder, "run")
}

#[derive(Serialize, Deserialize)]
pub(crate) struct TitleBenchmark {
    pub boot_limit: Duration,
    pub origin_ns: u64,
    pub ack_fd: RawFd,
}

fn hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn valid_run_id(run_id: &str) -> bool {
    let Some((session_id, index)) = run_id.split_once('-') else {
        return false;
    };
    hex(session_id, 32)
        && index
            .parse::<u64>()
            .is_ok_and(|value| value != 0 && value.to_string() == index)
}

pub(crate) fn export_directory() -> PathBuf {
    paths::data_home().join("benchmarks")
}

#[derive(Clone, Copy)]
pub(crate) enum RouteSelection<'a> {
    BuiltIn,
    Manual(&'a Path),
}

#[derive(Serialize)]
struct SessionFile {
    session_id: String,
    route_path: PathBuf,
    system: crate::benchmark::Provenance,
    settings: provenance::LaunchSnapshot,
    runs: Vec<SessionRun>,
}

#[derive(Serialize)]
struct SessionRun {
    run_id: String,
    state: SaveState,
    path: Option<PathBuf>,
    summary: Option<Statistics>,
    shader_object_cache: Option<ShaderObjectCache>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum SaveState {
    Saving,
    Saved,
    Failed,
}

struct HostState {
    file: SessionFile,
    /// What the run in progress sent.
    attempt: Option<Vec<Message>>,
    title: Option<String>,
    gpu: Option<String>,
    display: Option<DisplayReport>,
    /// Whether frame generation was running, reported after the swapchain decided.
    frame_generation: Option<bool>,
    startup_cache: Option<ShaderObjectCache>,
    device_lost: bool,
    protocol_errors: u64,
    transport_baseline: u64,
    exit_code: Option<u8>,
}

/// The display values the title reported applying, which decide this run's provenance.
#[derive(Clone, PartialEq, Eq)]
struct DisplayReport {
    output: [u32; 2],
    render: [u32; 2],
    upscaler: String,
    frame_generation: bool,
}

impl HostState {
    fn push(&mut self, message: &Message) {
        self.attempt
            .as_mut()
            .expect("active benchmark attempt")
            .push(message.clone());
    }
}

type EvidenceFactory<'a> = dyn Fn(RunId) -> Evidence + Send + Sync + 'a;

struct BenchmarkLink {
    path: PathBuf,
    origin_ns: u64,
    ack: UnixStream,
    child_ack: UnixStream,
}

impl BenchmarkLink {
    fn open(path: PathBuf) -> Result<Self, Failure> {
        let (ack, child_ack) = UnixStream::pair().at("benchmark acknowledgement socket")?;
        Ok(Self {
            path,
            origin_ns: cli::now_ns(),
            ack,
            child_ack,
        })
    }

    fn wire(&self, title: &mut Spec<TitleHandoff>, boot_limit: Duration) {
        let ack_fd = self.child_ack.as_raw_fd();
        title.inherit.push(ack_fd);
        title.handoff.benchmark = Some(TitleBenchmark {
            boot_limit,
            origin_ns: self.origin_ns,
            ack_fd,
        });
        title.handoff.settings.dev.script.benchmark_session = Some(Place::new(&self.path));
    }

    fn reply(&self, key: &str, reply: &str) -> std::io::Result<()> {
        writeln!(&self.ack, "{key} {reply}")
    }
}

pub(crate) struct BenchmarkHost<'a> {
    link: BenchmarkLink,
    directory: PathBuf,
    destination: Option<&'a Path>,
    reporter: &'a Reporter,
    evidence: Box<EvidenceFactory<'a>>,
    clock: Mutex<HostClock>,
    state: Mutex<HostState>,
}

/// The phase and the run's start, read together.
#[derive(Default)]
pub(crate) struct HostClock {
    phase: Option<Segment>,
    /// When the title said the run started.
    started: Option<u64>,
}

/// What the stop poll reads from one `HostClock` snapshot.
pub(crate) struct StopTimes {
    pub(crate) phase: Option<Segment>,
    pub(crate) startup: Duration,
    pub(crate) attempt: Duration,
}

impl HostClock {
    /// The time since the title's own start, and since the run's once it has begun.
    pub(crate) fn stop_times(&self, origin_ns: u64, now_ns: u64) -> StopTimes {
        let since = |at: u64| Duration::from_nanos(now_ns.saturating_sub(at));
        StopTimes {
            phase: self.phase,
            startup: since(origin_ns),
            attempt: since(self.started.unwrap_or(origin_ns)),
        }
    }
}

impl Session {
    fn benchmark_path(&self) -> PathBuf {
        self.plan
            .settings
            .dev
            .script
            .benchmark_session
            .as_deref()
            .map_or_else(
                || paths::state_home().join("benchmark-session.json"),
                Path::to_owned,
            )
    }

    pub(crate) fn arm<'a>(
        &'a self,
        session_id: String,
        route: RouteSelection<'_>,
        destination: Option<&'a Path>,
        reporter: &'a Reporter,
    ) -> Result<BenchmarkHost<'a>, Failure> {
        let link = BenchmarkLink::open(self.benchmark_path())?;
        crate::policy::ensure_outside_repo(&link.path).map_err(cli::tool_failure)?;
        let system = provenance::collect(&self.resolved);
        let env = self.plan.title_env();
        let authored = matches!(route, RouteSelection::Manual(_));
        let snapshot = move |id| {
            let snapshot = provenance::snapshot(id, &self.resolved, &self.plan.decided, &env, spec::driver_variable);
            if authored { snapshot.of_an_authored_flight() } else { snapshot }
        };
        let evidence = move |run_id: RunId| Evidence {
            launch_snapshot: Some(snapshot(run_id.clone())),
            run_id,
            route_hash: None,
            clock: Clock::Monotonic,
            provenance: system.clone(),
            events: Vec::new(),
        };
        BenchmarkHost::open(
            session_id,
            link,
            export_directory(),
            route,
            destination,
            reporter,
            Box::new(evidence),
        )
    }
}

impl<'a> BenchmarkHost<'a> {
    fn open(
        session_id: String,
        link: BenchmarkLink,
        directory: PathBuf,
        route: RouteSelection<'_>,
        destination: Option<&'a Path>,
        reporter: &'a Reporter,
        evidence: Box<EvidenceFactory<'a>>,
    ) -> Result<Self, Failure> {
        let seed = evidence(RunId(session_id.clone()));
        let route_path = match route {
            RouteSelection::BuiltIn => PathBuf::new(),
            RouteSelection::Manual(path) => path.to_owned(),
        };
        let file = SessionFile {
            session_id,
            route_path,
            system: seed.provenance,
            settings: seed.launch_snapshot.expect("benchmark launch snapshot"),
            runs: Vec::new(),
        };
        write_atomic_json(&link.path, &file)?;
        Ok(Self {
            link,
            directory,
            destination,
            reporter,
            evidence,
            clock: Mutex::default(),
            state: Mutex::new(HostState {
                file,
                attempt: None,
                title: None,
                gpu: None,
                display: None,
                frame_generation: None,
                startup_cache: None,
                device_lost: false,
                protocol_errors: 0,
                transport_baseline: 0,
                exit_code: None,
            }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, HostState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn wire(&self, title: &mut Spec<TitleHandoff>, boot_limit: Duration) {
        self.link.wire(title, boot_limit);
    }

    #[cfg(test)]
    fn id(&self) -> String {
        self.state().file.session_id.clone()
    }

    fn clock(&self) -> std::sync::MutexGuard<'_, HostClock> {
        self.clock.lock().unwrap_or_else(|error| error.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn phase(&self) -> Option<Segment> {
        self.clock().phase
    }

    pub(crate) fn stop_times(&self, origin_ns: u64, now_ns: u64) -> StopTimes {
        self.clock().stop_times(origin_ns, now_ns)
    }

    pub(crate) fn heard(&self, message: &Message, transport_errors: u64) {
        let mut state = self.state();
        let (run_id, payload) = match message {
            Message::BenchmarkTitle { build_id } => {
                if state.title.replace(build_id.clone()).is_some() {
                    state.protocol_errors += 1;
                }
                return;
            }
            Message::BenchmarkGpu { vendor, device, name } => {
                let report = provenance::DeviceReport {
                    vendor: *vendor,
                    device: *device,
                    name: name.clone(),
                };
                let gpu = provenance::reported_gpu(&report);
                if state.gpu.is_some() && state.gpu != gpu {
                    state.protocol_errors += 1;
                }
                if state.gpu != gpu {
                    state.gpu = gpu.clone();
                    state.file.system.gpu = gpu;
                    self.update(&state.file);
                }
                return;
            }
            Message::BenchmarkDisplay {
                output,
                render,
                upscaler,
                frame_generation,
            } => {
                state.file.system.record_display(
                    *output,
                    *render,
                    upscaler.clone(),
                    *frame_generation,
                );
                state.display = Some(DisplayReport {
                    output: *output,
                    render: *render,
                    upscaler: upscaler.clone(),
                    frame_generation: *frame_generation,
                });
                self.update(&state.file);
                return;
            }
            Message::BenchmarkFrameGeneration { active } => {
                // The swapchain decides after boot whether AMD's generation can run at all.
                state.file.system.frame_generation = Some(*active);
                state.frame_generation = Some(*active);
                self.update(&state.file);
                return;
            }
            Message::BenchmarkCacheOpened { cache } => {
                if state.startup_cache.replace(cache.clone()).is_some() {
                    state.protocol_errors += 1;
                }
                if state.attempt.is_some()
                    && let Some(run) = state.file.runs.last_mut()
                {
                    run.shader_object_cache = Some(cache.clone());
                    self.update(&state.file);
                }
                return;
            }
            Message::DeviceLost { .. } => {
                state.device_lost = true;
                return;
            }
            Message::BenchmarkRun { run_id, payload } => (run_id, payload.as_ref()),
            _ => return,
        };
        if let Message::BenchmarkStarted { hash, .. } = payload {
            if state.attempt.is_some() || *run_id != next_id(&state.file) {
                state.protocol_errors += 1;
                return;
            }
            self.start(&mut state, hash.clone());
            return;
        }
        let is_current = state
            .file
            .runs
            .last()
            .is_some_and(|run| run.run_id == *run_id);
        if !is_current || state.attempt.is_none() {
            state.protocol_errors += 1;
            if matches!(payload, Message::BenchmarkFlush { .. }) {
                self.reply(&mut state, run_id, "failed");
            }
            return;
        }
        match payload {
            Message::BenchmarkEvent { event } => {
                let (segment, lifecycle) = match event.kind {
                    EventKind::SegmentStarted { segment } => {
                        self.clock().phase = Some(segment);
                        (Some(segment), Stage::Started)
                    }
                    EventKind::SegmentEnded { segment } => (Some(segment), Stage::Finished),
                    _ => (None, Stage::Finished),
                };
                if let Some(segment) = segment {
                    let phase = match segment {
                        Segment::Warmup => Phase::Warmup,
                        Segment::Measured => Phase::Measured,
                        Segment::Cooldown => Phase::Cooldown,
                    };
                    self.reporter.event(Event::Phase {
                        phase,
                        state: lifecycle,
                        code: None,
                    });
                }
                state.push(payload);
            }
            Message::BenchmarkStartupTimedOut | Message::BenchmarkMenu { .. } => {
                state.push(payload);
            }
            Message::BenchmarkFlush { at_ns, .. } => {
                state.push(payload);
                self.complete(&mut state, Exit::Code(0), None, at_ns.0, transport_errors);
                let saved = matches!(state.file.runs.last(), Some(SessionRun { state: SaveState::Saved, .. }));
                self.reply(&mut state, run_id, if saved { "saved" } else { "failed" });
            }
            _ => state.protocol_errors += 1,
        }
    }

    fn reply(&self, state: &mut HostState, key: &str, reply: &str) {
        if let Err(error) = self.link.reply(key, reply) {
            self.reporter
                .note(&format!("benchmark acknowledgement: {error}"));
            state.exit_code = Some(1);
        }
    }

    fn start(&self, state: &mut HostState, hash: Option<RouteHash>) {
        let run_id = next_id(&state.file);
        state.file.runs.push(SessionRun {
            run_id: run_id.clone(),
            state: SaveState::Saving,
            path: None,
            summary: None,
            shader_object_cache: state.startup_cache.clone(),
        });
        self.clock().started = Some(cli::now_ns());
        state.attempt = Some(hash.into_iter().map(|hash| Message::BenchmarkRoute { hash }).collect());
        self.update(&state.file);
        self.reporter
            .event(Event::BenchmarkStarted { run: run_id.clone() });
    }

    pub(crate) fn finish(
        &self,
        result: &Result<Option<Ran>, Failure>,
        before_title: Option<cli::Status>,
    ) -> Option<u8> {
        let mut state = self.state();
        let elapsed = cli::now_ns().saturating_sub(self.link.origin_ns);
        let ran = result.as_ref().ok().and_then(Option::as_ref);
        let stop = ran.and_then(|ran| ran.stop);
        let exit = ran.map_or(Exit::Code(1), |ran| ran.exit);
        let lost = ran.map_or(0, |ran| ran.transport_errors);
        if state.attempt.is_none() && state.file.runs.is_empty() {
            self.start(&mut state, None);
        }
        if state.attempt.is_some() {
            if let Some(status) = before_title {
                let run_id = last_id(&state.file);
                let mut evidence = (self.evidence)(RunId(run_id));
                if status == cli::Status::Cancelled {
                    cli::force_end(&mut evidence.events, elapsed, RunOutcome::Interrupted);
                }
                cli::incomplete_flush(&mut evidence.events, elapsed, 0);
                state.attempt = None;
                self.publish(&mut state, evidence, status);
            } else {
                self.complete(&mut state, exit, stop, elapsed, lost);
            }
        }
        state.exit_code
    }

    fn complete(
        &self,
        state: &mut HostState,
        exit: Exit,
        stop: Option<Stop>,
        elapsed: u64,
        lost: u64,
    ) {
        let mut messages = state.attempt.take().expect("active benchmark attempt");
        let run_id = last_id(&state.file);
        let mut evidence = (self.evidence)(RunId(run_id));
        if let Some(build_id) = &state.title {
            messages.push(Message::BenchmarkTitle {
                build_id: build_id.clone(),
            });
        }
        if state.device_lost {
            messages.push(Message::DeviceLost { why: String::new() });
        }
        let status = cli::collect(
            &mut evidence,
            Some(Ran {
                exit,
                stop,
                said: messages,
                transport_errors: lost
                    .saturating_sub(state.transport_baseline)
                    .saturating_add(state.protocol_errors),
            }),
            child::stopped(),
            elapsed,
        );
        let measured = stats::measured_window(&evidence);
        for event in &mut evidence.events {
            if let EventKind::FocusRun { losses } = &mut event.kind {
                losses.retain_mut(|loss| {
                    if let Some(clipped) = measured.and_then(|window| loss.clip(window)) {
                        *loss = clipped;
                        true
                    } else {
                        false
                    }
                });
            }
        }
        self.publish(state, evidence, status);
        state.protocol_errors = 0;
        state.transport_baseline = lost;
    }

    fn publish(&self, state: &mut HostState, mut evidence: Evidence, status: cli::Status) {
        let shader_object_cache = state.file.runs.last().and_then(|run| run.shader_object_cache.clone());
        evidence.provenance.record_shader_object_cache(shader_object_cache);
        evidence.provenance.gpu.clone_from(&state.file.system.gpu);
        if let Some(display) = &state.display {
            evidence.provenance.record_display(
                display.output,
                display.render,
                display.upscaler.clone(),
                display.frame_generation,
            );
        }
        // The runtime report is the last word on frame generation: it can be turned off after boot.
        if let Some(active) = state.frame_generation {
            evidence.provenance.frame_generation = Some(active);
        }
        let path = self.directory.join(format!("{}.json", evidence.run_id.0));
        let report = cli::report(evidence);
        let run = state
            .file
            .runs
            .last_mut()
            .expect("active benchmark metadata");
        run.summary.clone_from(&report.statistics);
        self.update(&state.file);
        let written = fs::create_dir_all(&self.directory)
            .at(self.directory.display())
            .and_then(|()| export::write(&report, &path).map_err(cli::tool_failure));
        let run = state
            .file
            .runs
            .last_mut()
            .expect("active benchmark metadata");
        let (mut status, mut code) = match written {
            Ok(()) => {
                run.state = SaveState::Saved;
                run.path = Some(path);
                let mut code = cli::exit_code(status);
                if let Some(destination) = self.destination
                    && let Err(error) = export::write(&report, destination)
                {
                    let failure = cli::tool_failure(error);
                    code = failure.code();
                    self.reporter.refused(&[failure]);
                }
                self.reporter.evidence(&report.evidence.events);
                (status, code)
            }
            Err(failure) => {
                let code = failure.code();
                self.reporter.refused(&[failure]);
                run.state = SaveState::Failed;
                run.summary = None;
                (cli::Status::ExportFailed, code)
            }
        };
        if let Err(failure) = write_atomic_json(&self.link.path, &state.file) {
            code = failure.code();
            status = cli::Status::ExportFailed;
            let run = state
                .file
                .runs
                .last_mut()
                .expect("active benchmark metadata");
            run.state = SaveState::Failed;
            run.path = None;
            self.reporter.refused(&[failure]);
        }
        if let Some(score) = stats::lap_score(&report.evidence) {
            self.reporter.note(&score.to_string());
        }
        let run = state.file.runs.last().expect("active benchmark metadata");
        self.reporter.event(Event::BenchmarkEnded {
            run: run.run_id.clone(),
            code,
            status,
            path: run.path.clone(),
        });
        state.exit_code = Some(code);
    }

    fn update(&self, file: &SessionFile) {
        if let Err(failure) = write_atomic_json(&self.link.path, file) {
            self.reporter.refused(&[failure]);
        }
    }
}

fn next_id(file: &SessionFile) -> String {
    format!("{}-{}", file.session_id, file.runs.len() + 1)
}

fn last_id(file: &SessionFile) -> String {
    file.runs
        .last()
        .expect("active benchmark metadata")
        .run_id
        .clone()
}

fn write_atomic_json(path: &Path, file: &impl Serialize) -> Result<(), Failure> {
    let parent = path.parent().expect("absolute benchmark session path");
    fs::create_dir_all(parent).at(parent.display())?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).at(parent.display())?;
    serde_json::to_writer(temporary.as_file_mut(), file).map_err(cli::tool_failure)?;
    temporary.as_file_mut().sync_all().at(path.display())?;
    temporary
        .persist(path)
        .map_err(|error| error.error)
        .at(path.display())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    use jaxe_runtime::script_hook::builtin_benchmark_route_hash;
    use jaxe_runtime::settings::{SessionRunState, SessionView};
    use serde_json::json;

    use super::*;
    use crate::benchmark::stats::test_fixture::{MEASURED_START, complete_run};
    use crate::benchmark::{Event, FocusLoss, MonotonicNs, Report};
    use crate::settings::Settings;

    const BUILD: &str = "pe-00000001-00000002-fixture";

    fn completed_flight(run_id: &str) -> Evidence {
        let mut evidence = complete_run(&[16]);
        evidence.run_id = RunId(run_id.into());
        evidence.launch_snapshot = Some(provenance::sanitize_snapshot(
            evidence.run_id.clone(),
            [],
            [],
        ));
        evidence.provenance.title_build_id = Some(BUILD.into());
        evidence
    }

    #[test]
    fn the_startup_window_counts_the_boot_and_the_run_its_own_time() {
        let mut clock = HostClock::default();
        let booting = clock.stop_times(1_000, 4_000);
        assert_eq!((booting.phase, booting.startup, booting.attempt), (None, Duration::from_nanos(3_000), Duration::from_nanos(3_000)));

        clock.started = Some(3_000);
        clock.phase = Some(Segment::Warmup);
        let running = clock.stop_times(1_000, 4_000);
        assert_eq!(running.phase, Some(Segment::Warmup));
        assert_eq!((running.startup, running.attempt), (Duration::from_nanos(3_000), Duration::from_nanos(1_000)));
        assert_eq!(clock.stop_times(5_000, 4_000).startup, Duration::ZERO, "a clock that moved backwards");
    }

    #[test]
    fn the_reported_display_reaches_the_session_file() {
        let root = tempfile::tempdir().unwrap();
        let reporter = Reporter::recording();
        let resolved = crate::settings::resolve_run(&root.path().join("config.toml"), None).unwrap();
        let route = RouteSelection::BuiltIn;
        let host = BenchmarkHost::open(
            cli::new_run_id().unwrap().0,
            BenchmarkLink::open(root.path().join("session.json")).unwrap(),
            root.path().join("exports"),
            route,
            None,
            &reporter,
            Box::new(|id| {
                let mut evidence = complete_run(&[16]);
                evidence.run_id = id.clone();
                evidence.launch_snapshot = Some(provenance::snapshot(
                    id,
                    &resolved,
                    &crate::settings::Decided::outside_a_run(&resolved.settings.experiments),
                    &Default::default(),
                    spec::driver_variable,
                ));
                evidence
            }),
        )
        .unwrap();

        host.heard(
            &Message::BenchmarkDisplay {
                output: [2560, 1440],
                render: [1706, 960],
                upscaler: "title".into(),
                frame_generation: true,
            },
            0,
        );

        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(&host.link.path).unwrap()).unwrap();
        assert_eq!(file["system"]["output_extent_px"], json!([2560, 1440]));
        assert_eq!(file["system"]["render_extent_px"], json!([1706, 960]));
        assert_eq!(file["system"]["upscaler"], json!("title"));
        assert_eq!(file["system"]["frame_generation"], json!(true));

        // The swapchain reported afterwards that generation could not run.
        host.heard(&Message::BenchmarkFrameGeneration { active: false }, 0);
        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(&host.link.path).unwrap()).unwrap();
        assert_eq!(file["system"]["frame_generation"], json!(false));
    }

    #[test]
    fn an_authored_flight_exports_its_fixed_launch_conditions_and_a_lap_claims_none() {
        let run_id = "1234567890abcdef1234567890abcdef-1";
        let fixed = json!({"clock": "17:45:00", "weather": "sunny", "max_wanted_level": 0, "invincible": true});
        for (authored, conditions) in [(true, fixed), (false, serde_json::Value::Null)] {
            let mut evidence = completed_flight(run_id);
            if authored {
                evidence.launch_snapshot = evidence.launch_snapshot.map(provenance::LaunchSnapshot::of_an_authored_flight);
            }
            let home = tempfile::tempdir().unwrap();
            let export = home.path().join(format!("{run_id}.json"));
            export::write(&cli::report(evidence), &export).unwrap();
            let exported: serde_json::Value = serde_json::from_slice(&fs::read(export).unwrap()).unwrap();
            assert_eq!(exported["evidence"]["launch_snapshot"]["conditions"], conditions, "authored: {authored}");
        }
    }

    fn send(script: &mut String, message: Message) {
        use std::fmt::Write;
        let line = serde_json::to_string(&message)
            .unwrap()
            .replace('\'', "'\\''");
        writeln!(script, "printf '%s\\n' '{line}' >&\"$5\"").unwrap();
    }

    fn run_message(script: &mut String, run_id: &str, payload: Message) {
        send(
            script,
            Message::BenchmarkRun {
                run_id: run_id.into(),
                payload: Box::new(payload),
            },
        );
    }

    fn fixture_cache(listed: usize) -> ShaderObjectCache {
        ShaderObjectCache { key: "v2-0123456789abcdef".into(), listed }
    }

    fn fake_title(host: &BenchmarkHost<'_>, scenario: &str, focus_loss: Option<FocusLoss>) -> Ran {
        let _serial = crate::run::TEST_SERIAL
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        use std::fmt::Write;
        let root = host.link.path.parent().unwrap();
        let executable = root.join("fake-title");
        let mut script = String::from(
            r#"#!/bin/bash
set -eu
handoff=$(cat "/proc/self/fd/$3")
[[ $handoff =~ \"ack_fd\":([0-9]+) ]]
ack=${BASH_REMATCH[1]}
[[ $handoff == *"\"benchmark_session\":\"$SESSION_FILE\""* ]]
"#,
        );
        send(
            &mut script,
            Message::BenchmarkTitle {
                build_id: BUILD.into(),
            },
        );
        if scenario == "unstarted-crash" {
            script.push_str("kill -KILL $$\n");
        }
        let run_id = format!("{}-1", host.id());
        'run: {
            run_message(
                &mut script,
                &run_id,
                Message::BenchmarkStarted { epoch: 0, hash: Some(RouteHash(builtin_benchmark_route_hash())) },
            );
            if scenario == "stray" {
                send(&mut script, Message::BenchmarkCacheOpened { cache: fixture_cache(0) });
                let other = format!("{}-2", host.id());
                run_message(&mut script, &other, Message::BenchmarkStartupTimedOut);
                run_message(
                    &mut script,
                    &other,
                    Message::BenchmarkFlush {
                        seq: 5,
                        at_ns: MonotonicNs(100),
                        lost_events: 0,
                        no_present_progress: false,
                    },
                );
                writeln!(
                    script,
                    r#"IFS= read -r -t 2 received <&"$ack"
[[ $received == '{other} failed' ]]"#
                )
                .unwrap();
            }
            if let Some(loss) = focus_loss {
                let mut events = complete_run(&[16, 16]).events;
                let flush = events.pop().unwrap();
                events.push(Event {
                    seq: flush.seq,
                    at_ns: flush.at_ns,
                    kind: EventKind::FocusRun { losses: vec![loss] },
                });
                for event in events {
                    run_message(&mut script, &run_id, Message::BenchmarkEvent { event });
                }
                run_message(
                    &mut script,
                    &run_id,
                    Message::BenchmarkFlush {
                        seq: flush.seq + 1,
                        at_ns: flush.at_ns,
                        lost_events: 0,
                        no_present_progress: false,
                    },
                );
            } else {
                run_message(
                    &mut script,
                    &run_id,
                    Message::BenchmarkEvent {
                        event: Event {
                            seq: 1,
                            at_ns: MonotonicNs(0),
                            kind: EventKind::SegmentStarted {
                                segment: Segment::Warmup,
                            },
                        },
                    },
                );
                if scenario == "crash" {
                    script.push_str("kill -KILL $$\n");
                    break 'run;
                }
                if scenario == "cancel" {
                    script.push_str("exec /bin/sleep 30\n");
                    break 'run;
                }
                run_message(
                    &mut script,
                    &run_id,
                    Message::BenchmarkEvent {
                        event: Event {
                            seq: 2,
                            at_ns: MonotonicNs(100),
                            kind: EventKind::RunEnded {
                                outcome: crate::benchmark::RunOutcome::Interrupted,
                            },
                        },
                    },
                );
                run_message(
                    &mut script,
                    &run_id,
                    Message::BenchmarkFlush {
                        seq: 3,
                        at_ns: MonotonicNs(200),
                        lost_events: 0,
                        no_present_progress: false,
                    },
                );
            }
            let expected = if matches!(scenario, "failed" | "session-failed") {
                "failed"
            } else {
                "saved"
            };
            writeln!(
                script,
                r#"IFS= read -r -t 2 received <&"$ack"
[[ $received == '{run_id} {expected}' ]]"#
            )
            .unwrap();
            if scenario != "session-failed" {
                writeln!(
                    script,
                    r#"[[ $(<"$SESSION_FILE") == *'"run_id":"{run_id}","state":"{expected}"'* ]]"#
                )
                .unwrap();
            }
            if expected == "saved" {
                writeln!(script, "[[ -f \"$EXPORT_DIRECTORY/{run_id}.json\" ]]").unwrap();
            }
        }
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let mut title = Spec {
            unit: None,
            exe: executable,
            command: "title",
            env: [
                ("SESSION_FILE".into(), host.link.path.display().to_string()),
                (
                    "EXPORT_DIRECTORY".into(),
                    host.directory.display().to_string(),
                ),
            ]
            .into(),
            handoff: TitleHandoff {
                settings: Settings::default(),
                decided: crate::settings::Decided::outside_a_run(&Default::default()),
                written: Default::default(),
                exe: PathBuf::from("fixture"),
                profile: None,
                probes: None,
                benchmark: None,
            },
            channel: true,
            inherit: vec![],
            tail: vec![],
        };
        host.wire(&mut title, Duration::from_secs(1));
        let start = Instant::now();
        child::supervised(
            &title,
            host.reporter,
            None,
            child::Supervision {
                heard: &|message, lost| host.heard(message, lost),
                stop: &|| {
                    if scenario == "cancel" && host.phase() == Some(Segment::Warmup) {
                        return Some(Stop::Cancelled);
                    }
                    (start.elapsed() >= Duration::from_secs(3)).then_some(Stop::Timeout)
                },
            },
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn benchmark_child_observes_its_saved_or_failed_export_before_acknowledged_exit() {
        for scenario in ["stray", "failed", "session-failed", "crash", "cancel", "unstarted-crash"] {
            let root = tempfile::tempdir().unwrap();
            let route = RouteSelection::BuiltIn;
            let exports = root.path().join("exports");
            if scenario == "failed" {
                fs::write(&exports, b"cannot create a report inside a file").unwrap();
            }
            let reporter = Reporter::recording();
            let resolved = crate::settings::resolve_run(&root.path().join("config.toml"), None).unwrap();
            let host = BenchmarkHost::open(
                cli::new_run_id().unwrap().0,
                BenchmarkLink::open(root.path().join("session.json")).unwrap(),
                exports.clone(),
                route,
                None,
                &reporter,
                Box::new(|id| {
                    let mut evidence = complete_run(&[16]);
                    evidence.run_id = id.clone();
                    evidence.events.clear();
                    evidence.route_hash = None;
                    evidence.launch_snapshot = Some(provenance::snapshot(
                        id,
                        &resolved,
                        &crate::settings::Decided::outside_a_run(&resolved.settings.experiments),
                        &Default::default(),
                        spec::driver_variable,
                    ));
                    evidence
                }),
            )
            .unwrap();
            if scenario == "session-failed" {
                fs::remove_file(&host.link.path).unwrap();
                fs::create_dir(&host.link.path).unwrap();
            }

            let ran = fake_title(&host, scenario, None);
            if matches!(scenario, "crash" | "unstarted-crash") {
                assert_eq!(ran.exit, Exit::Signal(libc::SIGKILL));
            } else if scenario == "cancel" {
                assert_eq!(ran.stop, Some(Stop::Cancelled));
            } else {
                assert_eq!(ran.exit, Exit::Code(0), "{scenario}");
            }
            let result = Ok(Some(ran));
            let code = host.finish(&result, None);
            host.finish(&result, None);
            if matches!(scenario, "failed" | "session-failed") {
                assert_ne!(code, Some(0), "{scenario}");
            }
            let events = reporter.take_recorded();
            let lifecycle: Vec<_> = events
                .iter()
                .filter(|event| matches!(event["event"].as_str(), Some("started" | "ended")))
                .collect();
            if scenario == "session-failed" {
                let ended: Vec<_> = lifecycle
                    .iter()
                    .filter(|event| event["event"] == "ended")
                    .collect();
                assert_eq!(ended.len(), 1, "{scenario}");
                assert_eq!(ended[0]["status"], "export_failed", "{scenario}");
                assert!(ended[0]["path"].is_null(), "{scenario}");
                continue;
            }
            let view: SessionView =
                serde_json::from_reader(File::open(&host.link.path).unwrap()).unwrap();
            let [run] = view.runs.as_slice() else { panic!("{scenario}: one run, started or not") };
            let [started, ended] = lifecycle[..] else { panic!("{scenario}: {lifecycle:?}") };
            {
                let expected_id = format!("{}-1", view.session_id);
                assert_eq!(run.run_id, expected_id);
                assert_eq!(started["event"], "started");
                assert_eq!(ended["event"], "ended");
                assert_eq!(started["run"], expected_id);
                assert_eq!(ended["run"], expected_id);
                assert!(valid_run_id(started["run"].as_str().unwrap()));
                if scenario == "failed" {
                    assert!(matches!(run.state, SessionRunState::Failed));
                    assert!(run.path.is_none());
                    continue;
                }
                assert!(matches!(run.state, SessionRunState::Saved));
                let path = exports.join(format!("{expected_id}.json"));
                assert_eq!(run.path.as_ref(), Some(&path));
                assert_eq!(ended["path"], path.to_str().unwrap());
                let report: Report = serde_json::from_reader(File::open(path).unwrap()).unwrap();
                assert_eq!(report.evidence.run_id.0, expected_id);
                if scenario == "stray" {
                    assert_eq!(report.evidence.provenance.shader_object_cache, Some(fixture_cache(0)));
                    assert_eq!(report.evidence.provenance.cache, Some(crate::benchmark::CacheState::Cold));
                }
                if matches!(scenario, "crash" | "cancel" | "unstarted-crash") {
                    assert!(matches!(
                        report.evidence.events.last().map(|event| &event.kind),
                        Some(EventKind::Flush { outcome: crate::benchmark::FlushOutcome::Incomplete, .. })
                    ));
                }
                assert!(
                    report
                        .evidence
                        .events
                        .iter()
                        .all(|event| !matches!(event.kind, EventKind::Present { .. }))
                );
                assert!(
                    matches!(report.evidence.events.last().unwrap().kind, EventKind::Flush { lost_events, .. }
                    if lost_events == if scenario == "stray" { 2 } else { 0 })
                );
            }
        }
    }

    #[test]
    fn the_child_finishes_and_saves_with_focus_loss_clipped_to_the_measured_window() {
        let start = MEASURED_START;
        let end = start + 33_000_000;
        for (case, input, expected) in [
            (
                "mid-flight",
                (start + 1_000_000, start + 20_000_000),
                Some((start + 1_000_000, start + 20_000_000)),
            ),
            (
                "crosses opening",
                (start - 10, start + 10),
                Some((start, start + 10)),
            ),
            (
                "crosses closing",
                (end - 10, end + 10),
                Some((end - 10, end)),
            ),
            ("warmup only", (start - 10, start), None),
            ("cooldown only", (end, end + 10), None),
        ] {
            let span = |(start_ns, end_ns)| FocusLoss {
                start_ns: MonotonicNs(start_ns),
                end_ns: MonotonicNs(end_ns),
            };
            let root = tempfile::tempdir().unwrap();
            let reporter = Reporter::recording();
            let route = RouteSelection::BuiltIn;
            let host = BenchmarkHost::open(
                cli::new_run_id().unwrap().0,
                BenchmarkLink::open(root.path().join("session.json")).unwrap(),
                root.path().join("exports"),
                route,
                None,
                &reporter,
                Box::new(|id| {
                    let mut evidence = completed_flight(&id.0);
                    evidence.events.clear();
                    evidence.route_hash = None;
                    evidence
                }),
            )
            .unwrap();

            let ran = fake_title(&host, "focus", Some(span(input)));

            assert_eq!(ran.exit, Exit::Code(0), "{case}");
            let view: SessionView =
                serde_json::from_reader(File::open(&host.link.path).unwrap()).unwrap();
            let [run] = view.runs.as_slice() else {
                panic!("{case}: expected one completed attempt");
            };
            assert!(matches!(run.state, SessionRunState::Saved), "{case}");
            let report: Report =
                serde_json::from_reader(File::open(run.path.as_ref().unwrap()).unwrap()).unwrap();
            assert!(
                report.evidence.events.iter().any(|event| matches!(
                    event.kind,
                    EventKind::RunEnded {
                        outcome: RunOutcome::Completed
                    }
                )),
                "{case}"
            );
            assert!(
                report
                    .statistics
                    .as_ref()
                    .is_some_and(|stats| stats.interval_count == 2),
                "{case}"
            );
            assert_eq!(
                report
                    .evidence
                    .events
                    .iter()
                    .find_map(|event| match &event.kind {
                        EventKind::FocusRun { losses } => Some(losses.clone()),
                        _ => None,
                    }),
                Some(expected.map(span).into_iter().collect()),
                "{case}",
            );
        }
    }
}
