//! After a run: whether it crashed, and the questions about it. A thread of its own looks, waits for logs and for other
//! jobs; only the questions and the upload are a job.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::SystemTime;

use super::headline::Session;
use super::look::{Check, Crash, Look, look};
use super::relay::{About, LOGIN_ENDED, result_text};
use super::save::save;
use super::{Ended, given_up, say, send};
use crate::ctx::Ctx;
use crate::hardware::Gen;
use crate::job;
use crate::play::presence;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Question, Ui};

const DEFER: &str = "defer: game running, closing or no GUI";

#[derive(Default)]
struct Queue {
    next: u64,
    /// The oldest first.
    waiting: VecDeque<Check>,
    /// A thread works through them.
    working: bool,
}

#[derive(Default)]
pub struct Checks {
    queue: Mutex<Queue>,
    /// There is a window to ask in. Without one (`-NoGui`) the next start of the launcher looks.
    asking: AtomicBool,
}

impl Checks {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `Write-CrashDecision`: why the player was asked or not. No paths, texts of logs or keys.
fn note(ctx: &Ctx, reason: &str) {
    let file = ctx.install.logs().join("launcher").join("crash-prompt.log");
    let write = || {
        fs::create_dir_all(file.parent().unwrap_or(&file))?;
        let full = fs::metadata(&file).is_ok_and(|meta| meta.len() > 64 << 10);
        let mut log = OpenOptions::new()
            .create(true)
            .write(true)
            .append(!full)
            .truncate(full)
            .open(&file)?;
        let now = chrono::Utc::now();
        let ticks = now.timestamp_subsec_nanos() / 100;
        let time = now.format("%Y-%m-%dT%H:%M:%S");
        // Whole at once, for whoever reads it meanwhile.
        log.write_all(format!("{time}.{ticks:07}Z {reason}\r\n").as_bytes())
    };
    // The note is a help for reports, not worth a message.
    let _: std::io::Result<()> = write();
}

/// The part of `Update-GameRunning` for a game that ended.
pub fn ended(ctx: &Arc<Ctx>, ended: Ended) {
    if !ctx.reports.checks.asking.load(Ordering::Relaxed) {
        note(ctx, DEFER);
        return;
    }
    let mut queue = ctx.reports.checks.queue();
    // A game can end before anybody saw that it runs.
    let before = ended.started.unwrap_or_else(SystemTime::now);
    for check in &mut queue.waiting {
        check.session.before.get_or_insert(before);
    }
    let session = Session {
        path: ended.log,
        started: ended.started,
        before: None,
        process: Some(ended.process),
    };
    add(ctx, queue, session, ended.code, false);
}

fn add(
    ctx: &Arc<Ctx>,
    mut queue: MutexGuard<Queue>,
    session: Session,
    code: Option<i32>,
    startup: bool,
) {
    queue.next += 1;
    let id = queue.next;
    queue.waiting.push_back(Check {
        id,
        session,
        code,
        attempts: 0,
        startup,
    });
    if !std::mem::replace(&mut queue.working, true) {
        let ctx = ctx.clone();
        thread::spawn(move || work(&ctx));
    }
}

pub fn next(ctx: &Arc<Ctx>, started: SystemTime) {
    let mut queue = ctx.reports.checks.queue();
    let mut deferred = 0;
    for check in queue
        .waiting
        .iter_mut()
        .filter(|check| check.session.before.is_none())
    {
        check.session.before = Some(started);
        deferred += 1;
    }
    drop(queue);
    for _ in 0..deferred {
        note(ctx, "defer: next game started");
    }
}

/// `Ask-CrashUpload` once when the launcher starts, for a crash it did not see.
pub fn startup(ctx: &Arc<Ctx>) {
    ctx.reports.checks.asking.store(true, Ordering::Relaxed);
    if ctx.game.running() || ctx.jobs.closing() {
        note(ctx, DEFER);
        return;
    }
    let queue = ctx.reports.checks.queue();
    if queue.waiting.is_empty() {
        add(ctx, queue, Session::default(), None, true);
    }
}

/// Works through the queue. Ends with it, or with the launcher.
fn work(ctx: &Arc<Ctx>) {
    let checks = &ctx.reports.checks;
    let pause = || thread::sleep(ctx.reports.outside().pause);
    loop {
        // No question comes over the game or other work. While one waits, the check can still change.
        while !ctx.jobs.closing() && (ctx.game.running() || ctx.jobs.busy()) {
            pause();
        }
        let mut check = {
            let mut queue = checks.queue();
            let first = queue.waiting.front().filter(|_| !ctx.jobs.closing());
            let Some(first) = first else {
                queue.working = false;
                return;
            };
            first.clone()
        };
        check.attempts += 1;
        let done = match look(ctx, &check) {
            Look::Nothing(reason) => {
                note(ctx, &reason);
                true
            }
            Look::Wait(reason) => {
                note(ctx, &reason);
                false
            }
            Look::Crash(crash) => question(ctx, *crash),
        };
        let mut queue = checks.queue();
        if done {
            queue.waiting.retain(|other| other.id != check.id);
        } else if let Some(first) = queue.waiting.front_mut() {
            first.attempts = check.attempts;
            drop(queue);
            pause();
        }
    }
}

/// The questions about a crash, as a job. False when another one is in the way.
fn question(ctx: &Arc<Ctx>, crash: Crash) -> bool {
    let (alive, over) = channel::<()>();
    let started = job::start(ctx, "reports.crash", move |ctx, ui| {
        let _alive = alive;
        ask(ctx, ui, &crash)
    });
    // `alive` is dropped at the end of the job, however it ends.
    started.is_ok_and(|_| {
        let _ = over.recv();
        true
    })
}

/// What the player wants with a crash.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wish {
    Send,
    Save,
    Nothing,
}

