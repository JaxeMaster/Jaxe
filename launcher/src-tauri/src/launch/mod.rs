//! What a launch uses: `Get-Launch` and the rules before it.

mod adaptive;
pub(crate) mod anr;
pub mod engine;
pub mod intel;
pub mod links;
pub mod policy;
pub mod profile;

mod cpu;
mod facts;
mod hardware_support;
mod legacy;
mod picture;
mod plan;
mod preview;
mod summary;
mod switches;

use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::Arc;
use std::{fs, io};

use serde_json::{Value, json};

use crate::actions::{Refusal, Reply, reply};
use crate::ctx::Ctx;
use crate::files;
use crate::hardware::{Hardware, Screen};
use crate::pairs::Pairs;
use crate::settings::Settings;

pub use links::set_frame_gen_key;
pub use preview::{dry_run_in, dry_run_lines, preview_lines};

/// What the plan is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    /// To show: `Get-Launch $hw $s`.
    Preview,
    /// To play: `-ForGame`.
    Play,
    /// A step of Tune.
    Tune,
    /// The benchmark. `custom`: with settings of the tester's own, `_Bench` is `custom` and not `1`.
    Bench { custom: bool },
}

impl Run {
    /// `$s.Contains('_Bench')`.
    pub fn is_bench(self) -> bool {
        matches!(self, Self::Bench { .. })
    }
}

/// Whether the mod menus could be set up; `None` for a plan that is only shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Menus {
    pub vise: bool,
    pub kerosene: bool,
}

/// `$l.Opti`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opti {
    /// Frame generator or selected custom FSR provider.
    pub mode: String,
    /// Frame multiplier, or the provider quality index when using NoExcuse-SR.
    pub count: u32,
    pub upscaler: String,
    pub fsr31: bool,
}

/// What a benchmark run finds out about the CPU balancing.
#[derive(Clone, Debug, PartialEq)]
pub struct CpuTrial {
    /// The engine, the PC and the policy it is about.
    pub key: String,
    /// The average and the lows of the run with balancing, for the second run to compare with.
    pub first: Option<(f64, f64)>,
}

/// Where a benchmark run writes to, and what `bench-watch.ps1` has to do.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchRun {
    /// `$benchDir`.
    pub dir: PathBuf,
    /// Not the standard lap, also because of a route of the tester's own (`next-route.txt`).
    pub custom: bool,
    pub trial: Option<CpuTrial>,
}

impl BenchRun {
    /// Makes the folder, with `cpu-trial.json` when the run decides about the CPU balancing. `Get-Launch` does this
    /// itself; here a plan changes nothing, so whoever starts the benchmark does it first.
    pub fn prepare(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let Some(trial) = &self.trial else {
            return Ok(());
        };
        let mut text = json!({ "Key": trial.key });
        if let Some((fps, low)) = trial.first {
            text["Fps"] = json!(fps);
            text["Low"] = json!(low);
        }
        files::write_whole(
            &self.dir.join("cpu-trial.json"),
            format!("\u{feff}{text:#}\r\n").as_bytes(),
        )
    }
}

/// `$l`, what `Get-Launch` returns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The engine's switches, `$l.Env`.
    pub env: Pairs,
    /// The engine's arguments, `$l.Cmd`.
    pub cmd: Vec<String>,
    /// The game's own settings, `$l.Game`.
    pub game: Pairs,
    /// In English, as in `jaxe.ps1`; it is also written to the log.
    pub summary: String,
    pub opti: Option<Opti>,
    /// `$l.AmdNr`: its fields by their PowerShell names (`Proxy`, `FgMode`, `Count`, `Runtime`, ...), as text. A
    /// `$true` is `True`, a `$null` is missing.
    pub amdnr: Option<Pairs>,
    pub release: String,
    pub first_dred: bool,
    pub capture_once: bool,
    pub cpu_policy: String,
    pub flicker_engine: String,
    pub nvidia_mesh_available: bool,
    pub lighting_available: bool,
    pub lighting_default: bool,
    pub lighting_conflicts: Vec<String>,
    /// For a benchmark. Call its `prepare` before the start.
    pub bench: Option<BenchRun>,
    pub suited: Suited,
}

/// What the choice *Profile* stands for on the rows of the picture, whatever they are set to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Suited {
    pub console: &'static str,
    pub resolution: &'static str,
    /// `Monitor` is no choice of the row: the engine takes a scale that fits the monitor.
    pub quality: &'static str,
    pub upscaler: &'static str,
    pub rate: &'static str,
    /// The console that runs, whose own values the game keeps where the profile has none.
    pub runs: String,
}

