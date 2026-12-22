pub mod mesa;
mod mfg;
mod nvidia;
mod rr;
pub(crate) mod sdk;
pub mod tool;

use jaxe_core::diagnostics::StartupStep;
use jaxe_game::resolution::Upscaler;
use jaxe_gpu::external::dlss;
use sdk::Sdk;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::run::Reporter;
use crate::run::clock;
use crate::run::driver::{self, Driver};
use crate::run::failure::{At, Failure};
use crate::run::lock::{self, Holder};
use crate::settings::{Family, FrameGeneration, Resolved, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Step {
    Mesa,
    Fsr4,
    FsrMfg,
    RayRegeneration,
    Dlss,
    Dlssg,
    Xess,
    Xefg,
    ApexNr,
}

impl Step {
    pub const ALL: [Self; 9] = [Self::Mesa, Self::Fsr4, Self::FsrMfg, Self::RayRegeneration, Self::Dlss, Self::Dlssg, Self::Xess, Self::Xefg, Self::ApexNr];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mesa => "mesa",
            Self::Fsr4 => "fsr4",
            Self::FsrMfg => "fsr-mfg",
            Self::RayRegeneration => "ray-regeneration",
            Self::Dlss => "dlss",
            Self::Dlssg => "dlssg",
            Self::Xess => "xess",
            Self::Xefg => "xefg",
            Self::ApexNr => "apex-nr",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Mesa => "AMD driver (RADV, patched)",
            Self::Fsr4 => "AMD FSR",
            Self::FsrMfg => "FSR Multi-Frame Generation",
            Self::RayRegeneration => "AMD Ray Regeneration",
            Self::Dlss => "DLSS",
            Self::Dlssg => "DLSS Frame Generation",
            Self::Xess => "Intel XeSS",
            Self::Xefg => "Intel XeFG",
            Self::ApexNr => "Apex NR FG Beta",
        }
    }

    fn wanted(self, settings: &Settings) -> bool {
        let display = &settings.display;
        let upscaler = display.upscaler;
        match self {
            Self::Mesa => false,
            Self::Fsr4 => {
                display.frame_generation == FrameGeneration::Fsr
                    || (display.fidelityfx().preset().is_some()
                        && (upscaler != Upscaler::Xess || settings.live_upscaling()))
            }
            Self::RayRegeneration => settings.amd_ray_regeneration(),
            Self::FsrMfg => display.frame_generation == FrameGeneration::Fsr && display.frame_generation_frames.get() >= 3,
            Self::Dlss => upscaler == Upscaler::Dlss,
            Self::Xefg => display.frame_generation == FrameGeneration::Xefg,
            Self::ApexNr => display.frame_generation == FrameGeneration::ApexNr,
            Self::Xess => upscaler == Upscaler::Xess,
            Self::Dlssg => display.frame_generation.dlssg() != jaxe_gpu::vk::dlssg::Mode::Off,
        }
    }

    pub fn installed(self, settings: &Settings) -> bool {
        match self {
            Self::Mesa => matches!(mesa::Mesa::of(settings).installed(), mesa::Installed::Current),
            Self::Fsr4 => Sdk::fsr4(settings).installed(),
            Self::RayRegeneration => rr::installed(&settings.paths.ray_regeneration()),
            Self::FsrMfg => mfg::installed(&settings.paths.fsr4()),
            Self::Xess => Sdk::xess(settings).installed(),
            Self::Xefg => Sdk::xefg(settings).installed(),
            Self::ApexNr => sdk::apex_installed(settings),
            Self::Dlss => nvidia::dlss_ready(&dlss_files(settings)),
            Self::Dlssg => nvidia::dlssg_ready(&settings.paths.dlssg()),
        }
    }
}

pub fn dlss_files(settings: &Settings) -> dlss::Files {
    let gpus = driver::gpus();
    Driver::choose(settings, &gpus).dlss_files(settings, &gpus)
}

pub fn ngx(files: &dlss::Files) -> Option<jaxe_gpu::vk::ngx::Libraries> {
    nvidia::native_ready(files, sdk::verified)
}

pub fn dlss_models(settings: &Settings, native: bool) -> Vec<jaxe_gpu::external::dlss::Active> {
    nvidia::installed_models(&settings.dlss_files(native))
}

pub fn dlssg_cache(settings: &Settings) -> PathBuf {
    nvidia::cache(&settings.paths.dlssg())
}

pub fn pending(settings: &Settings) -> Vec<Step> {
    Step::ALL
        .into_iter()
        .filter(|s| s.wanted(settings) && !s.installed(settings))
        .collect()
}

