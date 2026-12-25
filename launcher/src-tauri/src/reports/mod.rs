//! Logs, crash questions, feedback and the tester login. What leaves the PC goes through `private.rs` first.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::job;
use crate::open;
use crate::saves;
use crate::settings::Settings;
use crate::text;
use crate::text::Text;
use crate::title;
use crate::ui::{Kind, Stop, Ui};

mod bundle;
mod crash;
mod diagnosis;
mod export;
mod headline;
mod login;
mod logs;
mod look;
mod private;
mod reading;
mod relay;
mod save;
mod timeline;

use bundle::Bundle;
#[cfg(test)]
pub use private::Names;
pub use private::Shield;
use relay::{About, Relay};

pub use reading::Reading;

/// A pattern of the area, compiled at its first use.
macro_rules! pattern {
    ($text:expr) => {
        std::sync::LazyLock::new(|| regex::Regex::new($text).expect("a valid pattern"))
    };
}
use pattern;

/// Bytes nobody can guess, from the system.
fn random(bytes: &mut [u8]) -> std::io::Result<()> {
    getrandom::fill(bytes).map_err(std::io::Error::other)
}

/// The world outside the launcher, so that tests have their own.
struct Outside {
    relay: Relay,
    /// `$LoginPorts`, the first free one is used. They are registered with Fluxer: a change here needs one there
    /// (tools/report-relay/README.md).
    ports: Vec<u16>,
    /// How long the login waits for the browser.
    patience: Duration,
    /// Opens an address in the browser. Whether it could.
    browse: Box<dyn Fn(&str) -> bool + Send + Sync>,
    /// Between two looks at a run whose logs are not there yet.
    pause: Duration,
}

/// What the area remembers while the launcher runs.
#[derive(Default)]
pub struct State {
    outside: OnceLock<Arc<Outside>>,
    checks: crash::Checks,
}

impl State {
    fn outside(&self) -> &Arc<Outside> {
        self.outside.get_or_init(|| {
            Arc::new(Outside {
                relay: Relay::find(),
                ports: vec![28461, 38461, 47861],
                patience: Duration::from_mins(5),
                browse: Box::new(|address| open::browse(address).is_ok()),
                pause: Duration::from_secs(2),
            })
        })
    }
}

/// `Protect-ReportSecrets`: a line without keys, tokens and names of folders.
pub fn protect_secrets(line: &str) -> String {
    private::secrets(line)
}

/// `Get-LaunchDiagnosis`: what the end of a run's log says about why it failed, in lines. `commit` is the start of the
/// same log.
pub fn diagnosis(tail: &str, commit: &str) -> Vec<Text> {
    diagnosis::diagnosis(tail, commit)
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
pub fn after_run(ctx: &Arc<Ctx>, ended: Ended) {
    crash::ended(ctx, ended);
}

/// The next game started: a crash from now on is not one of the runs before.
pub fn next_run(ctx: &Arc<Ctx>, started: SystemTime) {
    crash::next(ctx, started);
}

/// `Remove-OldRunLogs`: keeps the newest 30 starts.
pub fn remove_old_logs(ctx: &Ctx) {
    save::remove_old(&ctx.install.logs(), 30);
}

pub fn begin(ctx: &Arc<Ctx>) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        crash::startup(&ctx);
        // After that, so that the start is not slowed.
        remove_old_logs(&ctx);
    });
}

pub fn refresh(ctx: &Arc<Ctx>) {
    // Never the key: only whether there is one, and whether it is from a login or typed into an earlier launcher.
    let settings = ctx.settings();
    let key = settings.get("TesterKey").trim();
    let logged_in = login::is_login(key);
    let name = ctx.store.raw("TesterName").unwrap_or_default();
    let name = Some(login::clean_name(&name)).filter(|name| logged_in && !name.is_empty());
    let earlier = !logged_in && !key.is_empty();
    let tester = json!({ "loggedIn": logged_in, "earlier": earlier, "name": name });
    ctx.fact("tester", &tester);
}

/// The longest feedback, `MaxLength` of the text box.
const FEEDBACK: std::ops::RangeInclusive<usize> = 10..=1500;

