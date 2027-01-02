//! `jaxe`: the command-line front end.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

mod advisor;
mod agility;
mod census;
mod copyback;
mod fast_sim;
mod fog;
mod heap_events;
mod hooks;
mod inspect;
mod mips;
mod mods;
mod native_render;
mod no_rt;
#[cfg(windows)]
mod nvprofile;
mod phase_order;
mod pieces;
mod rain;
mod run;
mod script_fixes;
mod shader;
mod subrender;
mod texture_api;
mod translate;
mod weather;
mod ziplogs;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};

/// The process's allocator: mimalloc, whose per-thread heaps keep the
/// translation workers and the title's threads from queueing on the system
/// heap's locks. It replaces no `malloc`: only what goes through Rust's
/// global allocator comes from mimalloc, while the title's CRT `malloc`,
/// `XMemVirtualAlloc`, the graphics runtime and the driver keep the system's
/// heaps and `VirtualAlloc`, and no block is freed by an allocator other than
/// its own.
#[cfg(not(feature = "diagnostics"))]
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// In diagnostics builds every block of ours is counted on its way to
/// mimalloc (`jaxe_gpu` `copystat`'s memory lines).
#[cfg(feature = "diagnostics")]
#[global_allocator]
static HEAP: jaxe_gpu::Counting<mimalloc::MiMalloc> = jaxe_gpu::Counting(mimalloc::MiMalloc);

