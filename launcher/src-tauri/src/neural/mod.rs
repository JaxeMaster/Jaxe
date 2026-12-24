//! Neural rendering and the frame generation of others: OptiScaler, XeSS, ANR, AMD-NR and native Mochi.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::launch::{Plan, Run};
use crate::settings::Settings;
use crate::ui::{Done, Ui};

/// The part of `Start-Game` from `$needXess` to the native Mochi: updates and downloads the packages this plan needs,
/// asks about them, sets their files up beside the engine, and changes the plan where one is missing. Also cleans up
/// what an earlier plan left there. `Err(Stop::Cancelled)` when nothing should start.
pub fn prepare(_: &Arc<Ctx>, _: &dyn Ui, _: &Hardware, _: &Settings, _: &mut Plan, _: Run) -> Done {
    Ok(())
}

/// `Resolve-AmdNrQuick`: the settings with the picks of the quick neural setup filled in.
pub fn resolve_quick(settings: &Settings, _: &Hardware) -> Settings {
    settings.clone()
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
