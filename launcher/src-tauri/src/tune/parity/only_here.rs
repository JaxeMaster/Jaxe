//! What PowerShell has no equal for: giving up, Undo, and changes made meanwhile. With the same cases and stand-ins.

use super::*;
use crate::tune::action;

fn case(name: &str) -> (&'static Tune, &'static Tuned) {
    let Compared { cases, results } = compared();
    let at = cases
        .tunes
        .iter()
        .position(|case| case.name == name)
        .unwrap();
    (&cases.tunes[at], &results.tunes[at])
}

#[test]
fn what_the_player_changes_meanwhile_is_kept_and_undo_puts_only_tunes_own_changes_back() {
    let (case, expected) = case("FSR 3.1 is faster");
    let test = install("tune-meanwhile", &case.settings);
    let ctx: &Arc<Ctx> = &test.ctx;
    let theme = if test.settings().is("Theme", "Gold") {
        "Red"
    } else {
        "Gold"
    };
    let meanwhile = || {
        drop(
            ctx.change(&[("Theme", theme), ("D_lod_scale", "1.5")])
                .unwrap(),
        )
    };
    let (stand, display) = stand(case, expected, Box::new(meanwhile));
    let steps = Steps::new(&test.settings(), case.generation, &display);
    let runs = auto::run(&Script::default(), &stand, steps, case.target).unwrap();
    auto::finish(ctx, runs, case.target);
    let saved = test.settings();
    assert_eq!(
        (
            saved.get("Theme"),
            saved.get("D_lod_scale"),
            saved.get("FrameRate")
        ),
        (theme, "0.75", "60")
    );

    ctx.change(&[("Resolution", "4K")]).unwrap();
    action(ctx, "undo", serde_json::Value::Null).unwrap();
    let back = test.settings();
    assert_eq!(
        (
            back.get("Theme"),
            back.get("Resolution"),
            back.get("D_lod_scale")
        ),
        (theme, "4K", "1.5")
    );
    assert_eq!(
        (back.get("FrameRate"), back.get("FsrVersion")),
        ("30", "Auto")
    );
    assert!(test.facts()["tune"].is_null());
    assert!(action(ctx, "undo", serde_json::Value::Null).is_err());
    assert_eq!(list(&test.settings()), list(&back));
}

#[test]
fn giving_up_ends_the_game_and_changes_nothing() {
    let (case, expected) = case("only the menu");
    let test = install("tune-cancel", &case.settings);
    let ui = Script::default();
    let (stand, display) = stand(
        case,
        expected,
        Box::new(|| ui.stop.store(true, Ordering::Relaxed)),
    );
    let steps = Steps::new(&test.settings(), case.generation, &display);
    assert_eq!(
        auto::run(&ui, &stand, steps, case.target),
        Err(Stop::Cancelled)
    );
    assert!(ui.cancelled() && stand.seen.borrow().settings.len() == 1);
    assert_eq!(list(&test.settings()), case.settings);
    assert!(!test.install.logs().exists());
}

#[test]
fn the_result_is_told_even_when_nothing_can_be_written() {
    let (case, expected) = case("FSR 3.1 is faster");
    let test = install("tune-unwritable", &case.settings);
    let (stand, display) = stand(case, expected, Box::new(|| {}));
    let steps = Steps::new(&test.settings(), case.generation, &display);
    let runs = auto::run(&Script::default(), &stand, steps, case.target).unwrap();
    let count = runs.results.len();
    // A file where the folder has to be, and no settings to change.
    fs::write(test.install.logs(), "in the way").unwrap();
    fs::remove_file(test.install.ini()).unwrap();
    let report = auto::finish(&test.ctx, runs, case.target);
    let keys: Vec<_> = report.lines.iter().map(|line| line.key.as_str()).collect();
    assert_eq!(keys.len(), count + 2);
    assert_eq!(
        (keys[0], keys[count + 1]),
        ("app.saveFailed", "app.fileError")
    );
    assert_eq!(test.facts()["tune"]["changes"], serde_json::json!([]));
    assert_eq!(fs::read(test.install.logs()).unwrap(), b"in the way");
    assert!(!test.install.ini().exists());
}

/// The player gives up while the game closes.
struct GivesUp<'a> {
    ui: Arc<Script>,
    stand: Stand<'a>,
}

struct Closing {
    ui: Arc<Script>,
    game: Box<dyn Game>,
}

