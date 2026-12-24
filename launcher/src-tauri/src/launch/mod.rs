//! What a launch uses: `Get-Launch` and the rules before it.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::pairs::Pairs;
use crate::settings::Settings;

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
    /// `xefg` or `anr`.
    pub mode: String,
    pub count: u32,
    pub upscaler: String,
    pub fsr31: bool,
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
}

/// `Get-Launch`. Reads files of the install, changes nothing.
pub fn plan(_: &Ctx, _: &Hardware, _: &Settings, _: Run, _: Option<Menus>) -> Plan {
    Plan::default()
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

/// `Set-FrameGenKey`: the game's own setting for the frame generation the plan ended up with.
pub fn set_frame_gen_key(_: &mut Plan) {}

/// `Get-LaunchPreview` for what is about to start: `plan` with its environment complete, and the engine's arguments.
pub fn preview_lines(
    _: &Ctx,
    _: &Hardware,
    _: &Settings,
    _: &Plan,
    _engine: &std::path::Path,
    _arguments: &[String],
) -> Vec<String> {
    vec![]
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