/// What a plan reads of the PC beside its hardware.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surroundings {
    /// The primary monitor's size.
    pub screen: Screen,
    /// `Test-WindowsHdr`: HDR is on in Windows.
    pub hdr: bool,
    /// `RUST_LOG` is set: logging was asked for.
    pub rust_log: bool,
    /// `$updatedHardware`: with the adapter the engine named, while the plan is for the one the Classic rules use.
    pub adapter: Option<Hardware>,
}

fn surroundings(ctx: &Ctx, settings: &Settings) -> Surroundings {
    let classic = settings.is("ProfileRules", "Classic");
    Surroundings {
        screen: ctx.machine.screen(),
        hdr: ctx.machine.hdr(),
        rust_log: std::env::var_os("RUST_LOG").is_some_and(|filter| !filter.is_empty()),
        adapter: classic.then(|| (*ctx.machine.get()).clone()),
    }
}

/// `Get-Launch`. Reads files of the install, changes nothing.
pub fn plan(
    ctx: &Ctx,
    hardware: &Hardware,
    settings: &Settings,
    run: Run,
    menus: Option<Menus>,
) -> Plan {
    plan_in(
        ctx,
        hardware,
        settings,
        run,
        menus,
        &surroundings(ctx, settings),
    )
}

/// `plan` for a PC whose monitor and Windows are as given.
pub fn plan_in(
    ctx: &Ctx,
    hardware: &Hardware,
    settings: &Settings,
    run: Run,
    menus: Option<Menus>,
    around: &Surroundings,
) -> Plan {
    plan::plan(ctx, hardware, settings, run, menus, around)
}

/// The plan for the settings as they are, to show.
pub fn preview(ctx: &Ctx) -> Plan {
    let settings = ctx.settings();
    plan(
        ctx,
        &ctx.machine.for_rules(&settings),
        &settings,
        Run::Preview,
        None,
    )
}

