//! The Fixes page: known problems with settings that help, and flicker protection.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::launch::{Plan, Run};
use crate::settings::Settings;

/// `Set-FlickerPlan`: applies the flicker test or fix to the plan, and returns its line for the log.
pub fn apply_flicker_plan(
    _: &Ctx,
    _: &Hardware,
    _: &Settings,
    _: &mut Plan,
    _: Run,
) -> Option<String> {
    None
}

/// A start with that line in its log was made: a test only lasts for one.
pub fn flicker_started(_: &Ctx, _line: &str) {}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
