//! Starting the game and following it: `Start-Game` and what belongs to it.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::install::Install;
use crate::launch::Run;
use crate::process;
use crate::settings::Settings;
use crate::ui::{Done, Ui};

/// The game this launcher started or found running.
#[derive(Default)]
pub struct Game {}

impl Game {
    pub fn running(&self) -> bool {
        process::engine_running()
    }
}

/// How `Start-Game` is asked to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct How {
    pub run: Run,
    /// `-Review`: shows what starts and asks first.
    pub review: bool,
    /// `-Replay`: with the settings of the last Play.
    pub replay: bool,
    /// `-TuneInput`: the file with the scripted input.
    pub input: Option<PathBuf>,
}

impl How {
    pub fn new(run: Run) -> Self {
        Self {
            run,
            review: false,
            replay: false,
            input: None,
        }
    }
}

/// A started engine.
pub struct Started {
    pub child: std::process::Child,
    /// `run-<stamp>.log.err`.
    pub log: PathBuf,
    /// The folder a benchmark writes to, `$benchDir`.
    pub bench: Option<PathBuf>,
}

/// `Start-Game`, with the settings given, which need not be the saved ones. `None` when the player chose not to start.
/// Play goes through the action `start.play`; Tune and the benchmark call this and keep the child themselves.
pub fn start(_: &Arc<Ctx>, _: &dyn Ui, _: &Settings, _: &How) -> Done<Option<Started>> {
    Ok(None)
}

/// `Test-Ready`: the engine and the game are there, and nothing runs or the player agreed to end it.
pub fn ready(_: &Ctx, _: &dyn Ui, _: &Settings) -> Done<bool> {
    Ok(false)
}

/// `Select-PlayEngine`. `run`: a benchmark always takes the newest.
pub fn select_engine(install: &Install, _: &Hardware, _: &Settings, _: Run) -> PathBuf {
    install.engine()
}

/// `Use-Engine`: downloads the RX 6000 engine when these settings need it, and says which one to run.
pub fn use_engine(
    ctx: &Ctx,
    _: &dyn Ui,
    hardware: &Hardware,
    settings: &Settings,
    run: Run,
) -> Done<PathBuf> {
    Ok(select_engine(&ctx.install, hardware, settings, run))
}

/// `Sync-FromGame`: takes over what was changed in the game's own menu.
pub fn sync_from_game(_: &Ctx) {}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