/// A truth value as PowerShell writes it.
fn boolean(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// 32 random hexadecimal digits, for the name of a new folder: `[guid]::NewGuid().ToString('N')`.
fn new_id() -> String {
    let [a, b] = [(); 2].map(|()| RandomState::new().hash_one(std::process::id()));
    format!("{a:016x}{b:016x}")
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(ctx: &Arc<Ctx>) {
    ctx.fact("launch", &facts::read(ctx));
}

pub fn action(ctx: &Arc<Ctx>, name: &str, _: Value) -> Reply {
    match name {
        // `Copy Launch Info`: the window puts it on the clipboard.
        "info" => reply(preview::launch_info(ctx)),
        _ => Err(Refusal::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn legacy_memory_choices_respect_the_adapter_and_manual_switches() {
        let test = testing::ctx("legacy-plan");
        let card = Hardware {
            gpu: "NVIDIA GeForce RTX 3050".into(),
            vram_gb: 4,
            ..Default::default()
        };
        let mut s = test.settings();
        s.set("Console", "Profile");
        s.set("LegacyGpu", "Experimental");
        let preview = |s| {
            plan_in(
                &test.ctx,
                &card,
                s,
                Run::Preview,
                None,
                &Surroundings::default(),
            )
        };
        let plan = preview(&s);
        assert_eq!(plan.suited.console, "Series S");
        assert_eq!(plan.env.text("JAXE_NVIDIA_4GB"), "1");
        assert_eq!(plan.suited.rate, "30");
        s.set("Extra", "JAXE_LEGACY_GPU=off");
        let off = preview(&s);
        assert_eq!(off.suited.console, "Series X");
        assert!(!off.env.contains("JAXE_NVIDIA_4GB"));
        assert_eq!(s.get("LegacyGpu"), "Experimental");
    }

    #[test]
    fn offline_noexcuse_selection_requires_a_supported_card_and_leaves_the_ui_choice_alone() {
        let test = testing::ctx("noexcuse-plan");
        let card = Hardware {
            gpu: "AMD Radeon RX 7900 XT".into(),
            is_amd: true,
            generation: crate::hardware::Gen::Rdna3,
            ..Default::default()
        };
        let mut settings = test.settings();
        settings.set("Upscaler", "NoExcuse-SR");
        settings.set("Console", "Series X");
        settings.set("FrameGen", "Off");
        settings.set("AmdNrEnabled", "Off");
        settings.set("NoExcuseMode", "Performance");
        let preview = |s| {
            plan_in(
                &test.ctx,
                &card,
                s,
                Run::Preview,
                None,
                &Surroundings::default(),
            )
        };
        let plan = preview(&settings);
        let selected = plan.opti.as_ref().unwrap();
        assert_eq!(selected.mode, "noexcuse");
        assert_eq!(selected.count, 2);
        assert_eq!(settings.get("Upscaler"), "NoExcuse-SR");
        settings.set("Multiplayer", "On");
        assert!(preview(&settings).opti.is_none());
    }

    #[test]
    fn generic_launch_uses_other_until_disabled() {
        let test = testing::ctx("generic-launch");
        let card = Hardware {
            generation: crate::hardware::Gen::Rdna3,
            ..Default::default()
        };
        let mut settings = test.settings();
        settings.set("Profile", "RX 7000");
        for (flag, shown) in [("On", "Other"), ("Off", "RX 7000")] {
            settings.set("GenericProfile", flag);
            let plan = plan_in(
                &test.ctx,
                &card,
                &settings,
                Run::Preview,
                None,
                &Surroundings::default(),
            );
            assert_eq!(plan.env.text("JAXE_GPU_PROFILE_SHOWN"), shown);
        }
    }

    #[test]
    fn play_computes_hardware_support_after_advanced_switches() {
        let test = testing::ctx("support-plan");
        let mut settings = test.settings();
        let card = Hardware {
            ram_gb: 16,
            ..Default::default()
        };
        let preview = |s: &Settings| {
            plan_in(
                &test.ctx,
                &card,
                s,
                Run::Preview,
                None,
                &Surroundings::default(),
            )
        };
        settings.set("SupportPack", "Custom");
        settings.set("PackRam", "On");
        settings.set("FastSimulation", "Work batches");
        settings.set("Extra", "JAXE_SUPPORT_PACK=textures");
        let selected = preview(&settings);
        assert_eq!(selected.env.text("JAXE_SUPPORT_PACK"), "ram");
        assert_eq!(selected.env.text("JAXE_FAST_SIM"), "jobs");
        settings.set("Extra", "JAXE_MIP_READ_POOL=0;JAXE_FAST_SIM=0");
        let manual = preview(&settings);
        assert!(!manual.env.contains("JAXE_SUPPORT_PACK"));
        assert_eq!(manual.env.text("JAXE_FAST_SIM"), "0");
        settings.set("Extra", "JAXE_SUPPORT_PACK=ram");
        settings.set("SupportPack", "Off");
        assert!(!preview(&settings).env.contains("JAXE_SUPPORT_PACK"));
    }

    fn trial(first: Option<(f64, f64)>) -> Option<CpuTrial> {
        let key = "cpu-v4|Ryzen".to_owned();
        Some(CpuTrial { key, first })
    }

    #[test]
    fn a_benchmark_gets_its_folder_and_what_it_compares() {
        let test = testing::ctx("launch-bench");
        let run = |name: &str, trial| BenchRun {
            dir: test.dir().join("jaxe/bench").join(name),
            custom: false,
            trial,
        };
        let read = |bench: &BenchRun| -> Value {
            let text = fs::read_to_string(bench.dir.join("cpu-trial.json")).unwrap();
            serde_json::from_str(text.strip_prefix('\u{feff}').unwrap()).unwrap()
        };
        let first = run("a", trial(None));
        first.prepare().unwrap();
        assert_eq!(read(&first), json!({ "Key": "cpu-v4|Ryzen" }));
        let second = run("b", trial(Some((61.5, 44.0))));
        second.prepare().unwrap();
        assert_eq!(
            read(&second),
            json!({ "Key": "cpu-v4|Ryzen", "Fps": 61.5, "Low": 44.0 })
        );
        let plain = run("c", None);
        plain.prepare().unwrap();
        assert!(plain.dir.is_dir() && !plain.dir.join("cpu-trial.json").exists());
    }

    #[test]
    fn a_benchmark_whose_folder_cannot_be_made_says_so() {
        let test = testing::ctx("launch-bench-blocked");
        test.file("jaxe/bench", "a file where the folder should be");
        let dir = test.dir().join("jaxe/bench/run");
        let bench = BenchRun {
            dir,
            custom: false,
            trial: trial(None),
        };
        assert!(bench.prepare().is_err());
    }

    #[test]
    fn only_the_known_action_answers() {
        let test = testing::ctx("launch-action");
        let text = action(&test.ctx, "info", Value::Null).unwrap();
        assert!(text.as_str().unwrap().starts_with("jaxe launch info"));
        assert!(matches!(
            action(&test.ctx, "stock", Value::Null),
            Err(Refusal::Unknown)
        ));
    }

    #[test]
    fn a_change_of_the_settings_changes_the_dock_at_once() {
        let test = testing::ctx("launch-dock");
        refresh(&test.ctx);
        let summary = |test: &testing::Test| {
            test.facts()["launch"]["summary"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert!(summary(&test).contains("60 fps"), "{}", summary(&test));
        test.ctx.change(&[("FrameRate", "Uncapped")]).unwrap();
        let started = std::time::Instant::now();
        refresh(&test.ctx);
        let took = started.elapsed();
        assert!(
            summary(&test).contains("Uncapped fps"),
            "{}",
            summary(&test)
        );
        // Milliseconds in truth; this only notices something slow that slipped in.
        assert!(took.as_millis() < 500, "{took:?}");
    }
}
