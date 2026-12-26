mod arena;
mod benchmark;
mod census;
#[cfg(feature = "launcher")]
mod fg_replay;
mod frame_trace;
mod glass_scene;
mod graphics_ui;
#[cfg(feature = "launcher")]
mod gui;
mod heat_haze;
mod input;
mod inspect;
#[cfg(feature = "launcher")]
mod install;
mod light;
mod logging;
use jaxe_game::mips;
#[cfg(feature = "launcher")]
mod kerosene;
#[cfg(feature = "launcher")]
mod mods_folder;
mod openxbl;
mod jaxe_menu;
mod playtime;
mod population;
mod policy;
mod profiling;
mod rain;
mod replay;
#[cfg(feature = "launcher")]
mod release;
mod revision;
mod run;
mod settings;
mod setup;
mod shaders;
mod shared_memory;
mod slot2;
#[cfg(feature = "launcher")]
mod space;
mod stream_pager;
mod shadows;
mod frame_input;
mod title;
mod upscaler_replay;
mod vise;
mod tree_lod;
mod vignette;
mod world_markers;

use std::os::fd::RawFd;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "jaxe",
    version = release::name(),
    about = "Run an Xbox Series title natively on Linux"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the title: shaders first, then the title, with its log and run record kept.
    #[command(after_help = "\
Settings come from ~/.config/Jaxe/config.toml, then its [profile.NAME], then the flags.
Exit codes: the title's own; 2 config, 10 a tool failed, 11 driver, 13 game files, 14 another run holds the lock, 15 the bench's route did not finish, 130 interrupted.")]
    Run(run::Args),
    /// Run the scripted benchmark and export its evidence.
    Benchmark(benchmark::cli::Cli),
    #[command(
        about = "Install the graphics driver, upscalers and frame generation.",
        after_help = "\
Exit codes: 2 config, 10 a tool failed, 12 something to install first, 14 another setup holds the lock, 20 fetch, 30 the Mesa checkout, 40 build."
    )]
    Setup(setup::Args),
    /// Open the launcher: play, the settings of each profile, the logs, setup and release notes in a window.
    #[cfg(feature = "launcher")]
    Gui(gui::Args),
    /// What a run recorded with --profiling: with no command, the recordings there are.
    Profiling(profiling::Cli),
    #[command(about = "Read a .jxlight capture, or list local captures.")]
    Light(light::Cli),
    /// Offline deterministic A/B replay of captured frame generation inputs across FG backends.
    FgReplay(fg_replay::Args),
    /// Offline deterministic A/B replay of captured pre-upscale HDR inputs across upscalers.
    UpscalerReplay(upscaler_replay::Args),
    /// Compile shaders without running the title, or look into them.
    Shaders {
        #[command(flatten)]
        config: run::Config,
        #[command(subcommand)]
        command: ShadersCommand,
    },
    /// Map and bind a title executable without running it.
    Bind {
        #[command(flatten)]
        config: run::Config,
        /// The config's game executable when left out.
        exe: Option<PathBuf>,
        /// List every import with who answers it: `hle`, `title`, the `jaxe-win32` slice and module, or `missing`.
        #[arg(long)]
        imports: bool,
    },
    /// Summarise one PE image: headers, sections, imports, TLS, build id.
    Inspect {
        file: PathBuf,
        /// List every imported function.
        #[arg(long)]
        imports: bool,
        /// List every exported function.
        #[arg(long)]
        exports: bool,
    },
    /// Aggregate the imports of every PE image under the given paths (the config's game when
    /// none is given) and show which ones our runtime covers.
    Census {
        #[command(flatten)]
        config: run::Config,
        paths: Vec<PathBuf>,
        /// Do not count host pass-through as covered.
        #[arg(long)]
        strict: bool,
        /// List every missing `dll!function`, most used first.
        #[arg(long)]
        missing: bool,
        /// Write one row per `dll!function` (class, `no-wine` slice, images using it) to this file.
        #[arg(long)]
        tsv: Option<PathBuf>,
    },
    /// List the `dll!export` pairs an import library describes.
    LibExports {
        lib: PathBuf,
        /// List every export, not just per-DLL counts.
        #[arg(long)]
        list: bool,
    },
    /// List the pads the runtime sees: evdev node, kind, bus, rumble, and the hidraw node that
    /// takes triggers and light bar (and whether this user may write it). Changes nothing.
    Input,
    #[command(hide = true)]
    #[cfg(feature = "launcher")]
    Ask(gui::ask::Args),
    #[command(hide = true)]
    #[cfg(feature = "launcher")]
    ShadersProgress,
    #[command(hide = true)]
    Title {
        #[arg(long)]
        handoff_fd: RawFd,
        #[arg(long)]
        channel_fd: RawFd,
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    #[command(hide = true)]
    Step {
        #[arg(long)]
        handoff_fd: RawFd,
        #[arg(long)]
        channel_fd: RawFd,
    },
}