fn expanded(settings: &Settings, steps: &[Step]) -> Vec<Step> {
    let fsr = steps.contains(&Step::Dlss)
        || (steps.contains(&Step::Xess) && (settings.title.menu || settings.display.frame_generation == FrameGeneration::Fsr));
    Step::ALL
        .into_iter()
        // The shim is built from AMD's frame generation DLL, which the FSR step fetches.
        .filter(|s| steps.contains(s) || (*s == Step::Fsr4 && (fsr || steps.contains(&Step::FsrMfg))))
        .collect()
}

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    layers: crate::run::Layers,
    #[arg(
        value_enum,
        value_name = "STEP",
        help = "Without one, it sets up the driver and what this profile's graphics settings need."
    )]
    steps: Vec<Step>,
    /// Show what each step would do, and change nothing.
    #[arg(long)]
    dry_run: bool,
    /// Save what the steps download into DIR, every step when none is given, to set them up on a computer without
    /// internet.
    #[arg(long, value_name = "DIR")]
    save: Option<PathBuf>,
}

fn downloads(settings: &Settings, step: Step) -> Result<Vec<sdk::Download>, &'static str> {
    match step {
        Step::Mesa => Err("built from the Mesa Git repository"),
        Step::Dlss => {
            let files = dlss_files(settings);
            if files.native_only() {
                Ok(nvidia::native_downloads(&files))
            } else {
                Err("its installer downloads the NVIDIA driver")
            }
        }
        Step::FsrMfg => Ok(Vec::new()),
        Step::Fsr4 => Ok(Sdk::fsr4(settings).downloads()),
        Step::Xess => Ok(Sdk::xess(settings).downloads()),
        Step::Xefg => Ok(Sdk::xefg(settings).downloads()),
        Step::RayRegeneration => Ok(rr::downloads()),
        Step::ApexNr => Ok(vec![sdk::apex_download()]),
        Step::Dlssg => Ok(nvidia::dlssg_downloads().into()),
    }
}

fn save(settings: &Settings, steps: &[Step], dir: &Path, dry_run: bool, reporter: &Reporter) -> Result<(), Failure> {
    let steps = if steps.is_empty() { &Step::ALL[..] } else { steps };
    sdk::look_in(settings);
    for step in expanded(settings, steps) {
        let files = match downloads(settings, step) {
            Ok(files) => files,
            Err(why) => {
                println!("{:<16} needs the internet: {why}", step.name());
                continue;
            }
        };
        let folder = dir.join(step.name());
        for file in files {
            let to = folder.join(&file.name);
            if dry_run {
                println!("{:<16} {} from {}", step.name(), to.display(), file.url);
                continue;
            }
            if sdk::verified(&to, file.sha256) {
                continue;
            }
            std::fs::create_dir_all(&folder).at(folder.display())?;
            reporter.installing(&format!("Saving {}…", file.name));
            sdk::fetch(&file.url, file.sha256, &to, reporter)?;
        }
    }
    if !dry_run {
        println!(
            "On the computer without internet, copy {} into {}.",
            dir.display(),
            sdk::saved(settings).display()
        );
    }
    Ok(())
}

fn used(settings: &Settings, driver: &Driver) -> Vec<Step> {
    let ours = driver.icd.as_deref() == Some(settings.paths.radv_icd().as_path());
    Step::ALL
        .into_iter()
        .filter(|s| {
            s.wanted(settings)
                || match s {
                    Step::Mesa => ours,
                    Step::Fsr4 => driver.family == Family::Radv,
                    _ => false,
                }
        })
        .collect()
}

fn setup(args: &Args, reporter: &Reporter) -> Result<(), Failure> {
    let resolved = args.layers.asked(Vec::new())?.resolve()?;
    let settings = &resolved.settings;
    if let Some(dir) = &args.save {
        return save(settings, &args.steps, dir, args.dry_run, reporter);
    }
    let driver = Driver::preferred(settings, &driver::gpus());
    let steps = if args.steps.is_empty() {
        used(settings, &driver)
    } else {
        args.steps.clone()
    };
    let chosen = format!("{}: {}", jaxe_core::config::name(&driver.family), driver.reason);
    if steps.is_empty() {
        println!("nothing to set up for the driver chosen ({chosen})");
        return Ok(());
    }
    if args.dry_run {
        let mesa = mesa::Mesa::of(settings);
        println!("deps     {}", settings.paths.deps);
        println!("driver   {chosen}");
        for step in expanded(settings, &steps) {
            let plan = match step {
                Step::Mesa => mesa.plan()?,
                Step::Fsr4 => Sdk::fsr4(settings).plan(),
                Step::Xess => Sdk::xess(settings).plan(),
                Step::Xefg => Sdk::xefg(settings).plan(),
                Step::Dlss => {
                    let files = dlss_files(settings);
                    if nvidia::dlss_current(&files) {
                        "current".into()
                    } else {
                        let action = if files.native_only() { "fetch" } else { "build d4r and prepare" };
                        let models = files.requested().map(|p| p.name()).collect::<Vec<_>>().join(", ");
                        format!("would {action} {models} in {}", files.folder().display())
                    }
                }
                _ if step.installed(settings) => "current".into(),
                Step::ApexNr => format!(
                    "would fetch Apex NR FG V.B20 from Apex Compute into {}",
                    settings.paths.apex_package().display()
                ),
                Step::RayRegeneration => format!("would fetch AMD Ray Regeneration and build its Vulkan bridge in {}", settings.paths.ray_regeneration().display()),
                Step::FsrMfg => format!("would build the multi-frame generation shim in {}", settings.paths.fsr4().display()),
                Step::Dlssg => format!(
                    "would fetch DLSS-G and build nvxrt and its kernel cache in {}",
                    settings.paths.dlssg().display()
                ),
            };
            println!("{:<8} {}", step.name(), plan.replace('\n', "\n         "));
        }
        return Ok(());
    }
    install(&resolved, &steps, "jaxe setup", reporter)
}

