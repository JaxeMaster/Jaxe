use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::MutexGuard;
use std::sync::atomic::Ordering;

use serde_json::json;

use super::*;
use crate::hardware::Hardware;
use crate::testing::{self, Test};
use crate::ui::Script;

const NONE: &str = "jaxe.exe: in no profile, shader heap not set (the driver's 512 MiB)";
const OURS: &str = r#"jaxe.exe: profile "Jaxe (shader heap)", shader heap 2048 MiB (0x80000000)"#;

fn said(text: &str) -> Reading {
    read(&Output {
        code: Some(0),
        text: text.to_owned(),
    })
}

fn set(mb: u32, foreign: bool) -> Reading {
    Reading::Set { mb, foreign }
}

#[test]
fn every_line_the_engine_prints_is_read() {
    let free = Reading::NotSet { foreign: false };
    let cases = [
        (NONE, free),
        (OURS, set(2048, false)),
        (
            r#"jaxe.exe: profile "Jaxe (shader heap)", shader heap 1024 MiB (0x40000000)"#,
            set(1024, false),
        ),
        // The profile is the launcher's, so setting and removing both work on it.
        (
            r#"jaxe.exe: profile "Jaxe (shader heap)", shader heap not set (the driver's 512 MiB)"#,
            free,
        ),
        (
            r#"jaxe.exe: profile "My own", shader heap 4095 MiB (0xFFF00000)"#,
            set(4095, true),
        ),
        (
            r#"jaxe.exe: profile "My "own", shader heap 1 MiB", shader heap not set (the driver's 512 MiB)"#,
            Reading::NotSet { foreign: true },
        ),
        // Windows' line ends, and a second name the engine was started under.
        (
            "JAXE.EXE: in no profile, shader heap not set (the driver's 512 MiB)\r\nother.exe: profile \"X\", shader heap 1024 MiB (0x40000000)\r\n",
            free,
        ),
    ];
    for (text, reading) in cases {
        assert_eq!(said(text), reading, "{text}");
    }
}

#[test]
fn what_the_engine_does_not_print_is_unknown_and_never_not_set() {
    let cases = [
        "",
        "\r\n",
        "hello",
        "jaxe.exe: in no profile",
        "jaxe.exe: in no profile, shader heap not set",
        "jaxe.exe: in keinem Profil, Shader-Heap nicht gesetzt (512 MiB des Treibers)",
        "jaxe.exe: in no profile, shader heap not set (the driver's 256 MiB)",
        // The size and the bytes are not the same number.
        r#"jaxe.exe: profile "Jaxe (shader heap)", shader heap 2048 MiB (0x40000000)"#,
        r#"jaxe.exe: profile "Jaxe (shader heap)", shader heap 2048 MiB"#,
        r#"jaxe.exe: profile "Jaxe (shader heap)", shader heap 2048 GiB (0x80000000)"#,
        r#"jaxe.exe: profile "Jaxe (shader heap)", shader heap -1 MiB (0x80000000)"#,
        // Only another program, the engine twice, and a line too many.
        r#"other.exe: profile "Jaxe (shader heap)", shader heap 2048 MiB (0x80000000)"#,
        &format!("{NONE}\n{OURS}"),
        &format!("{NONE}\nwarning: something new"),
        &format!("note: {NONE}"),
    ];
    for text in cases {
        assert_eq!(said(text), Reading::Unknown, "{text}");
    }
    for code in [None, Some(1), Some(-1), Some(101)] {
        let output = Output {
            code,
            text: NONE.to_owned(),
        };
        assert_eq!(read(&output), Reading::Unknown, "{code:?}");
    }
}

#[test]
fn an_engine_without_nv_profile_shows_nothing() {
    // What clap answers: "error: unrecognized subcommand 'nv-profile'", on stderr, with code 2.
    let output = Output {
        code: Some(2),
        text: String::new(),
    };
    assert_eq!(read(&output), Reading::Absent);
    assert_eq!(shown(Reading::Absent), None);
}