#[derive(Subcommand)]
enum ShadersCommand {
    /// Compile every shader the title ships, as the run does once the title closes.
    Compile {
        /// Only the ones the title has used, as the run does before the title starts.
        #[arg(long)]
        first_uses: bool,
    },
    /// One compute pipeline of shaders.rpf and nothing beside it, with the step's memory
    /// before our translation, after it and after the driver's pipeline creation.
    Alone {
        /// compute:INDEX[:counted|:guess=G]
        which: String,
        /// Keep the module given to the driver in this file.
        #[arg(long)]
        spirv: Option<PathBuf>,
    },
    /// Every program of shaders.rpf, largest estimate first, as a TSV.
    Rank {
        /// Translate every compute program for this target too: native or nvidia.
        #[arg(long)]
        translate: Option<String>,
    },
    /// The near-identical compute programs a compile builds as one, translated for a target
    /// (native or nvidia) alone and merged, as a TSV: indices, their words, the merged words.
    Merges {
        #[arg(long, default_value = "nvidia")]
        translate: String,
    },
}

fn maps_the_title() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|command| command == "title" || command == "bind")
}

/// The commands that `unshare` their network, which needs a single thread: they start the log
/// writer once they have.
fn isolates_its_network() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|command| command == "title" || command == "step")
}

/// A double click gives no command: it opens the launcher.
fn command(mut args: Vec<std::ffi::OsString>) -> Command {
    if args.len() == 1 && cfg!(feature = "launcher") {
        args.push("gui".into());
    }
    Cli::parse_from(args).command
}