/// `Invoke-CrashCheck` from the question on.
pub fn ask(ctx: &Arc<Ctx>, ui: &dyn Ui, crash: &Crash) -> Done<Option<Text>> {
    note(ctx, &crash.reason);
    if !crash.startup {
        presence::crashed(ctx);
    }
    let settings = ctx.settings();
    let capture = crash.gpu
        && crash.diagnosis.is_empty()
        && settings.is("CrashData", "Off")
        && !settings.on("DebugMode");
    let always = settings.is("CrashReports", "Always");
    let wish = if always {
        if !crash.diagnosis.is_empty() {
            say(ui, false, crash.diagnosis.clone());
        }
        Wish::Send
    } else {
        wish(ui, crash, settings.is("CrashReports", "Never"))
    };
    if wish == Wish::Nothing && ctx.jobs.closing() {
        // Closing the launcher is no answer: the next start asks again.
        return Ok(None);
    }
    // `jaxe.ps1` has a check box for this in the question itself.
    if capture && !always && wish != Wish::Nothing {
        let arm = ui.confirm(vec![text!("msg.captureNext"), text!("msg.captureHint")]);
        // Nor is it here, and nothing of the first answer has begun yet.
        ui.check()?;
        if arm {
            capture_next(ctx);
        }
    }
    let done = match wish {
        Wish::Send => deliver(ctx, ui, crash, always),
        Wish::Save => {
            note(ctx, "local save selected");
            save_logs(ctx, ui, crash)
        }
        Wish::Nothing => {
            note(ctx, "dismissed");
            Ok(())
        }
    };
    if done.is_err() && ctx.jobs.closing() {
        // What the launcher cut off by closing is asked about again as well.
        return Ok(None);
    }
    seen(ctx, crash);
    done?;
    if wish != Wish::Nothing && crash.gpu && crash.device_removed && !ui.cancelled() {
        offer_amd_fix(ctx, ui);
        // For an NVIDIA card. It asks the driver first, and says nothing where there is nothing to set.
        crate::fixes::offer_shader_heap(ctx, ui);
    }
    if capture && always {
        ui.toast("E946", text!("msg.gpuCrashTip"));
    }
    Ok(None)
}

/// `never`: the player wants no reports, so only the logs are offered.
fn wish(ui: &dyn Ui, crash: &Crash, never: bool) -> Wish {
    let mut lines = crash.diagnosis.clone();
    let mut buttons = vec![text!("ui.btn.saveLogs"), text!("ui.btn.Cancel")];
    let mut wishes = vec![Wish::Save];
    if never {
        if lines.is_empty() {
            lines.push(text!("reports.crashed"));
        }
        lines.push(text!("reports.askSave"));
    } else {
        lines.push(text!("msg.crashSend"));
        if crash.session.before.is_some() {
            lines.push(text!("reports.earlierGame"));
        }
        lines.extend(
            crash
                .code
                .as_ref()
                .map(|code| text!("reports.exitCode", code)),
        );
        buttons.insert(0, text!("ui.btn.sendReport"));
        wishes.insert(0, Wish::Send);
    }
    let kind = Kind::Question;
    let answer = ui.ask(Question {
        kind,
        lines,
        buttons,
    });
    answer
        .and_then(|i| wishes.get(i).copied())
        .unwrap_or(Wish::Nothing)
}

