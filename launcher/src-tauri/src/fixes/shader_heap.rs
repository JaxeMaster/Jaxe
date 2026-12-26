//! NVIDIA's shader heap for the game: what `jaxe.exe nv-profile` says about it, and the player's wish to set it or to
//! take that back. `jaxe.ps1` has no such thing; the engine only warns in its log (`advisor.rs`).
//!
//! The idea of offering it in the launcher is in VODKA's launcher (`process.rs`, `pcsetup.rs`, GPL-3.0-or-later),
//! which goes to Windows' administrator question before Play. Here the player is asked first, nothing happens at
//! Play, and the engine does all the work on the driver: `apps/jaxe/src/nvprofile.rs`.

use std::io::{self, Read};
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::memory;
use crate::ctx::Ctx;
use crate::hardware::pagefile::Elevated;
use crate::hardware::rebar::Maker;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Question, Stop, Ui};
use crate::{files, process};

/// The size the launcher sets, in MiB: the one the engine's own advice names (`advisor.nv_heap_fix` in its
/// `locales/en.json`: "jaxe.exe nv-profile --mb 2048").
pub const WANT_MB: u32 = 2048;
/// From here on the engine's `advisor.rs` says nothing, so nothing is offered either.
const ENOUGH_MB: u32 = 1024;
/// `PROFILE` in `nvprofile.rs`: the only profile `--remove` takes away.
const PROFILE: &str = "Jaxe (shader heap)";
/// The engine's own program, which the profile is for.
const ENGINE: &str = "jaxe.exe";
/// How long the question to the driver may take. It answers in well under a second.
const LIMIT: Duration = Duration::from_secs(15);
const PAUSE: Duration = Duration::from_millis(25);
/// How often the wait for the administrator's run looks whether the launcher closes.
const LOOK: Duration = Duration::from_millis(100);

/// What the engine said about the driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// This engine has no `nv-profile`, or there is no engine: nothing is shown.
    Absent,
    /// It could not be read, or the engine said something this launcher does not know.
    Unknown,
    /// The driver's own 512 MiB.
    NotSet { foreign: bool },
    /// `foreign`: `jaxe.exe` is in a profile that is not the launcher's, which `--remove` would leave as it is.
    Set { mb: u32, foreign: bool },
}

/// What the player can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Act {
    Set,
    Remove,
}

/// What can be done about a reading. Only what `--remove` takes back is ever set.
fn acts(reading: Reading) -> Vec<Act> {
    match reading {
        Reading::NotSet { foreign: false } => vec![Act::Set],
        Reading::Set { mb, foreign: false } if mb < ENOUGH_MB => vec![Act::Set, Act::Remove],
        Reading::Set { foreign: false, .. } => vec![Act::Remove],
        _ => vec![],
    }
}

/// What the window gets: a state from a fixed list and a number, never the engine's text.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    /// `notSet`, `set` or `unknown`.
    state: &'static str,
    /// With `set`.
    mb: Option<u32>,
    foreign: bool,
    acts: Vec<Act>,
    want_mb: u32,
}

fn shown(reading: Reading) -> Option<Shown> {
    let (state, mb, foreign) = match reading {
        Reading::Absent => return None,
        Reading::Unknown => ("unknown", None, false),
        Reading::NotSet { foreign } => ("notSet", None, foreign),
        Reading::Set { mb, foreign } => ("set", Some(mb), foreign),
    };
    Some(Shown {
        state,
        mb,
        foreign,
        acts: acts(reading),
        want_mb: WANT_MB,
    })
}

/// What a run of `jaxe.exe nv-profile` left.
#[derive(Debug, Default)]
pub struct Output {
    /// `None` when it did not end by itself.
    pub code: Option<i32>,
    pub text: String,
}

/// The lines of `status` in `nvprofile.rs`, one for each program name.
static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"^(?P<exe>[^\s:"\\/]+\.(?i:exe)): (?:in no profile, shader heap (?P<none>not set \(the driver's 512 MiB\))"#,
        r#"|profile "(?P<profile>.*)", shader heap (?:(?P<unset>not set \(the driver's 512 MiB\))"#,
        r#"|(?P<mb>\d{1,4}) MiB \(0x(?P<bytes>[0-9A-F]{8})\)))$"#,
    ))
    .expect("the line of nv-profile")
});

