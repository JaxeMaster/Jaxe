//! The Fixes page: known problems with settings that help, and flicker protection.

mod flicker;
mod list;
mod session;
mod shader_heap;
mod switches;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread;

use serde::Deserialize;
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::job;
use crate::launch::{self, Plan, Run};
use crate::schema::{Fix, schema};
use crate::settings::Settings;
use crate::start;
use crate::store::SaveError;
use crate::text;
use crate::ui::Ui;
use session::Session;

/// What is remembered for as long as the launcher runs.
#[derive(Default)]
struct Memory {
    /// `$script:flickerTrial`: the test the player asked for, by its key. Only the next game gets it.
    trial: Option<String>,
    /// The newest log, and what is in it.
    last: Option<(session::Log, Option<Session>)>,
    /// A thread reads the newest log.
    reading: bool,
    /// What the NVIDIA driver last said about its shader heap, and whether a thread asks it now.
    heap: Option<(shader_heap::Reading, shader_heap::Stamp)>,
    heap_asked: bool,
}

fn memory<T>(ctx: &Ctx, use_it: impl FnOnce(&mut Memory) -> T) -> T {
    static ALL: LazyLock<Mutex<HashMap<PathBuf, Memory>>> = LazyLock::new(Mutex::default);
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    use_it(all.entry(ctx.install.root.clone()).or_default())
}

/// `Set-FlickerPlan`: applies the flicker test or fix to the plan, and returns its line for the log. Only a game the
/// player starts gets it: a benchmark or a step of Tune would measure something else, and use up the test. The caller
/// leaves out retries, replays and the test starts of the command line.
pub fn apply_flicker_plan(
    ctx: &Ctx,
    hardware: &Hardware,
    settings: &Settings,
    plan: &mut Plan,
    run: Run,
) -> Option<String> {
    if run != Run::Play {
        return None;
    }
    let trial = memory(ctx, |m| m.trial.clone());
    let test = flicker::test(hardware, settings, plan, trial.as_deref());
    flicker::apply(test.as_ref(), plan)
}

