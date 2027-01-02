//! Tune and the benchmark.

mod auto;
mod bench;
mod family;
mod frames;
mod game;
mod held;
mod history;
mod measure;
#[cfg(test)]
mod parity;
mod report;
mod score;
mod steps;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;
use serde_json::Value;

use crate::actions::{Refusal, Reply, input};
use crate::ctx::Ctx;
use crate::files;
use crate::hardware::Hardware;
use crate::job;
use crate::launch::{self, Run};
use crate::pairs::Pairs;
use crate::process;
use crate::schema::schema;
use crate::settings::Settings;
use crate::shaders;
use crate::start::{self, How};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Question, Stop, Ui};

use game::{Engine, Game, Launcher};
use steps::{Display, Steps};

/// `Invoke-Tune` for a frame rate. `asked`: the player already agreed, as with `-Tune`. Returns the report.
pub fn tune(ctx: &Arc<Ctx>, ui: &dyn Ui, target: u32, asked: bool) -> Done<String> {
    if !offered(target) {
        return Err(text!("tune.unsupported", &target).into());
    }
    if !start::ready(ctx, ui, &ctx.settings())? {
        return Ok(String::new());
    }
    if process::engine_running() {
        ui.say(Kind::Warning, vec![text!("tune.closeFirst")]);
        return Ok(String::new());
    }
    if !asked && !agrees(ui, target) {
        return Ok(String::new());
    }
    // Moving the cache can save settings, so it comes before the settings of the steps, and only once.
    shaders::initialize_cache(ctx, ui)?;
    start::sync_from_game(ctx);
    // With the defaults in their place Tune would measure a game that nobody plays.
    let settings = ctx.store.current().map_err(|_| text!("app.unreadable"))?;
    let hardware = ctx.machine.for_rules(&settings);
    let (quality, above_quality) = profile_display(ctx, &hardware, &settings);
    let runs = {
        let aside = Aside::new(ctx, ui)?;
        let input = aside.input.clone();
        let steps = Steps::new(
            &settings,
            hardware.generation,
            &display(quality, above_quality),
        );
        let ui: &dyn Ui = &aside;
        auto::run(ui, &Real::new(ctx, ui, input), steps, target)?
    };
    let report = auto::finish(ctx, runs, target);
    if !asked {
        show_result(ui, report.lines);
    }
    Ok(report.english)
}

fn show_result(ui: &dyn Ui, lines: Vec<Text>) {
    // The dialog waits for a click. The game has already closed by then.
    if let Some(outcome) = lines.first() {
        ui.step(outcome.clone(), Some(1.0));
    }
    ui.say(Kind::Info, lines);
}

/// A frame rate with a cap of its own.
fn offered(target: u32) -> bool {
    let target = target.to_string();
    schema().choices("FrameRate").contains(&target)
}

fn agrees(ui: &dyn Ui, target: u32) -> bool {
    let answer = ui.ask(Question {
        kind: Kind::Warning,
        lines: vec![
            text!("tune.ask.what"),
            text!("tune.ask.how", &target),
            text!("tune.ask.start"),
        ],
        buttons: vec![text!("ui.btn.Yes"), text!("ui.btn.No")],
    });
    answer == Some(0)
}

/// `Get-ProfileDisplay`: its `Quality` and `MonitorAboveQuality`.
fn profile_display(ctx: &Ctx, hardware: &Hardware, settings: &Settings) -> (&'static str, bool) {
    let own = launch::profile::display(hardware, settings, ctx.machine.screen(), false);
    (own.quality, own.monitor_above_quality)
}

/// What `profile_display` says, as the steps take it.
fn display(quality: &str, above_quality: bool) -> Display<'_> {
    Display {
        quality: Some(quality).filter(|quality| *quality != "Monitor"),
        above_quality,
    }
}

/// While the steps run: the window is out of the way and the input script is there. Both end with it, however Tune ends.
/// The window goes into the task bar and not out of sight, as nothing else has Cancel.
struct Aside<'a> {
    ctx: &'a Ctx,
    ui: &'a dyn Ui,
    input: PathBuf,
}

impl<'a> Aside<'a> {
    fn new(ctx: &'a Ctx, ui: &'a dyn Ui) -> Done<Self> {
        let now = chrono::Local::now().format("%Y%m%d%H%M%S%f");
        let name = format!("jaxe-tune-{}-{now}.txt", std::process::id());
        let input = std::env::temp_dir().join(name);
        files::write_new(&input, auto::INPUT.as_bytes())?;
        ctx.window.set_aside();
        Ok(Self { ctx, ui, input })
    }

    /// A question needs the window.
    fn shown<T>(&self, act: impl FnOnce() -> T) -> T {
        self.ctx.window.show(true);
        let result = act();
        self.ctx.window.set_aside();
        result
    }
}

impl Drop for Aside<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.input);
        // Before the report is read: a game started meanwhile is no step.
        self.ctx.game.returned();
        if !self.ctx.jobs.closing() {
            self.ctx.window.show(true);
        }
    }
}

