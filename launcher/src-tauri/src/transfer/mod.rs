//! Settings in and out: export, import, bindings, the portable profile, reset, the desktop shortcut.

use std::path::Path;
use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::settings::Settings;

/// `Write-LauncherSettings`: the settings for a file that others may see, without private keys and paths.
pub fn write_settings(_: &Settings, _: &Path) -> std::io::Result<()> {
    Ok(())
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