fn main() -> ExitCode {
    let helper = std::env::args_os().nth(1);
    if helper.as_ref().is_some_and(|command| command == jaxe_win32::steam_overlay::HELPER) {
        jaxe_win32::steam_overlay::serve();
    }
    if helper.as_ref().is_some_and(|command| command == jaxe_linux::host_sockets::HELPER) {
        jaxe_linux::host_sockets::serve();
    }
    if helper.is_some_and(|command| command == jaxe_linux::programs::HELPER) {
        let offline = std::env::args_os().nth(2);
        let offline = offline.is_some_and(|o| o == jaxe_linux::programs::OFFLINE);
        jaxe_linux::programs::serve(offline);
    }
    let window = maps_the_title().then(|| jaxe_linux::mem::hold(jaxe_linux::mem::SPACE));
    let _logging = crate::logging::init();
    if !isolates_its_network() {
        crate::logging::start_writer();
    }
    jaxe_linux::sys::register_exit_flush(crate::logging::flush);
    jaxe_linux::crash::register_log_pending(
        crate::logging::pending_flag(),
        crate::logging::pending_bytes(),
    );
    if let Some(Err(why)) = window {
        tracing::error!("{why}");
        eprintln!(
            "jaxe: the game's address space could not be held in this process; not running with memory the card driver could map over"
        );
        return ExitCode::FAILURE;
    }
    match dispatch(command(std::env::args_os().collect())) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("jaxe: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn resolved(config: &run::Config) -> Result<settings::Resolved> {
    config
        .asked(None, None)
        .and_then(|asked| asked.resolve())
        .map_err(|failure| anyhow::anyhow!("{failure}"))
}

fn game(resolved: &settings::Resolved) -> Result<run::plan::GameDir> {
    run::plan::GameDir::check(&resolved.settings, &resolved.file).map_err(|failure| anyhow::anyhow!("{failure}"))
}

static CHANNEL: std::sync::OnceLock<run::channel::Channel> = std::sync::OnceLock::new();

fn device_lost(why: &str) {
    jaxe_game::constant_heap::at_device_loss();
    if let Some(channel) = CHANNEL.get() {
        channel.send(&run::channel::Message::DeviceLost { why: why.to_owned() });
    }
}

fn route_ended(end: &jaxe_runtime::route::End) {
    use jaxe_runtime::route::End;
    if let Some(channel) = CHANNEL.get() {
        channel.send(&match end {
            End::Done => run::channel::Message::RouteDone,
            End::Lost(why) => run::channel::Message::RouteLost { why: why.clone() },
        });
    }
    if settings::get().dev.script.exit_at_end {
        jaxe_win32::psm::end_title("the route ended");
    }
}

fn dispatch(command: Command) -> Result<ExitCode> {
    match command {
        Command::Run(args) => return Ok(run::run(args)),
        Command::FgReplay(args) => {
            fg_replay::run(args)?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::UpscalerReplay(args) => {
            upscaler_replay::run(args)?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Benchmark(cli) => return benchmark::cli::run(cli),
        Command::Setup(args) => return Ok(setup::run(args)),
        #[cfg(feature = "launcher")]
        Command::Gui(args) => return Ok(gui::run(args)),
        #[cfg(feature = "launcher")]
        Command::Ask(args) => return Ok(gui::ask::run(&args)),
        #[cfg(feature = "launcher")]
        Command::ShadersProgress => return Ok(gui::shaders::window()),
        Command::Profiling(cli) => return profiling::run(cli),
        Command::Light(cli) => light::read(cli)?,
        Command::Shaders { config, command } => {
            let command = match command {
                ShadersCommand::Compile { first_uses } => run::Shaders::Compile { first_uses },
                ShadersCommand::Alone { which, spirv } => run::Shaders::Alone { which, spirv },
                ShadersCommand::Rank { translate } => {
                    let resolved = resolved(&config)?;
                    let game = game(&resolved)?;
                    settings::install(&resolved.settings, &settings::Decided::outside_a_run(&resolved.settings.experiments));
                    shaders::rank(game.path(), translate.as_deref())?;
                    return Ok(ExitCode::SUCCESS);
                }
                ShadersCommand::Merges { translate } => {
                    let resolved = resolved(&config)?;
                    let game = game(&resolved)?;
                    settings::install(&resolved.settings, &settings::Decided::outside_a_run(&resolved.settings.experiments));
                    for line in jaxe_gpu::d3d12x::precompile::merges(game.path(), &translate, |n| eprintln!("{n}")).map_err(|why| anyhow::anyhow!(why))? {
                        println!("{line}");
                    }
                    return Ok(ExitCode::SUCCESS);
                }
            };
            return Ok(run::shaders(&config, command));
        }
        Command::Bind { config, exe, imports } => {
            let resolved = resolved(&config)?;
            let exe = match exe {
                Some(exe) => exe,
                None => game(&resolved)?.exe(),
            };
            settings::install(&resolved.settings, &settings::Decided::outside_a_run(&resolved.settings.experiments));
            title::run(&exe, title::Mode::Bind { imports })?;
        }
        Command::Inspect { file, imports, exports } => inspect::run(&file, imports, exports)?,
        Command::Census { config, paths, strict, missing, tsv } => {
            let paths = if paths.is_empty() {
                vec![game(&resolved(&config)?)?.path().to_path_buf()]
            } else {
                paths
            };
            census::run(paths, strict, missing, tsv)?;
        }
        Command::LibExports { lib, list } => inspect::lib_exports(&lib, list)?,
        Command::Input => input::run()?,
        Command::Title { handoff_fd, channel_fd, title_args } => {
            let handoff: run::TitleHandoff = run::channel::handoff(handoff_fd).map_err(anyhow::Error::msg)?;
            let _ = CHANNEL.set(run::channel::Channel::adopt(channel_fd));
            jaxe_gpu::d3d12x::on_device_lost(device_lost);
            jaxe_loader::set_crash_supplement(jaxe_gpu::d3d12x::at_crash);
            jaxe_runtime::route::on_end(route_ended);
            if handoff.settings.run.performance_history {
                jaxe_runtime::route::on_progress(|permille| {
                    jaxe_gpu::d3d12x::dispatch_time::progress(permille);
                    if let Some(channel) = CHANNEL.get() {
                        channel.send(&run::channel::Message::RouteProgress { permille });
                    }
                });
                jaxe_runtime::route::on_marker(|| {
                    jaxe_gpu::d3d12x::dispatch_time::start();
                    if let Some(channel) = CHANNEL.get() {
                        channel.send(&run::channel::Message::RouteMarker { at_us: jaxe_gpu::light::at_us() });
                    }
                });
            }
            settings::install(&handoff.settings, &handoff.decided);
            settings::install_written(handoff.written.clone());
            jaxe_gpu::d3d12x::dispatch_time::select_draw().map_err(anyhow::Error::msg)?;
            let play = handoff.benchmark.is_none();
            if let Some(benchmark) = handoff.benchmark {
                run::channel::install_benchmark(&benchmark, CHANNEL.get().expect("title channel"))?;
            }
            if let Some(fd) = handoff.probes {
                profiling::attach(fd)?;
            }
            jaxe_hle::runtime::set_title_args(title_args);
            if let Some(path) = &handoff.settings.dev.threads_log {
                jaxe_linux::thread::log_to(path);
            }
            jaxe_gpu::splash::set_version(release::version(), revision::SHORT);
            jaxe_win32::achievements::set_active_profile(handoff.profile.as_deref());
            jaxe_win32::achievements::set_popups(handoff.settings.title.achievement_popups);
            jaxe_hle::modules::audio::sink::install_achievement_chime();
            title::run(&handoff.exe, title::Mode::Execute { play })?;
        }
        Command::Step {
            handoff_fd,
            channel_fd,
        } => {
            let handoff: run::precompile::StepHandoff =
                run::channel::handoff(handoff_fd).map_err(anyhow::Error::msg)?;
            let channel = run::channel::Channel::adopt(channel_fd);
            settings::install(&handoff.settings, &handoff.decided);
            jaxe_linux::net::isolate_loopback_only().map_err(anyhow::Error::msg)?;
            crate::logging::start_writer();
            return Ok(shaders::step(handoff, &channel));
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(all(test, feature = "launcher"))]
mod tests {
    use super::*;

    #[test]
    fn without_a_command_the_launcher_opens() {
        assert!(matches!(command(vec!["./jaxe".into()]), Command::Gui(_)));
        assert!(matches!(command(vec!["./jaxe".into(), "census".into()]), Command::Census { .. }));
    }
}
