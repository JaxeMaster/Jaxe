mod bench;
pub mod bus;
pub mod channel;
pub mod child;
pub mod clock;
pub mod driver;
pub mod failure;
pub mod lock;
pub mod plan;
pub mod precompile;
pub mod record;
mod recording;
pub(crate) mod report;
pub(crate) mod scene;
pub(crate) mod session;
pub(crate) mod spec;
mod vkbasalt;

/// Serializes tests that change the process-global stop/signal state or spawn a watched child.
#[cfg(test)]
pub(crate) static TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

use std::fs::File;
use std::io::Write;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::settings::{Flag, Precompile, Settings, SettingsLayer};
use bench::{Bench, Benched};
use channel::Message;
use failure::{At, Failure};
use plan::Plan;
use precompile::{Passed, Work};
use recording::Recording;
use scene::Scened;
pub use report::{Event, Outcome, Phase, Reporter, Said, Stage};
pub use session::{Asked, Session};
use spec::{Spec, Unit};

#[derive(clap::Args)]
pub struct Layers {
    /// A [profile.NAME] of the config file, applied over the rest of it. Without one, `jaxe run` takes the
    /// profile last picked in the launcher; `default` names none.
    #[arg(short, long, value_name = "NAME")]
    profile: Option<String>,
    /// Override any config key for this run, like display.output=1920x1080.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    sets: Vec<String>,
    /// Another config file than ~/.config/Jaxe/config.toml.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
}

impl Layers {
    pub fn asked(&self, mut flags: Vec<Flag>) -> Result<Asked, Failure> {
        for pair in &self.sets {
            flags.push(Flag::set(pair)?);
        }
        Ok(Asked {
            file: self.config.clone(),
            // `--profile default` names the top of the file, the profile the launcher calls default.
            profile: self.profile.clone().filter(|name| name != "default"),
            flags,
        })
    }
}

/// The profile for a run: the one named, else (for a plain run of the usual config file, not a benchmark) the one
/// last picked in the launcher, so a run here plays the same saves as Play there.
fn chosen(named: Option<&str>, own_config: bool, benched: bool, last: impl FnOnce() -> Option<String>) -> Option<String> {
    match named {
        Some("default") => None,
        Some(name) => Some(name.to_owned()),
        None if own_config || benched => None,
        None => last(),
    }
}

#[cfg(not(feature = "launcher"))]
fn last_picked() -> Option<String> {
    None
}

#[cfg(feature = "launcher")]
fn last_picked() -> Option<String> {
    let name = crate::gui::preferences::Preferences::load().ok()?.profile()?;
    crate::settings::resolve(None, Some(&name), &[]).ok()?;
    eprintln!("jaxe: profile {name}, last picked in the launcher (--profile default for none)");
    Some(name)
}

#[derive(clap::Args)]
pub struct Config {
    #[command(flatten)]
    layers: Layers,
    /// The folder with the title's files, for this run.
    #[arg(long, value_name = "DIR")]
    game: Option<PathBuf>,
}

