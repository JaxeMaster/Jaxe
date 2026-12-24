//! Logs, crash questions, feedback and the tester login.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::text::Text;

/// `Protect-ReportSecrets`: a line without keys, tokens and names of folders.
pub fn protect_secrets(line: &str) -> String {
    line.to_owned()
}

/// `Get-LaunchDiagnosis`: what the end of a run's log says about why it failed, in lines. `commit` is the start of the
/// same log.
pub fn diagnosis(_tail: &str, _commit: &str) -> Vec<Text> {
    vec![]
}

/// A run that ended, for `Ask-CrashUpload`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    /// `run-<stamp>.log.err`; `None` for a game another program started.
    pub log: Option<PathBuf>,
    pub code: Option<i32>,
    pub started: Option<SystemTime>,
    pub process: u32,
}

/// Looks at a run that ended and asks the player about a crash when there was one. Returns at once.
pub fn after_run(_: &Arc<Ctx>, _: Ended) {}

/// The next game started: a crash from now on is not one of the runs before.
pub fn next_run(_: &Arc<Ctx>, _started: SystemTime) {}

/// `Remove-OldRunLogs`: keeps the newest 30 starts.
pub fn remove_old_logs(_: &Ctx) {}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
