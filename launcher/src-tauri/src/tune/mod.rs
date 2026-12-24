//! Tune and the benchmark.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::ui::{Done, Ui};

/// `Invoke-Tune` for a frame rate. `asked`: the player already agreed, as with `-Tune`. Returns the report.
pub fn tune(_: &Arc<Ctx>, _: &dyn Ui, _target: u32, _asked: bool) -> Done<String> {
    Ok(String::new())
}

/// `Start-Benchmark`.
pub fn benchmark(_: &Arc<Ctx>, _: &dyn Ui) -> Done {
    Ok(())
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
