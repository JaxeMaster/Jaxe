//! New versions: checking, choosing, installing, the release notes.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::ui::{Done, Ui};

/// `Check-Update -BeforePlay`: whether the game should start now.
pub fn check_before_play(_: &Arc<Ctx>, _: &dyn Ui) -> Done<bool> {
    Ok(true)
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