impl Ui for Aside<'_> {
    fn step(&self, text: Text, part: Option<f64>) {
        self.ui.step(text, part);
    }

    fn ask(&self, question: Question) -> Option<usize> {
        self.shown(|| self.ui.ask(question))
    }

    fn toast(&self, glyph: &'static str, text: Text) {
        self.ui.toast(glyph, text);
    }

    fn pick(&self, pick: Pick) -> Option<PathBuf> {
        self.shown(|| self.ui.pick(pick))
    }

    fn cancelled(&self) -> bool {
        self.ui.cancelled()
    }
}

struct Real<'a> {
    ctx: &'a Arc<Ctx>,
    ui: &'a dyn Ui,
    input: PathBuf,
    /// No step has copied the saves yet.
    backup: AtomicBool,
}

impl<'a> Real<'a> {
    fn new(ctx: &'a Arc<Ctx>, ui: &'a dyn Ui, input: PathBuf) -> Self {
        Self {
            ctx,
            ui,
            input,
            backup: AtomicBool::new(true),
        }
    }

    /// Starts the next step. The saves are copied once, by the first step that can: the game is closed before it can
    /// save, and each further copy would push out one from before Tune.
    fn step<T>(&self, start: impl FnOnce(&How) -> T) -> T {
        let how = How::tune(self.input.clone(), self.backup.load(Ordering::Relaxed));
        let started = start(&how);
        self.backup.store(how.backup.get(), Ordering::Relaxed);
        started
    }
}

impl Launcher for Real<'_> {
    fn plan(&self, settings: &Settings) -> Pairs {
        let hardware = self.ctx.machine.for_rules(settings);
        launch::plan(self.ctx, &hardware, settings, Run::Tune, None).game
    }

    fn start(&self, settings: &Settings) -> Done<Option<(PathBuf, Box<dyn Game>)>> {
        let started = self.step(|how| start::start(self.ctx, self.ui, settings, how))?;
        Ok(started.map(|run| -> (PathBuf, Box<dyn Game>) {
            (run.log, Box::new(Engine::step(run.child)))
        }))
    }
}

/// `Start-Benchmark`. It ends when the lap is scored.
pub fn benchmark(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done {
    let ui = Back { ctx, ui };
    let result = bench::run(ctx, &ui);
    // Also when it was given up or failed.
    ctx.game.give_back(ctx);
    result
}

/// The benchmark's side of the window: that is in the task bar while the lap runs, and comes back for what the
/// benchmark has to say and at its end. Nothing else brings it back meanwhile.
struct Back<'a> {
    ctx: &'a Ctx,
    ui: &'a dyn Ui,
}

impl Ui for Back<'_> {
    fn step(&self, text: Text, part: Option<f64>) {
        self.ui.step(text, part);
    }

    fn ask(&self, question: Question) -> Option<usize> {
        self.ctx.game.give_back(self.ctx);
        self.ui.ask(question)
    }

    fn toast(&self, glyph: &'static str, text: Text) {
        self.ui.toast(glyph, text);
    }

    fn pick(&self, pick: Pick) -> Option<PathBuf> {
        self.ctx.game.give_back(self.ctx);
        self.ui.pick(pick)
    }

    fn cancelled(&self) -> bool {
        self.ui.cancelled()
    }

    fn carry_on(&self) {
        self.ui.carry_on();
    }

    fn is_console(&self) -> bool {
        self.ui.is_console()
    }
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    target: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Consent {
    accepted: bool,
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    match name {
        "tune" => {
            let Target { target } = input(value)?;
            if !offered(target) {
                return Err(Refusal::Unknown);
            }
            let work =
                move |ctx: &Arc<Ctx>, ui: &dyn Ui| tune(ctx, ui, target, false).map(|_| None);
            Ok(job::start(ctx, "tune.tune", work)?.into())
        }
        "undo" => undo(ctx),
        "benchmark" => {
            let Consent { accepted } = input(value)?;
            // The window asks before. The engine can have been picked elsewhere since.
            if !accepted && bench::needs_consent(&ctx.settings()) {
                return Err(Stop::from(text!("tune.rx6000.title")).into());
            }
            let work = |ctx: &Arc<Ctx>, ui: &dyn Ui| benchmark(ctx, ui).map(|()| None);
            Ok(job::start(ctx, "tune.benchmark", work)?.into())
        }
        _ => bench::action(ctx, name, value),
    }
}