/// Reads what the engine printed. Whatever is not exactly what `nvprofile.rs` prints is `Unknown`, never "not set":
/// a fix is only offered for a state that was understood.
pub fn read(output: &Output) -> Reading {
    match output.code {
        Some(0) => {}
        // What the engine's command line (clap) answers to a word it does not know: an engine from before `nv-profile`.
        Some(2) => return Reading::Absent,
        _ => return Reading::Unknown,
    }
    let mut found = None;
    for line in output
        .text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let Some(parts) = LINE.captures(line) else {
            return Reading::Unknown;
        };
        let foreign = parts.name("profile").is_some_and(|p| p.as_str() != PROFILE);
        let reading = match (parts.name("mb"), parts.name("bytes")) {
            (Some(mb), Some(bytes)) => {
                let mb: u32 = mb.as_str().parse().unwrap_or(u32::MAX);
                // Both are the same number in the engine: a line where they differ is not its line.
                match u32::from_str_radix(bytes.as_str(), 16) {
                    Ok(bytes) if bytes >> 20 == mb => Reading::Set { mb, foreign },
                    _ => return Reading::Unknown,
                }
            }
            _ => Reading::NotSet { foreign },
        };
        if parts["exe"].eq_ignore_ascii_case(ENGINE) && found.replace(reading).is_some() {
            return Reading::Unknown;
        }
    }
    found.unwrap_or(Reading::Unknown)
}

/// The NVIDIA driver, through the engine.
pub trait Driver {
    fn status(&self) -> Reading;
    /// Runs `jaxe.exe` with these arguments as administrator; `None` when the player said no to Windows.
    fn elevated(&self, arguments: &str) -> io::Result<Option<Box<dyn Elevated>>>;
}

/// The install's engine. Each reading goes on to the window.
struct Engine<'a>(&'a Ctx);

impl Driver for Engine<'_> {
    fn status(&self) -> Reading {
        let engine = self.0.install.engine();
        let stamp = stamp(&engine);
        let reading = if engine.is_file() {
            run(&engine, &|| self.0.jobs.closing()).map_or(Reading::Unknown, |output| read(&output))
        } else {
            Reading::Absent
        };
        memory(self.0, |m| m.heap = Some((reading, stamp)));
        publish(self.0);
        reading
    }

    fn elevated(&self, arguments: &str) -> io::Result<Option<Box<dyn Elevated>>> {
        // No test may bring up Windows' question, or change a driver.
        if cfg!(test) {
            return Err(io::Error::other("not in a test"));
        }
        elevated(&self.0.install.engine(), arguments)
    }
}

/// The engine's file as it is now: another one may know more, or say something else.
pub(super) type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(engine: &Path) -> Stamp {
    let file = std::fs::metadata(engine).ok()?;
    Some((file.modified().ok()?, file.len()))
}

#[cfg(windows)]
fn elevated(engine: &Path, arguments: &str) -> io::Result<Option<Box<dyn Elevated>>> {
    /// Takes the helper out of the launcher's list when it is let go.
    struct Helper {
        process: crate::hardware::read::Process,
        id: u32,
        /// Kept when Windows did not tell the number: then no new program counts for as long as this one runs.
        _unnamed: Option<process::Expected>,
    }

    impl Elevated for Helper {
        fn wait(&mut self, limit: Duration) -> Option<u32> {
            self.process.wait(limit)
        }
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            process::helper_ended(self.id);
        }
    }

    // It is called jaxe.exe like the game, and must not be taken for it from its first moment on.
    let expected = process::expect_helper();
    let Some(process) = crate::hardware::read::elevate(engine, arguments)? else {
        return Ok(None);
    };
    let id = process.id();
    let unnamed = if id == 0 {
        Some(expected)
    } else {
        expected.started(id);
        None
    };
    Ok(Some(Box::new(Helper {
        process,
        id,
        _unnamed: unnamed,
    })))
}