pub fn install(resolved: &Resolved, steps: &[Step], command: &str, reporter: &Reporter) -> Result<(), Failure> {
    installing(resolved, steps, command, reporter, &mut StartupStep::Setup)
}

pub(crate) fn installing(
    resolved: &Resolved,
    steps: &[Step],
    command: &str,
    reporter: &Reporter,
    current: &mut StartupStep,
) -> Result<(), Failure> {
    *current = StartupStep::Setup;
    let settings = &resolved.settings;
    let deps = &settings.paths.deps;
    if unsafe { libc::geteuid() } == 0 && std::env::var_os("SUDO_UID").is_some() {
        return Err(Failure::Config(format!(
            "setup under sudo would leave {deps} owned by root: run it as yourself"
        )));
    }
    std::fs::create_dir_all(deps).at(deps)?;
    let holder = Holder {
        pid: std::process::id(),
        command: command.to_owned(),
        profile: resolved.profile.clone(),
        started: clock::iso(clock::now()),
    };
    let _lock = lock::acquire(&deps.join("setup.lock"), &holder, "setup")?;
    sdk::look_in(settings);
    for step in expanded(settings, steps) {
        if crate::run::child::stopped() {
            return Err(Failure::Tool("The installation was cancelled".into()));
        }
        *current = match step {
            Step::Mesa => StartupStep::Mesa,
            Step::Fsr4 => StartupStep::Fsr4,
            Step::FsrMfg => StartupStep::FsrMfg,
            Step::RayRegeneration => StartupStep::RayRegeneration,
            Step::Dlss => StartupStep::Dlss,
            Step::Dlssg => StartupStep::Dlssg,
            Step::Xess => StartupStep::Xess,
            Step::Xefg => StartupStep::Xefg,
            Step::ApexNr => StartupStep::ApexNr,
        };
        match step {
            Step::Mesa => mesa::Mesa::of(settings).run(reporter)?,
            Step::Fsr4 => Sdk::fsr4(settings).run(reporter)?,
            Step::RayRegeneration => rr::build(&settings.paths.ray_regeneration(), reporter)?,
            Step::FsrMfg => mfg::build(&settings.paths.fsr4(), reporter)?,
            Step::Xess => Sdk::xess(settings).run(reporter)?,
            Step::Xefg => Sdk::xefg(settings).run(reporter)?,
            Step::ApexNr => sdk::apex(settings, reporter)?,
            Step::Dlss => nvidia::dlss(&dlss_files(settings), reporter)?,
            Step::Dlssg => nvidia::dlssg(&settings.paths.dlssg(), reporter)?,
        }
        if step != Step::Mesa && !step.installed(settings) {
            return Err(Failure::Build(format!("{} is damaged: its checksum is wrong", step.title())));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Current,
    Stale,
    Missing,
    Unused,
}

#[derive(Debug, Clone)]
pub struct Status {
    pub step: Step,
    pub state: State,
    pub place: PathBuf,
}

pub fn status(settings: &Settings, driver: &Driver) -> [Status; Step::ALL.len()] {
    let mesa = mesa::Mesa::of(settings);
    let ours = driver.icd.as_deref() == Some(settings.paths.radv_icd().as_path());
    let radv = match mesa.installed() {
        mesa::Installed::Current => State::Current,
        mesa::Installed::Stale | mesa::Installed::Broken { .. } => State::Stale,
        mesa::Installed::Missing if ours => State::Missing,
        mesa::Installed::Missing => State::Unused,
    };
    let graphics = |step: Step, place| {
        let state = if step.installed(settings) {
            State::Current
        } else if step.wanted(settings) {
            State::Missing
        } else {
            State::Unused
        };
        Status { step, state, place }
    };
    [
        Status {
            step: Step::Mesa,
            state: radv,
            place: mesa.place().to_path_buf(),
        },
        graphics(Step::Fsr4, settings.paths.fsr4()),
        graphics(Step::FsrMfg, settings.paths.fsr4()),
        graphics(Step::RayRegeneration, settings.paths.ray_regeneration()),
        graphics(Step::Dlss, settings.paths.dlss()),
        graphics(Step::Dlssg, settings.paths.dlssg()),
        graphics(Step::Xess, settings.paths.xess()),
        graphics(Step::Xefg, settings.paths.xefg()),
        graphics(Step::ApexNr, settings.paths.apex_nr()),
    ]
}

pub fn run(args: Args) -> ExitCode {
    match setup(&args, &Reporter::new(false)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("jaxe: {failure}");
            ExitCode::from(failure.code())
        }
    }
}