impl Config {
    pub fn asked(
        &self,
        bench: Option<Bench>,
        precompile: Option<Precompile>,
    ) -> Result<Asked, Failure> {
        let mut flags: Vec<Flag> = bench.map(Bench::flag).into_iter().collect();
        if let Some(game) = &self.game {
            let layer = SettingsLayer {
                game: Some(Some(jaxe_core::paths::Place::new(game))),
                ..SettingsLayer::default()
            };
            flags.push(Flag::new("--game", layer));
        }
        if let Some(precompile) = precompile {
            let mut layer = SettingsLayer::default();
            layer.run.precompile = Some(precompile);
            flags.push(Flag::new("--precompile", layer));
        }
        self.layers.asked(flags)
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Capture {
    Normal,
    Full,
}

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    config: Config,
    /// Which shaders compile before the title starts.
    #[arg(long, value_enum, value_name = "WHICH")]
    precompile: Option<Precompile>,
    /// A frame-rate run: the title takes itself from its menu along a fixed route, muted, with
    /// every shader compiled first, and closes when the route ends. Its settings lie under the
    /// other flags, which still change them.
    #[arg(long, value_enum, value_name = "ROUTE", conflicts_with = "scene")]
    bench: Option<Bench>,
    /// A scene run: the title takes itself from its menu into the world, runs the scene's steps (go to a
    /// place, set the clock and the weather, wait, take named shots) and closes after the last. SCENE is a
    /// file or built-in:downtown; config/scenes/downtown.txt has the grammar. The shots are written to
    /// the run's own folder beside its log, and the run fails unless every step ran.
    #[arg(long, value_name = "SCENE", value_parser = scene::parse)]
    scene: Option<jaxe_runtime::route::Text<jaxe_runtime::route::Scenes>>,
    /// Show the resolved config, where each value came from and the command, and run nothing.
    #[arg(long)]
    dry_run: bool,
    /// Events as one JSON object per line on stdout; the title's output goes to the log only.
    #[arg(long)]
    json: bool,
    #[arg(long, value_enum, num_args = 0..=1, require_equals = true, default_missing_value = "normal", help = "Record a profile. =full adds hardware counters and alternates stamped and bare frames; deep frames disturb timing.")]
    profiling: Option<Capture>,
    #[arg(long, help = "Keep 60 seconds of performance history. Shift+F1 captures another 30 seconds.")]
    light: bool,
    /// Arguments for the title, after `--`.
    #[arg(last = true)]
    title_args: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct TitleHandoff {
    pub settings: Settings,
    pub decided: crate::settings::Decided,
    /// Where the in-game menu writes a change to a setting it shares with the config.
    pub written: crate::settings::Written,
    pub exe: PathBuf,
    #[serde(default)]
    pub profile: Option<String>,
    pub probes: Option<RawFd>,
    #[serde(default)]
    pub(crate) benchmark: Option<session::TitleBenchmark>,
}

pub(crate) fn refused(reporter: &Reporter, failures: &[Failure]) -> ExitCode {
    reporter.refused(failures);
    ExitCode::from(failures.first().map_or(1, Failure::code))
}


pub(crate) fn title_spec(plan: &Plan, resolved: &crate::settings::Resolved, title_args: &[String], probes: Option<RawFd>) -> Spec<TitleHandoff> {
    Spec {
        unit: plan.scope.then(|| Unit {
            name: format!("jaxe-title-{}", std::process::id()),
            memory_mib: plan.memory_max_mib,
            swap: plan.settings.run.swap_max,
            stop_within_s: None,
        }),
        exe: plan.exe.clone(),
        command: "title",
        env: plan.title_env(),
        handoff: TitleHandoff {
            settings: plan.settings.clone(),
            decided: plan.decided.clone(),
            written: resolved.written(),
            exe: plan.game.exe(),
            profile: resolved.profile.clone(),
            probes,
            benchmark: None,
        },
        channel: true,
        inherit: probes.into_iter().collect(),
        tail: title_args.to_vec(),
    }
}

/// The save every benchmark starts from, the Windows release's own: `bench/save` beside the program, as the release
/// zip has it, or in the data folder for a build of the source.
fn benchmark_save() -> Result<PathBuf, Failure> {
    let beside = std::env::current_exe().at("this program's own file")?.with_file_name("bench");
    let places = [beside, jaxe_core::paths::data_home().join("bench")].map(|bench| bench.join("save"));
    places.iter().find(|save| save.is_dir()).cloned().ok_or_else(|| {
        Failure::Config(format!(
            "The benchmark needs its save folder. Put bench/save from a Jaxe release at {}.",
            places[1].display()
        ))
    })
}

/// A new copy of the benchmark's save for one run, so your own saves are never read or changed.
pub(crate) fn benchmark_profile(plan: &Plan, child: &mut TitleHandoff) -> Result<tempfile::TempDir, Failure> {
    let temp = tempfile::Builder::new().prefix("jaxe-benchmark-").tempdir().at("benchmark saves")?;
    jaxe_hle::modules::install_benchmark_save(plan.game.path(), temp.path(), &benchmark_save()?).at("benchmark save")?;
    child.settings.paths.saves = jaxe_core::paths::Place::new(temp.path());
    Ok(temp)
}

#[derive(Default)]
struct Wanted<'a> {
    title_args: &'a [String],
    profiling: bool,
    bench: Option<Bench>,
    scene: Option<jaxe_runtime::route::Text<jaxe_runtime::route::Scenes>>,
}

pub fn run(args: Args) -> ExitCode {
    let reporter = Reporter::new(args.json);
    let mut asked = match args.config.asked(args.bench, args.precompile) {
        Ok(asked) => asked,
        Err(failure) => return refused(&reporter, &[failure]),
    };
    let layers = &args.config.layers;
    asked.profile = chosen(layers.profile.as_deref(), layers.config.is_some(), args.bench.is_some(), last_picked);
    if let Some(scene) = &args.scene {
        // First, so that --set and the rest still change what it sets.
        asked.flags.insert(0, scene::flag(scene));
    }
    if args.light {
        let mut layer = SettingsLayer::default();
        layer.run.performance_history = Some(true);
        asked.flags.insert(0, Flag::new("--light", layer));
    }
    let profiling = args.profiling.is_some();
    if matches!(args.profiling, Some(Capture::Full)) {
        let mut layer = SettingsLayer::default();
        layer.profiling.ops = Some(true);
        layer.profiling.stack_bytes = Some(crate::settings::StackBytes::new(32768).unwrap());
        layer.profiling.deep_every = Some(240);
        layer.profiling.bare_every = Some(60);
        asked.flags.insert(0, Flag::new("--profiling=full", layer));
    }
    if profiling && !jaxe_probe::ON {
        let asked: Vec<String> = std::env::args().skip(1).collect();
        let failure = Failure::Config(format!(
            "--profiling: this build has no probes; run it as: cargo profiling {}",
            asked.join(" ")
        ));
        return refused(&reporter, &[failure]);
    }
    if args.dry_run {
        return dry_run(&asked, &args.title_args, args.json, profiling);
    }
    let wanted = Wanted {
        title_args: &args.title_args,
        profiling,
        bench: args.bench,
        scene: args.scene.clone(),
    };
    started(&asked, "jaxe run", &wanted, &reporter)
}

/// The launcher's Play: its config file, profile and one-run flags, on the picked card.
pub fn play(mut asked: Asked, gpu: Option<(u32, u32)>, reporter: &Reporter) -> ExitCode {
    match gpu.map(|card| gpu_flags(asked.file.as_deref(), asked.profile.as_deref(), card)).transpose() {
        Ok(flags) => asked.flags.extend(flags.unwrap_or_default()),
        Err(failure) => return refused(reporter, &[failure]),
    }
    started(&asked, "jaxe gui", &Wanted::default(), reporter)
}

/// Plays on one card, picked in the launcher: its maker's driver (patched RADV on AMD, NVIDIA's otherwise), and
/// that card alone among the ones the driver shows. A manifest the config names for that maker's driver is kept.
pub(crate) fn gpu_settings(file: Option<&Path>, profile: Option<&str>, (vendor, device): (u32, u32)) -> Vec<String> {
    use crate::settings::{Family, Vulkan};
    let (vulkan, maker) = if vendor == driver::AMD { ("radv", Family::Radv) } else { ("host", Family::Nvidia) };
    // A config that cannot be read is reported when the run itself reads it.
    let named = crate::settings::resolve(file, profile, &[])
        .is_ok_and(|resolved| matches!(resolved.settings.driver.vulkan, Vulkan::Manifest { family, .. } if family == maker));
    let mut settings = vec![format!("driver.gpu={vendor:04x}:{device:04x}")];
    if !named {
        settings.push(format!("driver.vulkan={vulkan}"));
    }
    settings
}

fn gpu_flags(file: Option<&Path>, profile: Option<&str>, card: (u32, u32)) -> Result<Vec<Flag>, Failure> {
    gpu_settings(file, profile, card).iter().map(|value| Flag::set(value)).collect()
}

fn started(asked: &Asked, command: &str, wanted: &Wanted<'_>, reporter: &Reporter) -> ExitCode {
    let opened = Session::open(asked, command, session::Setup::Gameplay(reporter));
    let session = match opened {
        Ok(session) => session,
        Err(failures) => return refused(reporter, &failures),
    };
    played(&session, wanted, reporter).unwrap_or_else(|failure| refused(reporter, &[failure]))
}

fn played(session: &Session, wanted: &Wanted<'_>, reporter: &Reporter) -> Result<ExitCode, Failure> {
    let (title_args, profiling) = (wanted.title_args, wanted.profiling);
    let plan = &session.plan;
    let profile = session.resolved.profile.as_deref();
    let started = clock::now();
    let run = format!("{}-{}", clock::compact(started), std::process::id());
    let logs = &plan.settings.paths.logs;
    let log_path = logs.join(format!("{run}.log"));
    let mut log = File::create(&log_path).at(log_path.display())?;
    if let Some(link) = plan.bus.as_ref().and_then(|bus| bus.link.as_ref()) {
        let _ = writeln!(log, "pcie           {}", link.summary());
    }
    for note in &plan.notes {
        if let plan::Note::Files(_, text) = note {
            let _ = writeln!(log, "{text}");
        }
    }
    record::link(&log_path, "last.log");
    reporter.event(Event::Started {
        run: run.clone(),
        profile: profile.map(str::to_owned),
        log: log_path.clone(),
    });
    reporter.log_build(&log);
    for note in &plan.notes {
        reporter.note(note.message());
    }
    if profiling {
        for note in recording::notes(plan) {
            reporter.note(&note);
        }
    }
    let steps = plan.steps();
    let unit = format!("jaxe-shaders-{}", std::process::id());
    let passed = precompile::pass(&steps, plan.settings.run.precompile, Some(&unit), reporter, Some(&log), true);
    if passed? == Passed::Interrupted {
        return Ok(ExitCode::from(130));
    }

    let dump_path = logs.join(format!("{run}.gpu.dump"));
    let mut dumps = record::GpuDumps::default();
    dumps.collect(&plan.gpus, &dump_path, true, |message| reporter.note(message));
    let recording = Recording::start(plan, &logs.join(format!("{run}.jxprof")), &run, profile, profiling, reporter);
    let mut spec = title_spec(plan, &session.resolved, title_args, recording.probes());
    let shots = wanted.scene.as_ref().map(|_| {
        let script = &mut spec.handoff.settings.dev.script;
        let root = script.shots.clone().map_or_else(|| logs.to_path_buf(), PathBuf::from);
        let shots = root.join(format!("{run}.shots"));
        script.shots = Some(jaxe_core::paths::Place::new(&shots));
        shots
    });
    let title_pid = std::sync::atomic::AtomicU32::new(0);
    // Benchmarks and scenes are not play.
    let counts = wanted.bench.is_none() && wanted.scene.is_none();
    let counting = std::sync::Mutex::new(None);
    let history = std::sync::Mutex::new(crate::light::History::new(&run, plan.settings.run.performance_history));
    let result = child::watched_with_messages(
        &spec,
        reporter,
        Some(&log),
        &|pid| {
            if let Ok(pid) = u32::try_from(pid) {
                title_pid.store(pid, std::sync::atomic::Ordering::Relaxed);
            }
            reporter.event(Event::Phase {
                phase: Phase::Title,
                state: Stage::Started,
                code: None,
            });
            recording.watch(pid);
            if counts {
                *counting.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(crate::playtime::Counting::start(profile.map(str::to_owned)));
            }
        },
        &|message, _| {
            if let Message::Performance { batch } = message {
                history.lock().unwrap_or_else(|e| e.into_inner()).receive(batch, reporter);
            }
        },
    );
    drop(counting);
    if title_pid.load(std::sync::atomic::Ordering::Relaxed) != 0 {
        dumps.collect(&plan.gpus, &dump_path, false, |message| reporter.note(message));
    }
    history.into_inner().unwrap_or_else(|e| e.into_inner()).finish(reporter);
    let Some(ran) = result? else {
        return Ok(ExitCode::from(130));
    };
    let exit = ran.exit;
    reporter.event(Event::Phase {
        phase: Phase::Title,
        state: Stage::Finished,
        code: Some(exit.code()),
    });

    let ended = clock::now();
    let dump = dumps.saved.first().map(PathBuf::as_path);
    let title_pid = match title_pid.load(std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        pid => Some(pid),
    };
    let kernel = record::kernel_log(&clock::journal(started), &logs.join(format!("{run}.kernel.log")));
    let kernel_report = record::scan_kernel(kernel.as_deref(), title_pid, &plan.gpus);
    let lost = ran.said.iter().any(|message| matches!(message, Message::DeviceLost { .. }));
    let outcome = record::outcome(exit, child::stopped(), lost, &kernel_report, dump);
    let profiled = recording.finish(exit.code(), outcome, reporter);
    let lost_why: Vec<&str> = ran
        .said
        .iter()
        .filter_map(|message| match message {
            Message::DeviceLost { why } => Some(why.as_str()),
            _ => None,
        })
        .collect();
    let rebar_off = plan.bus.as_ref().and_then(bus::Bus::rebar) == Some(false);
    let said = |wanted: fn(&Message) -> bool| ran.said.iter().any(wanted);
    let cause = if said(|message| matches!(message, Message::OutOfMemory { .. })) {
        Some(record::Cause::SystemMemory)
    } else if outcome == Outcome::Failed && said(|message| matches!(message, Message::NoDisplay)) {
        Some(record::Cause::Display(plan.settings.display.window_system))
    } else {
        record::cause(outcome, &kernel_report, &lost_why, rebar_off)
    };
    let xids = kernel_report.xids;
    let benched = wanted.bench.map(|bench| Benched::new(bench, &ran.said));
    let scened = wanted.scene.as_ref().zip(shots.as_deref()).map(|(scene, shots)| Scened::new(scene, &ran.said, shots));
    let record_path = logs.join(format!("{run}.json"));
    let record = json!({
        "run": run,
        "profile": profile,
        "started": clock::iso(started),
        "ended": clock::iso(ended),
        "exit_code": exit.code(),
        "outcome": outcome,
        "cause": cause,
        "commit": crate::revision::SHORT,
        "exe": plan.exe,
        "game": plan.game,
        "driver": {
            "family": plan.driver.family,
            "reason": plan.driver.reason,
            "icd": plan.driver.icd,
        },
        "session_locked": record::session_locked(),
        "settings": plan.settings,
        "experiments": plan.decided,
        "said": ran.said,
        "log": log_path,
        "kernel_log": kernel,
        "xids": xids,
        "gpu_dump": dump,
        "gpu_dumps": dumps.saved,
        "previous_gpu_dumps": dumps.preserved,
        "gpu_dump_errors": dumps.errors,
        "profiling": profiled,
        "bench": benched,
        "scene": scened,
    });
    std::fs::write(&record_path, format!("{record:#}\n")).at(record_path.display())?;
    record::link(&record_path, "last.json");
    if let Some(benched) = &benched {
        reporter.event(Event::Bench(benched.clone()));
    }
    if let Some(scened) = &scened {
        reporter.event(Event::Scene(scened.clone()));
    }
    reporter.event(Event::Ended {
        code: exit.code(),
        outcome,
        record: record_path,
        xids,
        cause,
    });

    if child::stopped() {
        return Ok(ExitCode::from(130));
    }
    if let Some(scened) = scened {
        return Ok(scened.exit(exit));
    }
    Ok(benched.map_or_else(|| exit.into(), |benched| benched.exit(exit)))
}

fn dry_run(asked: &Asked, title_args: &[String], json: bool, profiling: bool) -> ExitCode {
    let reporter = Reporter::new(json);
    let resolved = match asked.resolve() {
        Ok(resolved) => resolved,
        Err(failure) => return refused(&reporter, &[failure]),
    };
    let planned = Plan::new(&resolved);
    let entries = resolved.entries();
    let prepared = planned.as_ref().ok().map(|plan| title_spec(plan, &resolved, title_args, None).prepare());
    // A real run moves an old pause-menu ini's display settings into config.toml first: say what that changes.
    // An ini that cannot be read stops a real run, so it stops the dry run too.
    let ini_move = match crate::jaxe_menu::config::ini_move(&resolved) {
        Ok(planned) => planned.map(|planned| planned.note()),
        Err(failure) => return refused(&reporter, &[failure]),
    };
    let notes: Vec<String> = planned
        .as_ref()
        .map(|plan| {
            let mut notes = plan.notes.iter().map(|note| note.message().to_owned()).collect::<Vec<_>>();
            if profiling {
                notes.extend(recording::notes(plan));
            }
            notes
        })
        .unwrap_or_default()
        .into_iter()
        .chain(ini_move)
        .collect();
    let command = match &prepared {
        Some(Ok(prepared)) => Some(&prepared.command),
        Some(Err(failure)) => return refused(&reporter, std::slice::from_ref(failure)),
        None => None,
    };
    let env: Vec<(String, Option<String>)> = command
        .map(|command| {
            command
                .get_envs()
                .map(|(key, value)| {
                    (
                        key.to_string_lossy().into_owned(),
                        value.map(|value| value.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let problems: &[Failure] = planned.as_ref().err().map_or(&[], Vec::as_slice);
    if json {
        let plan = planned.as_ref().ok();
        let value = json!({
            "config": {
                "file": resolved.file,
                "found": resolved.found,
                "profile": resolved.profile,
                "profiles": resolved.profiles,
                "entries": entries,
            },
            "driver": plan.map(|plan| json!({
                "family": plan.driver.family,
                "reason": plan.driver.reason,
                "icd": plan.driver.icd,
            })),
            "memory_max_mib": plan.map(|plan| plan.memory_max_mib),
            "experiments": plan.map(|plan| &plan.decided),
            "env": env.iter().filter_map(|(key, value)| Some((key.clone(), value.clone()?))).collect::<std::collections::BTreeMap<_, _>>(),
            "unset": env.iter().filter(|(_, value)| value.is_none()).map(|(key, _)| key).collect::<Vec<_>>(),
            "command": command.map(spec::shown),
            "problems": problems.iter().map(|problem| json!({"kind": problem.kind(), "code": problem.code(), "message": problem.message()})).collect::<Vec<_>>(),
            "notes": notes,
        });
        println!("{value}");
        return ExitCode::from(problems.first().map_or(0, Failure::code));
    }
    let found = if resolved.found { "" } else { " (not there: defaults)" };
    let profile = resolved.profile.as_deref().map_or_else(|| "no profile".to_owned(), |name| format!("profile {name}"));
    println!("config   {}{found}, {profile}", resolved.file.display());
    println!();
    let shown = |entry: &&jaxe_core::config::Entry| {
        !entry.key.starts_with("dev.") || entry.source != jaxe_core::config::Source::Default
    };
    let value = |entry: &jaxe_core::config::Entry| entry.value.as_ref().map_or_else(|| "unset".to_owned(), ToString::to_string);
    let width = entries
        .iter()
        .filter(shown)
        .map(|entry| entry.key.len() + value(entry).len() + 3)
        .max()
        .unwrap_or(0);
    let decided = planned.as_ref().ok().map(|plan| &plan.decided);
    for entry in entries.iter().filter(shown) {
        let pair = format!("{} = {}", entry.key, value(entry));
        let auto = entry.value.as_ref().and_then(toml::Value::as_str) == Some("auto");
        match decided.and_then(|decided| decided.of(&entry.key)).filter(|_| auto) {
            Some(decision) if decision.on.is_some() => println!("  {pair:<width$}  {}, {}: {}", entry.source, decision.shown(), decision.why),
            Some(decision) => println!("  {pair:<width$}  {}, {}", entry.source, decision.why),
            None if entry.key == "dev.discard_zero" => match decided.and_then(|d| d.discard_zero) {
                Some(mode) => println!("  {pair:<width$}  {}, {}: RDNA 3 falls back from need", entry.source, jaxe_core::config::name(&mode)),
                None => println!("  {pair:<width$}  {}", entry.source),
            },
            None => println!("  {pair:<width$}  {}", entry.source),
        }
    }
    println!();
    if let Ok(plan) = &planned {
        println!(
            "driver   {}: {}",
            jaxe_core::config::name(&plan.driver.family),
            plan.driver.reason
        );
        println!("memory   at most {} MiB", plan.memory_max_mib);
    }
    if !env.is_empty() {
        println!("env");
        for (key, value) in &env {
            match value {
                Some(value) => println!("  {key}={value}"),
                None => println!("  unset {key}"),
            }
        }
    }
    if let Some(command) = command {
        println!("command  {}", spec::shown(command));
    }
    for note in &notes {
        println!("note     {note}");
    }
    for problem in problems {
        println!("problem  {}", problem.message());
    }
    ExitCode::from(problems.first().map_or(0, Failure::code))
}

pub enum Shaders {
    Compile { first_uses: bool },
    Alone { which: String, spirv: Option<PathBuf> },
}

pub fn shaders(config: &Config, command: Shaders) -> ExitCode {
    let reporter = Reporter::new(false);
    let asked = match config.asked(None, None) {
        Ok(asked) => asked,
        Err(failure) => return refused(&reporter, &[failure]),
    };
    let session = match Session::open(&asked, "jaxe shaders", session::Setup::Skip) {
        Ok(session) => session,
        Err(failures) => return refused(&reporter, &failures),
    };
    let mut steps = session.plan.steps();
    if matches!(command, Shaders::Compile { .. }) {
        // No title runs beside this pass: NVIDIA's heavy compiles are admitted by RSS under this
        // budget, and under `run.keep_free` the largest ones had to wait for each other.
        steps.memory_mib = session.plan.compile_memory_max_mib;
    }
    let unit = format!("jaxe-shaders-{}", std::process::id());
    let done = match command {
        Shaders::Compile { first_uses } => {
            let wanted = if first_uses { Precompile::First } else { Precompile::All };
            precompile::pass(&steps, wanted, Some(&unit), &reporter, None, true).map(|passed| match passed {
                Passed::Done => ExitCode::SUCCESS,
                Passed::Failed => ExitCode::FAILURE,
                Passed::Interrupted => ExitCode::from(130),
            })
        }
        Shaders::Alone { which, spirv } => {
            let spirv = spirv.map(|spirv| std::path::absolute(&spirv).unwrap_or(spirv));
            reporter.note(&format!(
                "shaders: alone, in a scope of {} MiB without swap",
                steps.memory_mib
            ));
            let mut spec = precompile::step_spec(&steps, Some(unit), Work::Alone { which, spirv });
            if let Some(unit) = &mut spec.unit {
                unit.swap = crate::settings::Memory::from_mib(0);
            }
            child::run(&spec, &reporter, None).map(|ran| ran.map_or(ExitCode::from(130), |ran| ran.exit.into()))
        }
    };
    done.unwrap_or_else(|failure| refused(&reporter, &[failure]))
}

#[cfg(test)]
mod chosen_tests {
    use super::{chosen, gpu_flags};
    use std::path::Path;

    fn picked(file: &Path, gpu: (u32, u32)) -> crate::settings::Driver {
        let flags = gpu_flags(Some(file), None, gpu).unwrap();
        super::Asked { file: Some(file.to_owned()), profile: None, flags }.resolve().unwrap().settings.driver
    }

    #[test]
    fn a_picked_card_keeps_the_manifest_the_config_names_for_its_maker() {
        use crate::settings::{Family, Vulkan};
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config.toml");
        std::fs::write(&config, "[driver]\nvulkan = { icd = \"/icd/nvidia.json\", family = \"nvidia\" }\n").unwrap();
        let nvidia = picked(&config, (0x10de, 0x2487));
        assert!(matches!(nvidia.vulkan, Vulkan::Manifest { family: Family::Nvidia, .. }));
        assert_eq!(nvidia.gpu, Some(jaxe_gpu::settings::Card { vendor: 0x10de, device: 0x2487 }));
        assert_eq!(picked(&config, (0x1002, 0x744c)).vulkan, Vulkan::Radv, "another maker's card");
    }

    #[test]
    fn a_picked_card_takes_its_makers_driver_and_is_named_to_vulkan() {
        let resolve = |gpu| picked(Path::new("/dev/null"), gpu);
        let card = |vendor, device| Some(jaxe_gpu::settings::Card { vendor, device });
        let amd = resolve((0x1002, 0x744c));
        assert_eq!((amd.vulkan, amd.gpu), (crate::settings::Vulkan::Radv, card(0x1002, 0x744c)));
        let nvidia = resolve((0x10de, 0x2487));
        assert_eq!((nvidia.vulkan, nvidia.gpu), (crate::settings::Vulkan::Host, card(0x10de, 0x2487)));
    }

    #[test]
    fn a_run_takes_the_named_profile_else_the_launchers_unless_its_config_or_a_benchmark_is_its_own() {
        let last = || Some("home".to_owned());
        let cases = [
            (Some("work"), false, false, Some("work")),
            (Some("default"), false, false, None),
            (None, false, false, Some("home")),
            (None, true, false, None),
            (None, false, true, None),
        ];
        for (named, own_config, benched, want) in cases {
            assert_eq!(chosen(named, own_config, benched, last).as_deref(), want, "{named:?} {own_config} {benched}");
        }
    }
}