#[test]
fn the_window_gets_a_state_a_number_and_what_can_be_done() {
    let fact = |reading| serde_json::to_value(shown(reading)).unwrap();
    assert_eq!(
        fact(said(NONE)),
        json!({ "state": "notSet", "mb": null, "foreign": false, "acts": ["set"], "wantMb": 2048 })
    );
    assert_eq!(
        fact(said(OURS)),
        json!({ "state": "set", "mb": 2048, "foreign": false, "acts": ["remove"], "wantMb": 2048 })
    );
    // Smaller than what the engine's advice is content with.
    assert_eq!(fact(set(512, false))["acts"], json!(["set", "remove"]));
    assert_eq!(fact(set(1024, false))["acts"], json!(["remove"]));
    // What `--remove` would not take back is never set, and an unknown state neither.
    for reading in [
        set(512, true),
        set(2048, true),
        Reading::NotSet { foreign: true },
        Reading::Unknown,
    ] {
        assert_eq!(fact(reading)["acts"], json!([]), "{reading:?}");
    }
    assert_eq!(fact(Reading::Unknown)["state"], "unknown");
    let text = fact(set(4095, true)).to_string();
    assert!(
        !text.contains("profile") && !text.contains("jaxe.exe"),
        "{text}"
    );
}

/// How Windows' question for the administrator ends.
#[derive(Clone, Copy)]
enum Prompt {
    /// The helper ends with this code, and the driver has what it was asked for.
    Works(u32),
    /// It ends with this code and changes nothing.
    Fails(u32),
    Refused,
    NotStarted,
}

/// A driver that only exists here.
struct Fake {
    now: Rc<Cell<Reading>>,
    prompt: Prompt,
    asked: RefCell<Vec<String>>,
    /// How often the helper is looked at before it ends.
    looks: Rc<Cell<u32>>,
}

impl Fake {
    fn new(now: Reading, prompt: Prompt) -> Self {
        Self {
            now: Rc::new(Cell::new(now)),
            prompt,
            asked: RefCell::default(),
            looks: Rc::new(Cell::new(2)),
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.borrow().clone()
    }
}

struct Running {
    looks: Rc<Cell<u32>>,
    code: u32,
    then: Option<(Rc<Cell<Reading>>, Reading)>,
}

impl Elevated for Running {
    fn wait(&mut self, _: Duration) -> Option<u32> {
        let left = self.looks.get();
        if left > 0 {
            self.looks.set(left - 1);
            return None;
        }
        if let Some((now, after)) = self.then.take() {
            now.set(after);
        }
        Some(self.code)
    }
}

impl Driver for Fake {
    fn status(&self) -> Reading {
        self.now.get()
    }

