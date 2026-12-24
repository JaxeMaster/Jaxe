//! Shaders and the pipeline cache: compiling, updating, repairing, moving.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::ui::{Done, Ui};

/// `Initialize-Cache`: makes the cache folder, and brings an older install's cache over once.
pub fn initialize_cache(_: &Ctx, _: &dyn Ui) -> Done {
    Ok(())
}

/// `Start-Compile`: prepares the shaders the engine knows, with progress.
pub fn compile(_: &Arc<Ctx>, _: &dyn Ui) -> Done {
    Ok(())
}

/// Whether the shader compiler this launcher started is running, so nobody takes it for the game: `$compilePid`.
pub fn compiling() -> Option<u32> {
    None
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