/// A start with that line in its log was made: a test only lasts for one. Starts that are no game have no line.
pub fn flicker_started(ctx: &Ctx, line: &str) {
    if line.to_ascii_lowercase().ends_with(" trial") {
        memory(ctx, |m| m.trial = None);
        ctx.touch();
    }
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(ctx: &Arc<Ctx>) {
    look(ctx);
    shader_heap::refresh(ctx);
}

/// The fixes as they are now, for an assistant: without a question to the NVIDIA driver, which starts `jaxe.exe`.
pub fn look(ctx: &Arc<Ctx>) {
    publish(ctx);
    read_log(ctx);
}

pub use shader_heap::offer_after_crash as offer_shader_heap;

/// The settings, the hardware they are for and the plan of the next start, all of the same moment.
struct Moment {
    settings: Settings,
    hardware: Hardware,
    plan: Plan,
}

impl Moment {
    fn now(ctx: &Ctx) -> Self {
        let settings = ctx.settings();
        let hardware = ctx.machine.for_rules(&settings);
        let plan = launch::plan(ctx, &hardware, &settings, Run::Preview, None);
        Self {
            settings,
            hardware,
            plan,
        }
    }

    fn test(&self, ctx: &Ctx) -> Option<flicker::Test> {
        let trial = memory(ctx, |m| m.trial.clone());
        flicker::test(&self.hardware, &self.settings, &self.plan, trial.as_deref())
    }
}

/// `$script:flickerSession`, which says nothing while a game runs.
fn last_session(ctx: &Ctx) -> Option<Session> {
    let last = memory(ctx, |m| m.last.clone());
    last.and_then(|(_, session)| session)
        .filter(|_| !ctx.game.running())
}

/// Tells the window about the fixes and the flicker card.
fn publish(ctx: &Ctx) {
    // One at a time, so that the settings of an earlier moment are never told after those of a later one.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Moment::now(ctx);
    let relay = std::env::var("LARP_ASTRA_RETICLE_RELAY").unwrap_or_default();
    let engine = start::select_engine(&ctx.install, &now.hardware, &now.settings, Run::Preview);
    let list = list::list(&list::Now {
        settings: &now.settings,
        hardware: &now.hardware,
        plan: &now.plan,
        old_engine: engine == ctx.install.rx6000_engine(),
        relay: &relay,
    });
    ctx.fact("fixes", &list);
    let (test, last) = (now.test(ctx), last_session(ctx));
    let card = flicker::card(
        &now.hardware,
        &now.settings,
        &now.plan,
        test.as_ref(),
        last.as_ref(),
    );
    ctx.fact("flicker", &card);
}

/// Reads the log of the last game when it is another one than before. It can be large, so on a thread of its own.
fn read_log(ctx: &Arc<Ctx>) {
    // The log grows while the game runs, and is only looked at after it.
    if ctx.game.running() {
        return;
    }
    let newest = session::newest(&ctx.install.logs());
    let start = memory(ctx, |m| {
        let known = m.last.as_ref().map(|(log, _)| log);
        let start = known != newest.as_ref() && !m.reading;
        m.reading |= start;
        start
    });
    if !start {
        return;
    }
    let ctx = ctx.clone();
    thread::spawn(move || {
        let last = newest.map(|log| {
            let session = session::read(&log);
            (log, session)
        });
        memory(&ctx, |m| {
            m.last = last;
            m.reading = false;
        });
        publish(&ctx);
    });
}

#[derive(Deserialize)]
struct Which {
    key: String,
}

#[derive(Deserialize)]
struct Pick {
    choice: flicker::Choice,
    /// The test the card showed.
    key: Option<String>,
}

#[derive(Deserialize)]
struct Heap {
    act: shader_heap::Act,
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    let said = match name {
        "apply" | "reset" => {
            let fix = fix(value)?;
            let now = Moment::now(ctx);
            let edit = if name == "apply" {
                list::apply(fix, &now.settings, &now.plan)
            } else {
                list::reset(fix, &now.settings)
            };
            save(ctx, &edit.changes)?;
            edit.said
        }
        "flicker" => {
            let Pick { choice, key } = input(value)?;
            start::sync_from_game(ctx);
            let now = Moment::now(ctx);
            let (test, last) = (now.test(ctx), last_session(ctx));
            let outcome = flicker::choose(
                choice,
                key.as_deref(),
                &now.settings,
                test.as_ref(),
                last.as_ref(),
            );
            save(ctx, &outcome.changes)?;
            if let Some(trial) = outcome.trial {
                memory(ctx, |m| m.trial = trial);
            }
            None
        }
        "heap" => {
            let Heap { act } = input(value)?;
            let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| shader_heap::job(ctx, act, ui);
            return Ok(job::start(ctx, "fixes.heap", work)?.into());
        }
        "heapCheck" => {
            shader_heap::check(ctx);
            return reply(());
        }
        _ => return Err(Refusal::Unknown),
    };
    publish(ctx);
    reply(said)
}

fn fix(value: Value) -> Result<&'static Fix, Refusal> {
    let Which { key } = input(value)?;
    let fix = schema().fixes.iter().find(|fix| fix.key == key);
    fix.ok_or(Refusal::Unknown)
}

fn save(ctx: &Ctx, changes: &[(&str, String)]) -> Result<(), Refusal> {
    if changes.is_empty() {
        return Ok(());
    }
    let changes: Vec<_> = changes.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let why = match ctx.change(&changes) {
        Ok(_) => return Ok(()),
        Err(SaveError::Missing) => text!("app.missing"),
        Err(SaveError::Busy) => text!("app.saveBusy"),
        Err(SaveError::Refused) => text!("app.saveRefused"),
        Err(SaveError::Failed) => text!("app.saveFailed"),
    };
    Err(Refusal::Failed { lines: vec![why] })
}