#[derive(Parser)]
#[command(
    name = "jaxe",
    version,
    about = "Run an Xbox Series title natively on Windows"
)]
struct Cli {
    /// Display language (e.g. en, de, fr, pl, tr, zh-CN, zh-TW, auto).
    #[arg(long, global = true, value_name = "TAG")]
    lang: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Report CPU-visible VRAM and D3D12 upload support for the selected GPU.
    GpuProbe,
    /// Replay one local BC1 dispatch capture on D3D12 and compare its output.
    ReplayBc1 { file: PathBuf },
    /// Replay one local screen lighting dispatch and compare the pre-HUD pixels.
    ReplayLight {
        file: PathBuf,
        /// Run the native depth restoration draw before the lighting dispatch.
        #[arg(long)]
        restore_depth: bool,
    },
    /// Rebuild the recorded frame composition on D3D12 and compare every output.
    ReplayFrame {
        file: PathBuf,
        /// Inspect an output pixel at each command, formatted as x,y.
        #[arg(long)]
        pixel: Option<String>,
    },
    /// Report usable CPU features without opening or starting a title.
    CpuProbe,
    /// Snapshot verified translated shaders for memory-mapped cache reads.
    PackShaders,
    /// Activate a complete extracted replacement folder for the next launch.
    InstallShaders { folder: PathBuf },
    /// Switch back to the previous replacement pack.
    RollbackShaders,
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
    /// Aggregate the imports of every PE image under the given paths and
    /// show which ones our runtime covers. Defaults to the game directory
    /// (`JAXE_GAME_DIR`).
    Census {
        paths: Vec<PathBuf>,
        /// Do not count host pass-through as covered.
        #[arg(long)]
        strict: bool,
        /// List every missing `dll!function`, most used first.
        #[arg(long)]
        missing: bool,
    },
    /// List the `dll!export` pairs an import library describes.
    LibExports {
        lib: PathBuf,
        /// List every export, not just per-DLL counts.
        #[arg(long)]
        list: bool,
    },
    /// Find shader containers in files or directories (also inside engine
    /// archives, if uncompressed) and report their layout.
    ShaderInfo {
        paths: Vec<PathBuf>,
        /// Print one line per container found.
        #[arg(long)]
        verbose: bool,
        /// Also list the decoded native instructions (implies --verbose).
        #[arg(long)]
        disasm: bool,
    },
    /// Emit a diagnostic pixel shader for one sample into a new DXIL file.
    FeedbackShader {
        input: PathBuf,
        output: PathBuf,
        #[arg(long)]
        instruction: usize,
        #[arg(long)]
        texture: u32,
        #[arg(long)]
        feedback: u32,
    },
    /// Run every shader found (containers, SGD5 files) through the
    /// translator and report what it cannot handle yet.
    Translate {
        paths: Vec<PathBuf>,
        /// Check emitted DXIL with dxil.dll's validator (`JAXE_DXIL`,
        /// else the newest Windows SDK's).
        #[arg(long)]
        validate: bool,
        /// Also create a host D3D12 pipeline for each emitted shader.
        #[arg(long)]
        pipelines: bool,
        /// Print one line per program and outcome.
        #[arg(long)]
        list: bool,
        /// Worker threads (default: every logical core).
        #[arg(long)]
        jobs: Option<usize>,
    },
    /// Prepare, map and bind a title executable; with --execute, run it.
    Run {
        exe: PathBuf,
        /// What unimplemented imports do when called.
        #[arg(long, value_enum, default_value_t = Unimplemented::Trap)]
        unimplemented: Unimplemented,
        /// Disable host pass-through (everything must be implemented by us).
        #[arg(long)]
        strict: bool,
        /// Actually start the title. Without it, stop after binding.
        #[arg(long)]
        execute: bool,
        /// The launcher verified VISE in bin for this Windows RADV launch.
        #[arg(long, hide = true, requires = "execute")]
        radv_vise: bool,
        /// Console profile. PS5 Pro selects the game's graphics preset on Series X hardware.
        #[arg(long, value_enum, default_value_t = Console::SeriesX)]
        console: Console,
        /// The title's budget for streamed memory (texture levels and
        /// geometry) in MB, in place of the one it sets for the console it
        /// sees: for a card with less memory than that console. Lower
        /// only; the title drops levels to fit.
        #[arg(long, value_name = "MB")]
        stream_budget: Option<u64>,
        /// The budget of the card's memory the layer goes by, in MB, in
        /// place of the system's where it is lower: for a card other
        /// programs share, or to run as a smaller card.
        #[arg(long, value_name = "MB")]
        card_budget: Option<u64>,
        /// Arguments for the title, after `--` (it reads the whole command
        /// line; a title that relaunches itself passes some).
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    /// Show the paths the environment gives (`JAXE_GAME_DIR`,
    /// `JAXE_CACHE_DIR`, `JAXE_DATA_DIR`) and check them.
    Config,
    /// Bundle the latest logs and settings into a `.zip` with the Windows
    /// username stripped out for safe bug reports.
    ZipLogs,
    /// Prepare the disk cache for known shader pipelines without starting the game.
    /// The game loads cached pipelines and can compile new ones during play.
    Precompile,
    /// Save a portable controls profile or import one with a backup. Close the game first.
    Bindings {
        /// Read this file into the active bindings instead of exporting.
        #[arg(long)]
        import: bool,
        file: PathBuf,
    },
    /// Import a readable ASAV story file into a free manual slot while offline.
    ImportPs5Save {
        #[arg(required_unless_present = "list_slots", conflicts_with = "list_slots")]
        file: Option<PathBuf>,
        /// Show existing profiles and available manual slots without writing.
        #[arg(long, conflicts_with_all = ["slot","profile"])]
        list_slots: bool,
        /// Existing profile name as printed by --list-slots.
        #[arg(long)]
        profile: Option<String>,
        /// Eight hexadecimal digits. Optional with just one local title.
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=15))]
        slot: Option<u32>,
    },
    /// Transfer a trusted, engine/adapter/driver-specific cache backup offline.
    ShaderArchive {
        root: PathBuf,
        file: PathBuf,
        identity: String,
        #[arg(long)]
        restore: bool,
    },
    /// Check cached driver pipelines offline. Close the game first.
    RepairPipelines {
        /// Rename damaged entries to .damaged for rebuilding on next use.
        #[arg(long)]
        apply: bool,
    },
    /// Inspect or set NVIDIA's shader heap (driver setting `0x001ABC0F`) to
    /// 1024 or 2048 MiB to prevent `0x887A0005` Device Lost crashes.
    #[cfg(windows)]
    NvProfile {
        /// Set the shader heap to 1024 or 2048 MiB (requires Administrator).
        #[arg(long, value_name = "MB")]
        mb: Option<u32>,
        /// Remove the "Jaxe (shader heap)" profile (requires Administrator).
        #[arg(long)]
        remove: bool,
        /// Extra executable names to include alongside `jaxe.exe`.
        #[arg(long = "exe", value_name = "EXE")]
        exes: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Unimplemented {
    Trap,
    Zero,
}

#[derive(Clone, Copy, ValueEnum)]
enum Console {
    SeriesX,
    SeriesS,
    #[value(name = "ps5-pro")]
    Ps5Pro,
}

impl Console {
    fn model(self) -> jaxe_hle::console::Console {
        match self {
            Self::SeriesX | Self::Ps5Pro => jaxe_hle::console::Console::SeriesX,
            Self::SeriesS => jaxe_hle::console::Console::SeriesS,
        }
    }
}

// Set process defaults before the first shader key or renderer option is
// read. The shader cache must see exactly the value the translator sees.
// Keep explicit settings (including "0") and all device eligibility checks.
fn launch_defaults(command: &Command) {
    let play = matches!(command, Command::Run { execute: true, .. });
    if !play && !matches!(command, Command::Precompile | Command::Translate { .. }) {
        return;
    }
    let default = |name: &str, value: &str| {
        if std::env::var_os(name).is_none() {
            // SAFETY: Windows supports updating this process's environment.
            // No title, renderer or shader workers have started yet.
            unsafe { std::env::set_var(name, value) };
        }
    };
    default("JAXE_SMEM_VEC", "1");
    if play {
        // Preserve the original explicit recorder modes and command
        // overrides. Auto checks all prerequisites before replacing a site.
        if native_render::full_by_default(std::env::var_os("JAXE_NATIVE_RENDER").as_deref()) {
            default("JAXE_NATIVE_COMMANDS", "auto");
        }
        // JAXE_NATIVE_BINDINGS inherits the native group. An explicit
        // group opt-out must also turn off bindings unless overridden.
        for key in [
            "JAXE_NATIVE_TRIALS",
            "JAXE_NATIVE_SLOTS",
            "JAXE_NATIVE_DYNAMIC",
            "JAXE_NATIVE_FIXED",
            "JAXE_PIECES_DIRECT",
            "JAXE_PIECES_QUEUE",
            "JAXE_FED_HEAP_HIGH",
            "JAXE_BATCH_SIGNALS",
            "JAXE_GROUP_BARRIER_LISTS",
            "JAXE_RECENT_PIPELINES",
        ] {
            default(key, "1");
        }
        default("JAXE_FAST_SIM", "jobs");
    }
}

fn main() -> Result<()> {
    jaxe_core::logging::init();
    // Before any library or thread of ours takes the low 4 GiB: the title's
    // 32-bit memory needs nearly all of it (`jaxe_hle::reserve_low_bank`).
    jaxe_hle::reserve_low_bank();
    jaxe_tracy::thread_name("jaxe-main");
    jaxe_tracy::wait_for_profiler();
    let cli = Cli::parse();
    launch_defaults(&cli.command);
    jaxe_core::i18n::initialize(cli.lang.as_deref());
    // Offline commands have no mapped title. Play uses the result of the actual
    // reflection setup instead, including F10 changes made since launcher preview.
    if matches!(
        &cli.command,
        Command::Precompile | Command::Translate { .. }
    ) && std::env::var("JAXE_FULL_SIZE_REFLECTIONS").as_deref() == Ok("1")
    {
        jaxe_shader::native::enable_full_size_reflections();
    }
    match cli.command {
        Command::GpuProbe => Ok(jaxe_gpu::rebar::probe()?),
        Command::ReplayFrame { file, pixel } => {
            let at = pixel
                .as_deref()
                .map(|s| -> Result<[u32; 2]> {
                    let (x, y) = s.split_once(',').ok_or_else(|| anyhow::anyhow!("expected x,y"))?;
                    Ok([x.parse()?, y.parse()?])
                })
                .transpose()?;
            for line in jaxe_gpu::planes::replay::run(&file, at).map_err(anyhow::Error::msg)? {
                println!("{line}");
            }
            Ok(())
        }
        Command::ReplayLight { file, restore_depth } => {
            let count = if restore_depth {
                jaxe_gpu::replay_depth(&file)?
            } else {
                jaxe_gpu::replay_light(&file)?
            };
            println!("Screen lighting matched {count} pixels");
            Ok(())
        }
        Command::ReplayBc1 { file } => {
            let blocks = jaxe_gpu::gpu_decode::replay_file(&file).map_err(anyhow::Error::msg)?;
            println!("BC1 replay matched {blocks} blocks");
            Ok(())
        }
        Command::CpuProbe => {
            // Use runtime detection, including OS vector state. This is an
            // inventory, not authorization to run unsupported instructions.
            #[cfg(target_arch = "x86_64")]
            {
                macro_rules! report {
                    ($($feature:tt),+) => {
                        $(println!("{}={}", $feature, std::is_x86_feature_detected!($feature));)+
                    };
                }
                report!("sse4.2", "popcnt", "avx", "avx2", "fma", "f16c", "bmi1", "bmi2", "lzcnt");
            }
            #[cfg(not(target_arch = "x86_64"))]
            println!("x86_64=false");
            println!("title_compatibility=unverified");
            Ok(())
        }
        Command::Inspect {
            file,
            imports,
            exports,
        } => inspect::run(&file, imports, exports),
        Command::Census {
            paths,
            strict,
            missing,
        } => census::run(paths, strict, missing),
        Command::LibExports { lib, list } => inspect::lib_exports(&lib, list),
        Command::ShaderInfo {
            paths,
            verbose,
            disasm,
        } => shader::run(paths, verbose || disasm, disasm),
        Command::FeedbackShader {
            input,
            output,
            instruction,
            texture,
            feedback,
        } => {
            use jaxe_shader::emit::{
                SamplerFeedback, translate_with_sampler_feedback, validator::Validator,
            };
            use std::io::Write;
            let source = std::fs::read(input)?;
            let target = SamplerFeedback {
                instruction,
                texture_descriptor: texture,
                descriptor: feedback,
            };
            let mut probe = translate_with_sampler_feedback(&source, target)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let mut validator = Validator::load(Validator::default_path().as_deref())
                .map_err(anyhow::Error::msg)?;
            validator
                .validate(&mut probe.dxil)
                .map_err(anyhow::Error::msg)?;
            std::fs::File::create_new(output)?.write_all(&probe.dxil)?;
            Ok(())
        }
        Command::Translate {
            paths,
            validate,
            pipelines,
            list,
            jobs,
        } => {
            // `JAXE_VIEW_LIMIT=<null slot>`: translate as on a host whose view heap is capped
            // there, with the end of the title's slots that follows from it.
            if let Some(n) = view_limit_from_env(std::env::var("JAXE_VIEW_LIMIT").ok().as_deref()) {
                jaxe_hle::translate_as_host(n);
            }
            translate::run(paths, validate, pipelines, list, jobs)
        }
        Command::Run {
            exe,
            unimplemented,
            strict,
            execute,
            radv_vise,
            console,
            stream_budget,
            card_budget,
            title_args,
        } => {
            // For the overlay's profile row (`jaxe_gpu::overlay::perf`).
            // SAFETY: at the start, before any other thread reads the environment.
            unsafe {
                std::env::set_var(
                    "JAXE_CONSOLE_SHOWN",
                    match console {
                        Console::SeriesX => "SERIES X",
                        Console::SeriesS => "SERIES S",
                        Console::Ps5Pro => "PS5 PRO",
                    },
                )
            };
            if execute {
                if jaxe_hle::benchfly::on()
                    && jaxe_hle::benchfly::detached()
                    && !jaxe_hle::dlss::wanted()
                {
                    anyhow::bail!(
                        "The detached drive cannot verify the camera with Jaxe upscaling off. \
                         Enable FSR and use the default TAA setting."
                    );
                }
                jaxe_gpu::session::boot("start");
                if radv_vise {
                    mods::load_radv_vise();
                }
                advisor::check();
                mods::load_mfg();
                mods::load_mods();
            }
            run::run(
                &exe,
                unimplemented,
                strict,
                execute,
                console,
                stream_budget,
                card_budget,
                &title_args,
            )
        }
        Command::Config => show_config(),
        Command::ZipLogs => ziplogs::run(),
        Command::Bindings { import, file } => {
            let backup = jaxe_hle::modules::gameinput::mnk::transfer_profile(&file, import)
                .map_err(anyhow::Error::msg)?;
            if let Some(path) = backup {
                println!("Previous bindings saved to {}", path.display());
            }
            Ok(())
        }
        Command::ImportPs5Save {
            file,
            slot,
            title,
            list_slots,
            profile,
        } => {
            let root = jaxe_core::Config::load()?.data_dir;
            let mut candidates = Vec::new();
            for entry in std::fs::read_dir(root)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.len() == 8
                    && name.bytes().all(|b| b.is_ascii_hexdigit())
                    && title
                        .as_ref()
                        .is_none_or(|id| id.eq_ignore_ascii_case(&name))
                    && entry.file_type()?.is_dir()
                    && entry.path().join("saves").is_dir()
                {
                    candidates.push(entry.path().join("saves"));
                }
            }
            let [saves] = &candidates[..] else {
                anyhow::bail!("Select one existing title with --title");
            };
            use jaxe_hle::modules::xgamesave::ps5;
            if list_slots {
                for (id, free) in ps5::free_slots(saves).map_err(anyhow::Error::msg)? {
                    println!("Profile {id:?}  Free manual slots {free:?}");
                }
                return Ok(());
            }
            let file = file.context("Choose a readable story save")?;
            let name = ps5::import_into(&file, saves, profile.as_deref(), slot)
                .map_err(anyhow::Error::msg)?;
            println!("Imported story save into {name}");
            Ok(())
        }
        Command::ShaderArchive {
            root,
            file,
            identity,
            restore,
        } => {
            let count = jaxe_gpu::pipeline::archive::transfer(&root, &file, &identity, restore)?;
            println!("{count}");
            Ok(())
        }
        Command::RepairPipelines { apply } => {
            let dir = jaxe_core::Config::load()?.cache_subdir("pipelines")?;
            let report = jaxe_gpu::pipeline::repair_pipelines(&dir, apply)?;
            println!(
                "Pipelines checked {}  damaged {}  isolated {}  skipped {}",
                report.checked, report.damaged, report.isolated, report.skipped
            );
            if report.skipped > 0 {
                anyhow::bail!("Some entries were inaccessible or already had a backup");
            }
            Ok(())
        }
        Command::InstallShaders { folder } => {
            println!(
                "Active shader pack {}",
                jaxe_gpu::shader_replace::update_pack(Some(&folder))?
            );
            Ok(())
        }
        Command::RollbackShaders => {
            println!(
                "Active shader pack {}",
                jaxe_gpu::shader_replace::update_pack(None)?
            );
            Ok(())
        }
        Command::PackShaders => {
            let dir = jaxe_core::Config::load()?.cache_subdir("shaders")?;
            println!(
                "Packed {} translations",
                jaxe_gpu::shader_cache::pack_shaders(&dir)?
            );
            Ok(())
        }
        Command::Precompile => {
            let began = std::time::Instant::now();
            let cfg = jaxe_core::Config::load()?;
            jaxe_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
            jaxe_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
            let n = jaxe_hle::modules::d3d12x::precompile().map_err(anyhow::Error::msg)?;
            jaxe_gpu::shader_cache::audit_result()?;
            // The cache builds its first snapshot as shaders are read. Only
            // `pack-shaders` should walk every past translation and rebuild it.
            if n == 0 {
                println!(
                    "No pipeline jobs were queued. Play to record pipelines for later preparation."
                );
                std::process::exit(3);
            }
            println!(
                "done: {n} pipeline jobs processed in {:.1}s including cache writes",
                began.elapsed().as_secs_f64()
            );
            Ok(())
        }
        #[cfg(windows)]
        Command::NvProfile { mb, remove, exes } => {
            let own = std::env::current_exe()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            let names = nvprofile::exe_names(own.as_deref(), &exes);
            if remove {
                nvprofile::remove()
            } else if let Some(mb) = mb {
                nvprofile::install(mb, &names)
            } else {
                nvprofile::status(&names)
            }
        }
    }
}