impl Launcher for GivesUp<'_> {
    fn plan(&self, settings: &Settings) -> Pairs {
        self.stand.plan(settings)
    }

    fn start(&self, settings: &Settings) -> Done<Option<(PathBuf, Box<dyn Game>)>> {
        let ui = self.ui.clone();
        let started = self.stand.start(settings)?;
        Ok(started.map(|(log, game)| (log, Box::new(Closing { ui, game }) as Box<dyn Game>)))
    }
}

impl Game for Closing {
    fn ended(&mut self) -> bool {
        self.game.ended()
    }

    fn ask_to_close(&mut self) {
        self.ui.stop.store(true, Ordering::Relaxed);
        self.game.ask_to_close();
    }

    fn kill(&mut self) {
        self.game.kill();
    }

    fn elapsed(&self) -> Duration {
        self.game.elapsed()
    }

    fn sleep(&mut self, time: Duration) {
        self.game.sleep(time);
    }
}

#[test]
fn giving_up_while_the_last_game_closes_keeps_nothing() {
    // Its only run is fast enough, and stands in the world until it is closed.
    let (case, expected) = case("late in the world");
    let test = install("tune-cancel-late", &case.settings);
    let (stand, display) = stand(case, expected, Box::new(|| {}));
    let ui = Arc::new(Script::default());
    let launcher = GivesUp {
        ui: ui.clone(),
        stand,
    };
    let steps = Steps::new(&test.settings(), case.generation, &display);
    assert_eq!(
        auto::run(&*ui, &launcher, steps, case.target),
        Err(Stop::Cancelled)
    );
    assert_eq!(launcher.stand.seen.borrow().settings.len(), 1);
}

#[test]
fn a_run_that_changes_nothing_leaves_the_undo_of_the_one_before() {
    let (won, won_there) = case("FSR 3.1 is faster");
    let test = install("tune-again", &won.settings);
    let before = list(&test.settings());
    let tune = |case: &'static Tune, expected| {
        let (stand, display) = stand(case, expected, Box::new(|| {}));
        let steps = Steps::new(&test.settings(), case.generation, &display);
        let runs = auto::run(&Script::default(), &stand, steps, case.target).unwrap();
        auto::finish(&test.ctx, runs, case.target).lines[0]
            .key
            .clone()
    };
    let changes = || test.facts()["tune"]["changes"].clone();

    assert_eq!(tune(won, won_there), "tune.kept");
    let (first, saved) = (changes(), list(&test.settings()));
    assert!(!first.as_array().unwrap().is_empty() && saved != before);

    let (stopped, stopped_there) = case("no speed");
    assert_eq!(tune(stopped, stopped_there), "play.tuneStopped");
    assert_eq!((changes(), list(&test.settings())), (first, saved));

    action(&test.ctx, "undo", serde_json::Value::Null).unwrap();
    assert_eq!(list(&test.settings()), before);
}

#[test]
fn a_step_whose_game_ended_or_never_arrived_cannot_win_and_the_report_says_why() {
    let ended = ("tune.stopped.ended", "tune.gameEnded");
    let late = ("tune.stopped.late", "tune.tooLong");
    // With the line of the report for the step that stopped it, as far as it does not name the settings.
    let reasons = [
        ("no log", ended, "after 0 s"),
        ("crashed on the way", ended, "after 31 s"),
        ("crashed after a good reading", ended, "after 60 s"),
        ("crashed in a later step", ended, "after 60 s"),
        ("crashed on the last stretch", ended, "after 105 s"),
        ("only the menu", late, "within 7 minutes"),
    ];
    assert_eq!(reasons.map(|(name, ..)| name), OWN);
    for (name, (head, line), why) in reasons {
        let (case, expected) = case(name);
        let test = install(
            &format!("tune-own-{}", name.replace(' ', "-")),
            &case.settings,
        );
        let (stand, display) = stand(case, expected, Box::new(|| {}));
        let steps = Steps::new(&test.settings(), case.generation, &display);
        let runs = auto::run(&Script::default(), &stand, steps, case.target).unwrap();
        assert_eq!(runs.won, None, "{name}");
        assert_eq!(runs.results.len(), case.runs.len(), "{name}");
        let report = auto::finish(&test.ctx, runs, case.target);
        let keys: Vec<_> = report.lines.iter().map(|line| line.key.as_str()).collect();
        assert_eq!((keys[0], keys[keys.len() - 2]), (head, line), "{name}");
        let last = format!("run-{}.log.err", case.runs.len());
        let told = report.lines[keys.len() - 2].english();
        assert!(
            told.contains(why) && told.ends_with(&last),
            "{name}: {told}"
        );
        let file = fs::read_dir(test.install.logs()).unwrap().next().unwrap();
        let file = fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(file.contains(&told), "{name}: {file}");
        // Nothing is kept, and nothing to undo.
        assert_eq!(list(&test.settings()), case.settings, "{name}");
        assert_eq!(test.facts()["tune"]["changes"], serde_json::json!([]));
    }
    // `jaxe.ps1` takes the log of a game that crashed for a result, and keeps its settings.
    for name in [
        "crashed after a good reading",
        "crashed on the last stretch",
    ] {
        let (_, there) = case(name);
        assert!(
            there.saves > 0 && there.told[1].starts_with("Kept: "),
            "{name}"
        );
    }
    let (_, there) = case("crashed in a later step");
    assert!(there.saves > 0 && there.told[1].contains("(median 70 fps"));
}