/// Remembers that this crash was handled.
fn seen(ctx: &Ctx, crash: &Crash) {
    let before: i64 = ctx.settings().get("CrashSeen").trim().parse().unwrap_or(0);
    if crash.ticks > before {
        remember(ctx, "CrashSeen", &crash.ticks.to_string());
    }
}

/// The next game records GPU data.
fn capture_next(ctx: &Ctx) {
    note(ctx, "GPU capture requested for next game");
    remember(ctx, "CrashData", "Next game");
}

fn remember(ctx: &Ctx, key: &str, value: &str) {
    if ctx.change(&[(key, value)]).is_err() {
        note(ctx, "could not persist crash settings");
    }
}

fn save_logs(ctx: &Ctx, ui: &dyn Ui, crash: &Crash) -> Done {
    // Only when another game has started since, or the newest logs are the right ones anyway.
    save(
        ctx,
        ui,
        Some(&crash.session).filter(|session| session.before.is_some()),
    )
}

/// `Send-CrashReport`. `automatic`: the player is only told when it does not work.
fn deliver(ctx: &Ctx, ui: &dyn Ui, crash: &Crash, mut automatic: bool) -> Done {
    loop {
        ui.check()?;
        ui.step(text!("ui.sending"), None);
        let exit = crash.exit.and(crash.code.as_ref());
        let exit = exit.map(|code| format!("Game exited unexpectedly ({code})"));
        let about = About::Crash {
            session: &crash.session,
            exit: exit.as_deref(),
        };
        let result = send(ctx, ui, &about, crash.exit != Some(false));
        let lines = result_text(&result);
        let word = match &result {
            Ok(_) => {
                note(ctx, "delivery accepted");
                // Before the message, which can stay open until the launcher closes.
                seen(ctx, crash);
                if ui.cancelled() {
                    // Too late: it went out.
                    given_up(ui, lines);
                } else if !automatic {
                    say(ui, true, lines);
                }
                return Ok(());
            }
            Err(word) => word.as_str(),
        };
        note(ctx, &format!("delivery failed: {word}"));
        if ui.cancelled() {
            return Err(given_up(ui, lines));
        }
        // Sending again would not help before the limit is over, and without the login it would be a report without the
        // tester's name.
        let refused = matches!(
            word,
            "rate_limited" | "daily_limit" | "bad_tester_key" | LOGIN_ENDED
        );
        let (last, mut buttons) = if refused {
            (text!("msg.crashSaveFailed"), vec![])
        } else {
            (text!("msg.crashRetry"), vec![text!("ui.btn.Retry")])
        };
        let save = buttons.len();
        buttons.extend([text!("ui.btn.saveLogs"), text!("ui.btn.Cancel")]);
        // After a timeout the relay may have the report already: only the player can send it again.
        let answer = ui.ask(Question {
            kind: Kind::Warning,
            lines: lines.into_iter().chain([last]).collect(),
            buttons,
        });
        ui.check()?;
        if answer == Some(save) {
            return save_logs(ctx, ui, crash);
        }
        if refused || answer != Some(0) {
            return Ok(());
        }
        automatic = false;
    }
}

/// The AMD crash fix, for a card that does not have it by itself and whose driver stopped the game.
fn offer_amd_fix(ctx: &Ctx, ui: &dyn Ui) {
    let hardware = ctx.machine.get();
    let offer = hardware.is_amd
        && hardware.generation != Gen::Rdna2
        && ctx.settings().is("CrashFix", "Auto");
    if offer
        && ui.confirm(vec![
            text!("reports.driverStopped"),
            text!("reports.askAmdFix"),
        ])
    {
        let _ = ctx.change(&[("CrashFix", "On (all AMD cards)")]);
    }
}

#[cfg(test)]
#[path = "tests/crash.rs"]
mod tests;
