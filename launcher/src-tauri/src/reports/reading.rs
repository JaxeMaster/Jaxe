//! What an assistant may read of this install: no more than a report may have.

use std::io;
use std::time::SystemTime;

use super::bundle::{is_run, newest};
use super::diagnosis;
use super::logs::{run_end, tail, without_colours};
use super::private::Shield;
use crate::ctx::Ctx;
use crate::store::SaveError;
use crate::text::Text;

/// How much of a log's end is read, in letters.
const READ: usize = 1_000_000;

/// Takes out what a report hides, and the tester's own values wherever they are: a report has them only in fields, whose
/// names give them away.
pub struct Reading(Shield);

impl Reading {
    /// Without the tester's own values nobody knows what to hide, so there is nothing to read then.
    pub fn of(ctx: &Ctx) -> Result<Self, SaveError> {
        let own = ctx.store.private(&["TesterKey", "TesterName"])?;
        Ok(Self(Shield::here().hiding(&own)))
    }

    pub fn text(&self, text: &str) -> String {
        self.0.text(text)
    }

    /// The newest run's log, `None` without one.
    pub fn last_run(&self, ctx: &Ctx) -> io::Result<Option<Run>> {
        let Some(run) = newest(&ctx.install.logs(), is_run).into_iter().next() else {
            return Ok(None);
        };
        let text = tail(&run.path, READ, false, &self.0)?;
        let end = run_end(&run.path);
        Ok(Some(Run {
            name: run.name,
            changed: run.changed,
            text: without_colours(&text),
            diagnosis: diagnosis(&end.tail.unwrap_or_default(), &end.start),
        }))
    }
}

/// A run's log as it may be read.
pub struct Run {
    pub name: String,
    pub changed: SystemTime,
    /// The end of the log, or all of a short one.
    pub text: String,
    /// What the launcher makes of it.
    pub diagnosis: Vec<Text>,
}