/// Puts back what the last Tune changed, apart from settings that were changed again since.
fn undo(ctx: &Ctx) -> Reply {
    if ctx.jobs.busy() {
        return Err(Refusal::Busy);
    }
    let changes = auto::undoable(ctx).ok_or(Refusal::Unknown)?;
    let unsaved = |error| Refusal::from(Stop::from(auto::unsaved(&error)));
    let now = ctx.store.current().map_err(unsaved)?;
    let back: Vec<_> = changes
        .iter()
        .filter(|change| now.get(&change.key) == change.to)
        .map(|change| (change.key.as_str(), change.from.as_str()))
        .collect();
    ctx.change(&back).map_err(unsaved)?;
    // Nothing is kept any more. What was measured is still in the report.
    ctx.fact("tune", &Value::Null);
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Options;
    use crate::ctx::Window;
    use crate::files::TempDir;
    use crate::install::Install;
    use crate::testing;
    use crate::ui::Script;
    use serde_json::json;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::Path;
    use std::sync::Mutex;

    /// Remembers when it was shown and put aside.
    struct Seen(Arc<Mutex<Vec<&'static str>>>);

    impl Window for Seen {
        fn emit(&self, _: &str, _: Value) {}

        fn pick(&self, _: Pick) -> Option<PathBuf> {
            None
        }

        fn show(&self, on: bool) {
            let what = if on { "shown" } else { "hidden" };
            self.0.lock().unwrap().push(what);
        }

        fn set_aside(&self) {
            self.0.lock().unwrap().push("aside");
        }
    }

    fn watched(dir: &Path) -> (Arc<Ctx>, Arc<Mutex<Vec<&'static str>>>) {
        let seen = Arc::new(Mutex::new(vec![]));
        let install = Install::new(dir.to_owned(), dir.to_owned());
        let window = Box::new(Seen(seen.clone()));
        (Ctx::new(install, Options::default(), window), seen)
    }

    #[test]
    fn the_window_comes_back_and_the_input_goes_even_after_a_crash() {
        let dir = TempDir::new("tune-aside").unwrap();
        let (ctx, seen) = watched(dir.path());
        let ui = Script::default();
        let mut input = PathBuf::new();
        let crash = catch_unwind(AssertUnwindSafe(|| {
            let aside = Aside::new(&ctx, &ui).unwrap();
            input = aside.input.clone();
            assert_eq!(fs::read_to_string(&input).unwrap(), auto::INPUT);
            // A message of the start is in the window, so it has to be there for it.
            (&aside as &dyn Ui).say(Kind::Info, vec![text!("app.ok")]);
            panic!("on purpose");
        }));
        assert!(crash.is_err() && !input.exists());
        // Never hidden: Cancel is in the window only.
        assert_eq!(*seen.lock().unwrap(), ["aside", "shown", "aside", "shown"]);
    }

    #[test]
    fn the_window_stays_away_when_the_launcher_closes() {
        let dir = TempDir::new("tune-closing").unwrap();
        let (ctx, seen) = watched(dir.path());
        let ui = Script::default();
        let aside = Aside::new(&ctx, &ui).unwrap();
        ctx.jobs.close();
        drop(aside);
        assert_eq!(*seen.lock().unwrap(), ["aside"]);
    }

    #[test]
    fn a_tune_copies_the_saves_once_and_tries_again_when_that_failed() {
        let test = testing::ctx("tune-backup-once");
        let ui = Script::default();
        let real = Real::new(&test.ctx, &ui, PathBuf::from("input.txt"));
        // A file is busy at the first step, and free at the second.
        let copies = [false, true, true, true].map(|works| {
            real.step(|how| {
                assert_eq!(how.run, Run::Tune);
                assert_eq!(how.input.as_deref(), Some(Path::new("input.txt")));
                let asked = how.backup.get();
                how.backup.set(asked && !works);
                asked
            })
        });
        assert_eq!(copies, [true, true, false, false]);
        // The next Tune copies them again.
        assert!(Real::new(&test.ctx, &ui, PathBuf::new()).step(|how| how.backup.get()));
    }

    #[test]
    fn only_what_the_window_offers_starts_something() {
        let test = testing::ctx("tune-actions");
        let run = |name, value| action(&test.ctx, name, value);
        for value in [
            json!({}),
            json!({ "target": 61 }),
            json!({ "target": "60" }),
            json!({ "target": 60, "more": 1 }),
        ] {
            assert_eq!(run("tune", value), Err(Refusal::Unknown));
        }
        assert_eq!(run("benchmark", json!({})), Err(Refusal::Unknown));
        assert_eq!(run("undo", Value::Null), Err(Refusal::Unknown));
        assert_eq!(run("else", Value::Null), Err(Refusal::Unknown));
        assert!(!test.jobs.busy());

        test.ctx.change(&[("Engine", "RX 6000 build")]).unwrap();
        let refused = run("benchmark", json!({ "accepted": false }));
        assert_eq!(
            refused,
            Err(Refusal::Failed {
                lines: vec![text!("tune.rx6000.title")]
            })
        );
        assert!(!test.jobs.busy());

        let wrong = tune(&test.ctx, &Script::default(), 61, true);
        let expected = "Unsupported Tune target of 61 fps. Choose a supported frame rate cap.";
        assert!(matches!(wrong, Err(Stop::Failed(lines)) if lines[0].english() == expected));
    }
}