fn show_config() -> Result<()> {
    let cfg = jaxe_core::Config::load()?;
    let game = match &cfg.game_dir {
        Some(p) if p.exists() => format!("{}", p.display()),
        Some(p) => format!("{}  (does not exist)", p.display()),
        None => "(not set)".to_owned(),
    };
    let tag = jaxe_core::i18n::language();
    let lang_name = jaxe_core::i18n::language_name(tag).unwrap_or(tag);
    println!("language    : {tag} ({lang_name})");
    println!("game_dir    : {game}");
    println!("cache_dir   : {}", cfg.cache_dir.display());
    println!("data_dir    : {}", cfg.data_dir.display());
    for p in cfg.game_dir.iter().chain([&cfg.cache_dir, &cfg.data_dir]) {
        if let Err(e) = jaxe_core::ensure_outside_repo(p) {
            println!("POLICY VIOLATION: {e}");
        }
    }
    Ok(())
}

/// Paths given on the command line, or the game directory (`JAXE_GAME_DIR`).
pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !paths.is_empty() {
        return Ok(paths);
    }
    let game = jaxe_core::Config::load()?.game_dir;
    anyhow::ensure!(
        game.is_some(),
        "no paths given and JAXE_GAME_DIR is not set"
    );
    Ok(game.into_iter().collect())
}

/// Parses the diagnostic null-slot override. Trim shell-added whitespace, as other JAXE switches do.
fn view_limit_from_env(value: Option<&str>) -> Option<u32> {
    value.and_then(|value| value.trim().parse().ok())
}

#[cfg(test)]
mod view_limit_tests {
    use super::view_limit_from_env;

    #[test]
    fn view_limit_accepts_shell_whitespace() {
        assert_eq!(view_limit_from_env(Some(" 1024 ")), Some(1024));
        assert_eq!(view_limit_from_env(Some("1024 ")), Some(1024));
        assert_eq!(view_limit_from_env(Some("\t1024\n")), Some(1024));
    }

    #[test]
    fn view_limit_ignores_missing_or_invalid_values() {
        for value in [None, Some(""), Some("   "), Some("abc"), Some("4294967296")] {
            assert_eq!(view_limit_from_env(value), None, "{value:?}");
        }
    }
}