#[cfg(not(windows))]
fn elevated(_: &Path, _: &str) -> io::Result<Option<Box<dyn Elevated>>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// `jaxe.exe nv-profile`, which only reads. `None` when it could not be started.
fn run(engine: &Path, closing: &dyn Fn() -> bool) -> Option<Output> {
    let mut command = process::hidden(engine);
    command
        .arg("nv-profile")
        .current_dir(engine.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = files::patiently(|| process::start_helper(|| command.spawn())).ok()?;
    // On a thread of its own, as a program that hangs never closes its output.
    let (done, wait) = mpsc::channel();
    let mut output = child.stdout.take();
    thread::spawn(move || {
        let mut bytes = vec![];
        if let Some(output) = &mut output {
            let _ = output.read_to_end(&mut bytes);
        }
        let _ = done.send(bytes);
    });
    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if start.elapsed() < LIMIT && !closing() => thread::sleep(PAUSE),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    // While the `Child` is still kept, so that its number is no other program's.
    process::helper_ended(child.id());
    let bytes = wait
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_default();
    Some(Output {
        code,
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// Whether the card the game uses is NVIDIA's. Only then is the driver asked or anything shown.
fn is_nvidia(ctx: &Ctx) -> bool {
    Maker::of(&ctx.machine.get().gpu) == Maker::Nvidia
}

/// Tells the window. `null`: nothing to show.
fn publish(ctx: &Ctx) {
    let reading = memory(ctx, |m| m.heap).filter(|_| is_nvidia(ctx));
    ctx.fact(
        "shaderHeap",
        &reading.and_then(|(reading, _)| shown(reading)),
    );
}

/// After a change of the settings or the hardware, and after each job: asks the driver once for each engine file,
/// so again after an update, and never without an NVIDIA card.
pub fn refresh(ctx: &Arc<Ctx>) {
    publish(ctx);
    if !is_nvidia(ctx) {
        return;
    }
    let now = stamp(&ctx.install.engine());
    if memory(ctx, |m| m.heap.is_none_or(|(_, asked)| asked != now)) {
        check(ctx);
    }
}

/// Asks the driver again, on a thread of its own. Does nothing while one asks.
pub fn check(ctx: &Arc<Ctx>) {
    if !is_nvidia(ctx) || ctx.jobs.closing() {
        return;
    }
    if memory(ctx, |m| std::mem::replace(&mut m.heap_asked, true)) {
        return;
    }
    let ctx = ctx.clone();
    thread::spawn(move || {
        // Not beside other work, which may be replacing the engine. A job that asks the driver itself tells the
        // window, and the refresh after it comes here again if the engine is another one.
        while ctx.jobs.busy() && !ctx.jobs.closing() {
            thread::sleep(PAUSE);
        }
        if !ctx.jobs.closing() {
            Engine(&ctx).status();
        }
        memory(&ctx, |m| m.heap_asked = false);
    });
}

/// The job behind the buttons of the Fixes page.
pub fn job(ctx: &Arc<Ctx>, act: Act, ui: &dyn Ui) -> Done<Option<Text>> {
    if !is_nvidia(ctx) {
        return Err(text!("fixes.heapChanged").into());
    }
    // The window has the buttons off meanwhile: the game would not notice before its next start.
    if ctx.game.running() {
        return Err(text!("saves.close").into());
    }
    change(&Engine(ctx), act, None, ui, &|| ctx.jobs.closing())
}

/// The same offer after a crash in which the driver stopped the game. Says how it went, as that job has other ends.
pub fn offer_after_crash(ctx: &Arc<Ctx>, ui: &dyn Ui) {
    // Without a window nobody could answer, and the driver is not even asked.
    if !is_nvidia(ctx) || ui.is_console() {
        return;
    }
    let first = text!("reports.driverStopped");
    let outcome = change(&Engine(ctx), Act::Set, Some(first), ui, &|| {
        ctx.jobs.closing()
    });
    tell(outcome, ui);
}

/// How it went. Cancel ends no change the driver is already making, so its outcome is told then too, in a message that
/// needs no answer: a question would be closed at once.
fn tell(outcome: Done<Option<Text>>, ui: &dyn Ui) {
    let (kind, glyph, lines) = match outcome {
        Ok(Some(done)) => (Kind::Info, "E73E", vec![done]),
        Err(Stop::Failed(lines)) => (Kind::Warning, "E7BA", lines),
        Ok(None) | Err(Stop::Cancelled) => return,
    };
    if ui.cancelled() {
        lines.into_iter().for_each(|line| ui.toast(glyph, line));
    } else {
        ui.say(kind, lines);
    }
}

/// The question before anything is changed: what changes, that Windows asks, and how to undo it.
fn question(act: Act, first: Option<Text>) -> Question {
    let lines = match act {
        Act::Set => vec![
            text!("fixes.heapAskSet", &WANT_MB),
            text!("fixes.heapSetWhat", PROFILE),
            text!("fixes.heapAdmin"),
            text!("fixes.heapUndo"),
            text!("fixes.heapEffect"),
        ],
        Act::Remove => vec![
            text!("fixes.heapAskRemove"),
            text!("fixes.heapRemoveWhat", PROFILE),
            text!("fixes.heapAdmin"),
            text!("fixes.heapRedo"),
        ],
    };
    let button = match act {
        Act::Set => text!("fixes.heapSetButton", &WANT_MB),
        Act::Remove => text!("fixes.heapRemoveButton"),
    };
    Question {
        kind: Kind::Question,
        lines: first.into_iter().chain(lines).collect(),
        buttons: vec![button, text!("ui.btn.Cancel")],
    }
}

/// Sets the heap or removes the profile, after the player said yes to the launcher and to Windows. `first`: what the
/// question begins with after a crash, where it comes unasked: then a state that needs nothing is no failure.
/// `closing`: the launcher closes.
pub fn change(
    driver: &dyn Driver,
    act: Act,
    first: Option<Text>,
    ui: &dyn Ui,
    closing: &dyn Fn() -> bool,
) -> Done<Option<Text>> {
    let unasked = first.is_some();
    if !unasked {
        ui.step(text!("fixes.heapReading"), None);
    }
    // Not what the page showed a while ago: the driver as it is now.
    if !acts(driver.status()).contains(&act) {
        return if unasked {
            Ok(None)
        } else {
            Err(text!("fixes.heapChanged").into())
        };
    }
    ui.check()?;
    if ui.ask(question(act, first)) != Some(0) {
        return if unasked {
            Ok(None)
        } else {
            Err(Stop::Cancelled)
        };
    }
    ui.step(text!("fixes.heapAsk"), None);
    // The last moment to give up.
    ui.check()?;
    let arguments = match act {
        Act::Set => format!("nv-profile --mb {WANT_MB}"),
        Act::Remove => "nv-profile --remove".to_owned(),
    };
    let by_hand = || text!("fixes.heapByHand", &format!(r".\{ENGINE} {arguments}"));
    let started = driver.elevated(&arguments);
    let started = started.map_err(|error| vec![text!("fixes.heapNotStarted", &error), by_hand()]);
    let Some(mut helper) = started.map_err(Stop::Failed)? else {
        return Err(text!("fixes.heapRefused").into());
    };
    // The driver is being changed now, so Cancel ends nothing, and the player hears how it went in any case.
    ui.step(text!("fixes.heapStep"), None);
    let code = loop {
        if let Some(code) = helper.wait(LOOK) {
            break code;
        }
        if closing() {
            return Err(Stop::Cancelled);
        }
    };
    drop(helper);
    // Not the helper's word for it: what the driver says afterwards.
    match (act, code, driver.status()) {
        (Act::Set, 0, Reading::Set { mb, foreign: false }) if mb == WANT_MB => {
            Ok(Some(text!("fixes.heapDone", &WANT_MB)))
        }
        (Act::Remove, 0, Reading::NotSet { foreign: false }) => {
            Ok(Some(text!("fixes.heapRemoved")))
        }
        _ => Err(Stop::Failed(vec![text!("fixes.heapFailed"), by_hand()])),
    }
}

#[cfg(test)]
mod tests;