    fn elevated(&self, arguments: &str) -> io::Result<Option<Box<dyn Elevated>>> {
        self.asked.borrow_mut().push(arguments.to_owned());
        let after = if arguments.ends_with("--remove") {
            Reading::NotSet { foreign: false }
        } else {
            set(2048, false)
        };
        let (code, then) = match self.prompt {
            Prompt::Works(code) => (code, Some((self.now.clone(), after))),
            Prompt::Fails(code) => (code, None),
            Prompt::Refused => return Ok(None),
            Prompt::NotStarted => return Err(io::Error::other("no such file")),
        };
        Ok(Some(Box::new(Running {
            looks: self.looks.clone(),
            code,
            then,
        })))
    }
}

fn english(result: &Done<Option<Text>>) -> String {
    match result {
        Ok(None) => "nothing".to_owned(),
        Ok(Some(text)) => text.english(),
        Err(Stop::Cancelled) => "cancelled".to_owned(),
        Err(Stop::Failed(lines)) => lines
            .iter()
            .map(Text::english)
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

const FREE: Reading = Reading::NotSet { foreign: false };

#[test]
fn the_heap_is_set_after_a_question_that_says_what_changes_and_how_to_undo_it() {
    let driver = Fake::new(FREE, Prompt::Works(0));
    let ui = Script::answering(&[Some(0)]);
    let result = change(&driver, Act::Set, None, &ui, &|| false);
    assert_eq!(
        english(&result),
        "NVIDIA's shader heap for the game is now 2048 MiB. It counts from the next start of the game."
    );
    assert_eq!(driver.asked(), ["nv-profile --mb 2048"]);
    let question = ui.told().join("\n");
    for part in [
        "to 2048 MiB",
        "512 MiB",
        "\"Jaxe (shader heap)\"",
        "administrator",
        "Fixes > NVIDIA shader heap > Remove",
        "not been verified",
    ] {
        assert!(question.contains(part), "{part}: {question}");
    }
    assert!(!question.to_lowercase().contains("prevent"), "{question}");
}

#[test]
fn without_the_players_yes_nothing_is_started() {
    for answer in [Some(1), None] {
        let driver = Fake::new(FREE, Prompt::Works(0));
        let ui = Script::answering(&[answer]);
        let result = change(&driver, Act::Set, None, &ui, &|| false);
        assert_eq!(result, Err(Stop::Cancelled));
        assert_eq!(driver.asked(), [""; 0]);
        assert_eq!(driver.status(), FREE);
    }
    // After a crash the question comes unasked, and a No is an answer like any other.
    let driver = Fake::new(FREE, Prompt::Works(0));
    let ui = Script::answering(&[Some(1)]);
    let first = Some(text!("reports.driverStopped"));
    assert_eq!(change(&driver, Act::Set, first, &ui, &|| false), Ok(None));
    assert!(ui.told()[0].starts_with("The crash was the graphics driver stopping the game"));
    assert_eq!(driver.asked(), [""; 0]);
}

#[test]
fn a_refused_or_failed_administrator_question_is_told_and_changes_nothing() {
    let cases = [
        (
            Prompt::Refused,
            "Nothing was changed: administrator rights were refused.",
        ),
        (
            Prompt::NotStarted,
            "Nothing was changed: the engine could not be started as administrator. no such file\nBy hand: open a terminal as administrator in the bin folder of the install and run: .\\jaxe.exe nv-profile --mb 2048",
        ),
        (
            Prompt::Fails(1),
            "The driver did not take the change.\nBy hand: open a terminal as administrator in the bin folder of the install and run: .\\jaxe.exe nv-profile --mb 2048",
        ),
        // The helper's word alone is not enough.
        (
            Prompt::Fails(0),
            "The driver did not take the change.\nBy hand: open a terminal as administrator in the bin folder of the install and run: .\\jaxe.exe nv-profile --mb 2048",
        ),
    ];
    for (prompt, expected) in cases {
        let driver = Fake::new(FREE, prompt);
        let ui = Script::answering(&[Some(0)]);
        let result = change(&driver, Act::Set, None, &ui, &|| false);
        assert_eq!(english(&result), expected);
        assert_eq!(driver.asked(), ["nv-profile --mb 2048"]);
        assert_eq!(driver.status(), FREE);
    }
    // It was changed, but the helper said that it failed: not called done either.
    let driver = Fake::new(FREE, Prompt::Works(1));
    let ui = Script::answering(&[Some(0)]);
    let result = change(&driver, Act::Set, None, &ui, &|| false);
    assert!(english(&result).starts_with("The driver did not take the change."));
}

#[test]
fn a_state_that_is_not_understood_or_not_the_launchers_is_left_alone() {
    let foreign = Reading::NotSet { foreign: true };
    for (now, act) in [
        (Reading::Unknown, Act::Set),
        (Reading::Unknown, Act::Remove),
        (Reading::Absent, Act::Set),
        (foreign, Act::Set),
        (set(512, true), Act::Set),
        (set(2048, true), Act::Remove),
        (set(2048, false), Act::Set),
        (FREE, Act::Remove),
    ] {
        let driver = Fake::new(now, Prompt::Works(0));
        // Nobody is asked: a question would fail the test.
        let ui = Script::default();
        let result = change(&driver, act, None, &ui, &|| false);
        assert_eq!(
            english(&result),
            "The driver's state is not what this page showed. Nothing was changed.",
            "{now:?}"
        );
        assert_eq!(driver.asked(), [""; 0]);
        // After a crash that is no failure: there is just nothing to offer.
        let first = Some(text!("reports.driverStopped"));
        assert_eq!(change(&driver, act, first, &ui, &|| false), Ok(None));
        assert_eq!(ui.told(), [""; 0]);
    }
}

#[test]
fn the_profile_is_removed_from_the_same_place() {
    let driver = Fake::new(set(2048, false), Prompt::Works(0));
    let ui = Script::answering(&[Some(0)]);
    let result = change(&driver, Act::Remove, None, &ui, &|| false);
    assert_eq!(
        english(&result),
        "The profile is removed. The driver's own shader heap of 512 MiB counts again from the next start of the game."
    );
    assert_eq!(driver.asked(), ["nv-profile --remove"]);
    assert_eq!(driver.status(), FREE);
    let question = ui.told().join("\n");
    assert!(
        question.contains("administrator") && question.contains("512 MiB"),
        "{question}"
    );
}

#[test]
fn a_cancel_before_windows_asks_changes_nothing_and_closing_ends_only_the_wait() {
    let driver = Fake::new(FREE, Prompt::Works(0));
    let ui = Script::answering(&[Some(0)]);
    ui.stop.store(true, Ordering::Relaxed);
    assert_eq!(
        change(&driver, Act::Set, None, &ui, &|| false),
        Err(Stop::Cancelled)
    );
    assert_eq!(driver.asked(), [""; 0]);

    let driver = Fake::new(FREE, Prompt::Works(0));
    let ui = Script::answering(&[Some(0)]);
    let looks = driver.looks.clone();
    let closing = || looks.get() < 2;
    assert_eq!(
        change(&driver, Act::Set, None, &ui, &closing),
        Err(Stop::Cancelled)
    );
    assert_eq!((driver.asked().len(), driver.looks.get()), (1, 1));
}

// ---- with a program in the engine's place ----

fn does<'a>(script: &'a str, steps: &'a str) -> &'a str {
    if cfg!(windows) { steps } else { script }
}

/// An install on a PC with this card, whose engine is a stand-in or missing.
fn install(name: &str, gpu: &str, does: &str) -> (Test, MutexGuard<'static, ()>) {
    // One at a time: the helpers of the launcher are known to the whole program.
    let one = process::helper_tests();
    let test = testing::ctx(name);
    test.machine.set(Hardware {
        gpu: gpu.into(),
        is_amd: gpu.contains("Radeon"),
        ..Hardware::default()
    });
    if !does.is_empty() {
        #[cfg(unix)]
        testing::program(&test.install.engine(), does);
        #[cfg(windows)]
        process::stand_in::put(&test.install.engine(), does);
    }
    (test, one)
}

const GEFORCE: &str = "NVIDIA GeForce RTX 4070";

/// What the window knows of the heap; `null` also before anything was told.
fn heap(test: &Test) -> serde_json::Value {
    test.facts().get("shaderHeap").cloned().unwrap_or_default()
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_engine_is_asked_with_its_word_and_its_answer_reaches_the_window() {
    // The stand-in on Windows cannot print a quotation mark, so this is the line without one.
    let script = format!(r#"[ "$1" = nv-profile ] && [ $# = 1 ] && echo "{NONE}" || exit 9"#);
    let steps = format!("nv-profile: out {NONE}\\n\nnv-profile: exit 0\nexit 9");
    let (test, _one) = install("heap-status", GEFORCE, does(&script, &steps));
    assert_eq!(Engine(&test.ctx).status(), FREE);
    assert_eq!(
        heap(&test),
        json!({ "state": "notSet", "mb": null, "foreign": false, "acts": ["set"], "wantMb": 2048 })
    );
}

#[test]
fn an_engine_that_fails_is_unknown_and_one_without_the_word_or_no_engine_shows_nothing() {
    let old = does(
        "echo \"error: unrecognized subcommand 'nv-profile'\" >&2; exit 2",
        "err error: unrecognized subcommand 'nv-profile'\nexit 2",
    );
    let script = format!(r#"echo "{NONE}"; exit 1"#);
    let steps = format!("nv-profile: out {NONE}\\n\nexit 1");
    let failing = does(&script, &steps);
    for (name, does, reading) in [
        ("heap-old", old, Reading::Absent),
        ("heap-missing", "", Reading::Absent),
        ("heap-failing", failing, Reading::Unknown),
    ] {
        let (test, _one) = install(name, GEFORCE, does);
        assert_eq!(Engine(&test.ctx).status(), reading, "{name}");
        let fact = &heap(&test);
        if reading == Reading::Absent {
            assert!(fact.is_null(), "{name}: {fact}");
        } else {
            assert_eq!(fact["state"], "unknown", "{name}");
            assert_eq!(fact["acts"], json!([]), "{name}");
        }
    }
}

#[test]
fn without_an_nvidia_card_the_driver_is_not_asked_and_nothing_is_shown() {
    let script = format!(r#"touch asked; echo "{NONE}""#);
    let steps = format!("write asked\nnv-profile: out {NONE}\\n");
    for (name, gpu) in [
        ("heap-radeon", "AMD Radeon RX 9070 XT"),
        ("heap-intel", "Intel(R) Arc(TM) A770 Graphics"),
        ("heap-none", ""),
    ] {
        let (test, _one) = install(name, gpu, does(&script, &steps));
        refresh(&test.ctx);
        check(&test.ctx);
        assert!(heap(&test).is_null(), "{name}");
        // Not even a click that somehow came through.
        let ui = Script::default();
        assert!(
            matches!(job(&test.ctx, Act::Set, &ui), Err(Stop::Failed(_))),
            "{name}"
        );
        thread::sleep(Duration::from_millis(300));
        assert!(!test.install.bin().join("asked").exists(), "{name}");
        // A reading from before the card was changed is not shown either.
        let engine = stamp(&test.install.engine());
        memory(&test.ctx, |m| m.heap = Some((FREE, engine)));
        refresh(&test.ctx);
        assert!(heap(&test).is_null(), "{name}");
    }
}

#[test]
fn with_an_nvidia_card_the_driver_is_asked_once_by_itself() {
    let script = format!(r#"echo x >> asked; echo "{NONE}""#);
    let steps = format!("pipes asked\nnv-profile: out {NONE}\\n");
    let (test, _one) = install("heap-once", GEFORCE, does(&script, &steps));
    assert!(
        test.facts()
            .get("shaderHeap")
            .is_none_or(|fact| fact.is_null())
    );
    refresh(&test.ctx);
    wait_for("the answer", || heap(&test)["state"] == "notSet");
    assert_eq!(heap(&test)["acts"], json!(["set"]));
    wait_for("its end", || !memory(&test.ctx, |m| m.heap_asked));
    let asked = std::fs::read(test.install.bin().join("asked")).unwrap();
    refresh(&test.ctx);
    refresh(&test.ctx);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        std::fs::read(test.install.bin().join("asked")).unwrap(),
        asked
    );
}

#[test]
fn the_helper_is_not_taken_for_a_game_while_it_runs() {
    let script = format!(r#"sleep 2; echo "{NONE}""#);
    let steps = format!("sleep 2000\nnv-profile: out {NONE}\\n");
    let (test, _one) = install("heap-helper", GEFORCE, does(&script, &steps));
    let ctx = test.ctx.clone();
    let asking = thread::spawn(move || Engine(&ctx).status());
    wait_for("the helper", || !process::helper_ids().is_empty());
    let id = process::helper_ids()[0];
    // It runs, under the game's name, and is not counted.
    assert!(!process::wait_gone(&[id], Duration::ZERO));
    assert!(!process::running(&process::ENGINES).contains(&id));
    assert!(!process::running(&process::ALL_ENGINES).contains(&id));
    assert_eq!(asking.join().unwrap(), FREE);
    assert!(!process::helper_ids().contains(&id));
}

#[test]
fn a_click_reaches_no_administrator_question_in_a_test() {
    let script = format!(r#"echo "{NONE}""#);
    let steps = format!("nv-profile: out {NONE}\\n");
    let (test, _one) = install("heap-job", GEFORCE, does(&script, &steps));
    let ui = Script::answering(&[Some(0)]);
    let result = job(&test.ctx, Act::Set, &ui);
    assert!(
        english(&result)
            .starts_with("Nothing was changed: the engine could not be started as administrator.")
    );
    assert_eq!(heap(&test)["state"], "notSet");
}

/// An update brings an engine that knows the word, or the first one at all.
#[test]
fn another_engine_file_is_asked_again() {
    let (test, _one) = install("heap-update", GEFORCE, "");
    refresh(&test.ctx);
    wait_for("its end", || {
        memory(&test.ctx, |m| m.heap.is_some() && !m.heap_asked)
    });
    assert!(heap(&test).is_null(), "no engine yet");
    let script = format!(r#"echo "{NONE}""#);
    let steps = format!("nv-profile: out {NONE}\\n");
    #[cfg(unix)]
    testing::program(&test.install.engine(), &script);
    #[cfg(windows)]
    process::stand_in::put(&test.install.engine(), &steps);
    let _ = (&script, &steps);
    refresh(&test.ctx);
    wait_for("the answer", || heap(&test)["state"] == "notSet");
}

/// It may be replacing the engine.
#[test]
fn the_driver_is_not_asked_beside_other_work() {
    let script = format!(r#"touch asked; echo "{NONE}""#);
    let steps = format!("write asked\nnv-profile: out {NONE}\\n");
    let (test, _one) = install("heap-busy", GEFORCE, does(&script, &steps));
    let (go, wait) = mpsc::channel::<()>();
    crate::job::start(&test.ctx, "test.other", move |_, _| {
        let _ = wait.recv();
        Ok(None)
    })
    .unwrap();
    check(&test.ctx);
    thread::sleep(Duration::from_millis(400));
    assert!(!test.install.bin().join("asked").exists());
    assert!(
        test.facts()
            .get("shaderHeap")
            .is_none_or(|fact| fact.is_null())
    );
    go.send(()).unwrap();
    wait_for("the answer", || heap(&test)["state"] == "notSet");
}

fn questions(test: &Test) -> Vec<serde_json::Value> {
    let events = test.events().into_iter().map(|(_, event)| event);
    events.filter(|event| event["type"] == "question").collect()
}

/// What the buttons of the page send: the real action, its job, its question and its end.
#[test]
fn the_pages_buttons_reach_the_question_and_the_check() {
    use crate::actions::{Refusal, run};
    let script = format!(r#"echo "{NONE}""#);
    let steps = format!("nv-profile: out {NONE}\\n");
    let (test, _one) = install("heap-action", GEFORCE, does(&script, &steps));
    for bad in [
        json!(null),
        json!({ "act": "Set" }),
        json!({ "act": "--mb 4096" }),
    ] {
        assert_eq!(run(&test.ctx, "fixes.heap", bad), Err(Refusal::Unknown));
    }
    assert!(!test.jobs.busy());

    assert_eq!(
        run(&test.ctx, "fixes.heapCheck", json!(null)),
        Ok(json!(null))
    );
    wait_for("the answer", || heap(&test)["state"] == "notSet");

    let id = run(&test.ctx, "fixes.heap", json!({ "act": "set" })).unwrap();
    wait_for("the question", || !questions(&test).is_empty());
    let question = &questions(&test)[0];
    assert_eq!(question["id"], id);
    assert_eq!(question["question"]["lines"][0]["key"], "fixes.heapAskSet");
    assert_eq!(question["question"]["buttons"][1]["key"], "ui.btn.Cancel");
    // Cancel, the second button.
    let number = question["number"].as_u64().unwrap();
    test.jobs.answer(id.as_u64().unwrap(), number, Some(1));
    wait_for("its end", || !test.jobs.busy());
    let ended = test.events().into_iter().map(|(_, event)| event);
    let ended: Vec<_> = ended.filter(|event| event["type"] == "ended").collect();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0]["name"], "fixes.heap");
    assert_eq!(ended[0]["outcome"], "cancelled");

    // Not what the page showed: nobody is asked, and the player is told.
    run(&test.ctx, "fixes.heap", json!({ "act": "remove" })).unwrap();
    wait_for("its end", || !test.jobs.busy());
    assert_eq!(questions(&test).len(), 1);
    let last = test.events().pop().unwrap().1;
    assert_eq!(last["outcome"], "failed");
}

#[test]
fn without_a_window_a_crash_asks_nothing_of_the_driver() {
    let script = format!(r#"touch asked; echo "{NONE}""#);
    let steps = format!("write asked\nnv-profile: out {NONE}\\n");
    let (test, _one) = install("heap-console", GEFORCE, does(&script, &steps));
    offer_after_crash(&test.ctx, &crate::ui::Console);
    assert!(!test.install.bin().join("asked").exists());
}

#[test]
fn an_assistant_that_looks_at_the_fixes_does_not_start_the_engine() {
    let script = format!(r#"touch asked; echo "{NONE}""#);
    let steps = format!("write asked\nnv-profile: out {NONE}\\n");
    let (test, _one) = install("heap-look", GEFORCE, does(&script, &steps));
    let asked = test.install.bin().join("asked");
    crate::fixes::look(&test.ctx);
    // `check` marks itself before its thread starts.
    assert!(!memory(&test.ctx, |m| m.heap_asked) && !asked.exists());
    crate::fixes::refresh(&test.ctx);
    wait_for("the window's look", || asked.exists());
}

#[test]
fn the_outcome_after_a_crash_is_told_although_the_player_pressed_cancel_meanwhile() {
    let failed = || Err(Stop::Failed(vec![text!("fixes.heapFailed")]));
    let done = || Ok(Some(text!("fixes.heapDone", &WANT_MB)));
    for (outcome, begins) in [
        (done as fn() -> Done<Option<Text>>, "NVIDIA's shader heap"),
        (failed, "The driver did not take"),
    ] {
        for cancelled in [false, true] {
            let ui = Script::answering(&[Some(0)]);
            ui.stop.store(cancelled, Ordering::Relaxed);
            tell(outcome(), &ui);
            assert!(ui.told()[0].starts_with(begins), "{:?}", ui.told());
            // A question takes the answer; after Cancel nobody could give one.
            assert_eq!(ui.answers.lock().unwrap().len(), usize::from(cancelled));
        }
    }
    let ui = Script::default();
    tell(Err(Stop::Cancelled), &ui);
    tell(Ok(None), &ui);
    assert!(ui.told().is_empty());
}