#[derive(Deserialize)]
struct Feedback {
    text: String,
    logs: bool,
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    match name {
        "save" => {
            let id = job::start(ctx, "reports.save", |ctx, ui| {
                save::save(ctx, ui, None)?;
                Ok(None)
            })?;
            reply(id)
        }
        "open" => {
            let logs = ctx.install.logs();
            std::fs::create_dir_all(&logs)?;
            match open::folder(&logs) {
                Ok(()) => reply(()),
                Err(_) => Err(Stop::from(text!("app.openFailed")).into()),
            }
        }
        "feedback" => {
            let Feedback { text, logs } = input(value)?;
            let words = text.trim().to_owned();
            let control = |c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
            if logs::units(&text) > *FEEDBACK.end()
                || logs::units(&words) < *FEEDBACK.start()
                || text.contains(control)
            {
                return Err(Refusal::Unknown);
            }
            let id = job::start(ctx, "reports.feedback", move |ctx, ui| {
                ui.step(text!("reports.sendingFeedback"), None);
                let result = send(ctx, ui, &About::Feedback(&words), logs);
                let lines = relay::result_text(&result);
                match result {
                    Ok(_) => Ok(lines.into_iter().next()),
                    Err(_) if ui.cancelled() => Err(given_up(ui, lines)),
                    Err(_) => Err(Stop::Failed(lines)),
                }
            })?;
            reply(id)
        }
        "login" => reply(job::start(ctx, "reports.login", |ctx, ui| {
            login::log_in(ctx, ui)
        })?),
        "logout" => reply(job::start(ctx, "reports.logout", |ctx, ui| {
            ui.step(text!("reports.logoutStep"), None);
            login::log_out(ctx)
        })?),
        _ => Err(Refusal::Unknown),
    }
}

/// The folder of the title's data in the active save profile, and with it `$TitleId`.
fn title_folder(ctx: &Ctx, settings: &Settings) -> Option<PathBuf> {
    let (_, title) = title::current(&ctx.install, settings)?;
    (!title.id.is_empty()).then(|| saves::data_root(ctx).join(title.id))
}

fn bundle<'a>(ctx: &Ctx, settings: &'a Settings) -> Bundle<'a> {
    Bundle {
        logs: ctx.install.logs(),
        title: title_folder(ctx, settings),
        settings,
        shield: Shield::here(),
        temp: temp(ctx),
    }
}

/// `%TEMP%`. Tests have one of their own.
fn temp(ctx: &Ctx) -> PathBuf {
    if cfg!(test) {
        ctx.install.local().join("Temp")
    } else {
        std::env::temp_dir()
    }
}

/// `Send-Report`. A login that the relay does not take any more ends here. A key of an earlier launcher stays where the
/// player put it, mistyped or not.
fn send(ctx: &Ctx, ui: &dyn Ui, about: &About, with_logs: bool) -> Result<bool, String> {
    let settings = ctx.settings();
    let relay = &ctx.reports.outside().relay;
    let key = relay.key(settings.get("TesterKey"));
    if key.is_some_and(|key| !relay::is_key(key)) {
        // It could not even be sent, and the relay would refuse it.
        return Err("bad_tester_key".to_owned());
    }
    let install = ctx.install.version();
    let version = relay::version(&install);
    let bundle = bundle(ctx, &settings);
    let stopped = || ui.cancelled();
    let report = relay::report(
        about,
        with_logs,
        &bundle,
        &ctx.machine.get(),
        version,
        &stopped,
    );
    let mut report = report.map_err(|_| {
        let word = if ui.cancelled() {
            relay::GIVEN_UP
        } else {
            "prepare"
        };
        word.to_owned()
    })?;
    report.key = key.map(str::to_owned);
    let result = relay::send(ui, relay, version, report);
    let refused = result.as_ref().is_err_and(|word| word == "bad_tester_key");
    // Not a newer login than the one that was sent.
    let ended = refused
        && key.is_some_and(login::is_login)
        && ctx.settings().get("TesterKey") == settings.get("TesterKey");
    if ended && login::forget(ctx).is_ok() {
        return Err(relay::LOGIN_ENDED.to_owned());
    }
    result
}

/// An information of several paragraphs, or a warning.
fn say(ui: &dyn Ui, good: bool, lines: Vec<Text>) {
    ui.say(if good { Kind::Info } else { Kind::Warning }, lines);
}

/// Tells what became of a report the player gave up, where no question can be asked any more.
fn given_up(ui: &dyn Ui, lines: Vec<Text>) -> Stop {
    for line in lines {
        ui.toast("E946", line);
    }
    Stop::Cancelled
}

fn name_of(path: &Path) -> String {
    bundle::name_of(path)
}

#[cfg(test)]
mod tests;