/// Remembers what the dock was told.
#[derive(Default)]
struct Dock {
    script: Script,
    steps: std::sync::Mutex<Vec<(String, Option<f64>)>>,
    at_question: std::sync::Mutex<Option<(String, Option<f64>)>>,
}

impl Ui for Dock {
    fn step(&self, text: crate::text::Text, part: Option<f64>) {
        self.steps.lock().unwrap().push((text.english(), part));
    }

    fn ask(&self, question: crate::ui::Question) -> Option<usize> {
        *self.at_question.lock().unwrap() = self.steps.lock().unwrap().last().cloned();
        self.script.ask(question)
    }

    fn toast(&self, glyph: &'static str, text: crate::text::Text) {
        self.script.toast(glyph, text);
    }

    fn pick(&self, pick: crate::ui::Pick) -> Option<PathBuf> {
        self.script.pick(pick)
    }

    fn cancelled(&self) -> bool {
        self.script.cancelled()
    }
}

#[test]
fn the_dock_shows_the_outcome_while_the_tune_report_is_open() {
    for name in ["FSR 3.1 is faster", "no log"] {
        let (case, expected) = case(name);
        let test = install("tune-result", &case.settings);
        let (stand, display) = stand(case, expected, Box::new(|| {}));
        let steps = Steps::new(&test.settings(), case.generation, &display);
        let dock = Dock::default();
        let runs = auto::run(&dock, &stand, steps, case.target).unwrap();
        let report = auto::finish(&test.ctx, runs, case.target);
        let outcome = report.lines[0].english();
        crate::tune::show_result(&dock, report.lines);
        assert_eq!(
            *dock.at_question.lock().unwrap(),
            Some((outcome, Some(1.0))),
            "{name}"
        );
    }
}

#[test]
fn the_dock_names_the_step_its_number_and_what_it_is_doing() {
    // Three of five steps: the third is fast enough.
    let (case, expected) = case("FSR 3.1 is faster");
    let test = install("tune-dock", &case.settings);
    let (stand, display) = stand(case, expected, Box::new(|| {}));
    let steps = Steps::new(&test.settings(), case.generation, &display);
    let dock = Dock::default();
    auto::run(&dock, &stand, steps, case.target).unwrap();
    let told = dock.steps.lock().unwrap().clone();
    let texts: Vec<_> = told.iter().map(|(text, _)| text.as_str()).collect();
    let first = "the profile's detail, FSR Quality";
    assert_eq!(
        texts[..3],
        [
            format!("Step 1 of up to 5, starting the game: {first}"),
            format!("Step 1 of up to 5, loading your save: {first}"),
            format!("Step 1 of up to 5, measuring: {first}"),
        ]
    );
    let closing = format!("Step 1 of up to 5, closing the game: {first}");
    let closed = texts.iter().position(|text| **text == closing).unwrap();
    let second =
        "Step 2 of up to 5, starting the game: the profile's detail with FSR 3.1, FSR Quality";
    assert_eq!(texts[closed + 1], second);
    let last = "draw distance 0.75, grass 0.5, FSR Quality with FSR 3.1";
    assert_eq!(
        *texts.last().unwrap(),
        format!("Step 3 of up to 5, closing the game: {last}")
    );
    // Only the measuring has a known length, and it never runs backwards within a step.
    let parts: Vec<_> = told[2..closed]
        .iter()
        .map(|(_, part)| part.unwrap())
        .collect();
    assert!(
        parts.len() > 10 && parts.is_sorted() && parts[0] >= 0.0 && *parts.last().unwrap() < 1.0
    );
    for (text, part) in &told {
        assert_eq!(part.is_some(), text.contains(", measuring: "), "{text}");
    }
}
