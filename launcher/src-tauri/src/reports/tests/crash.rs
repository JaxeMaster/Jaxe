//! The queue of ended runs, and what happens with the player's answers.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::actions::Refusal;
use crate::hardware::Hardware;
use crate::play::presence;
use crate::reports::look::ticks;
use crate::reports::relay::Relay;
use crate::reports::tests::*;
use crate::reports::{after_run, next_run};
use crate::testing::{self, Test};

/// An install whose run crashed, with a relay that gives these answers. The launcher has a window.
fn crashed_install(name: &str, ini: &str, answers: Vec<String>) -> (Test, Server, PathBuf) {
    let server = Server::new(answers);
    let (test, log) = crashed_with(name, ini, server.relay());
    (test, server, log)
}

fn crashed_with(name: &str, ini: &str, relay: Relay) -> (Test, PathBuf) {
    let test = install(name);
    test.machine.set(Hardware::default());
    let log = put(
        &test,
        "jaxe/logs/run-20261217-205432.log.err",
        format!("{DEVICE_REMOVED}\r\n"),
        at(100),
    );
    test.file(
        "jaxe/jaxe.ini",
        format!("TesterKey=jxt_made_up_key_0000001\r\nCrashSeen=5\r\n{ini}"),
    );
    outside(&test, |outside| {
        outside.relay = relay;
        outside.pause = Duration::from_millis(50);
    });
    test.reports.checks.asking.store(true, Ordering::Relaxed);
    (test, log)
}

fn run_of(log: &Path, code: Option<i32>) -> Ended {
    Ended {
        log: Some(log.to_owned()),
        code,
        started: Some(at(90)),
        process: 44,
    }
}

const LOGIN: &str = "jxt_fx_made_up_login_0000001";

/// Like the next start of the launcher: a new one with the same install, and what it asks.
fn next_start(test: &Test, name: &str) -> (Test, bool) {
    let next = install(name);
    next.machine.set(Hardware::default());
    let log = "jaxe/logs/run-20261217-205432.log.err";
    put(&next, log, format!("{DEVICE_REMOVED}\r\n"), at(100));
    next.file("jaxe/jaxe.ini", fs::read(test.install.ini()).unwrap());
    outside(&next, |_| {});
    let asks = start(&next).starts_with("detected");
    (next, asks)
}

/// The launcher starts, and what it notes first. It does not look while the game runs, and another test can have
/// started its stand-in for one: then again.
fn start(test: &Test) -> String {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let before = notes(test).len();
        startup(&test.ctx);
        until("look", || notes(test).len() > before);
        let first = notes(test).remove(before);
        if first != super::DEFER {
            return first;
        }
        assert!(Instant::now() < deadline, "a game runs all the time");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The open question: its job, its number and its lines and buttons.
fn question_of(test: &Test, number: usize) -> (u64, u64, Vec<String>, Vec<String>) {
    let all = || {
        let events = test.events().into_iter().map(|(_, event)| event);
        events
            .filter(|event| event["type"] == "question")
            .collect::<Vec<_>>()
    };
    until("question", || all().len() >= number);
    let event = &all()[number - 1];
    let texts = |list: &Value| list.as_array().unwrap().iter().map(english).collect();
    let question = &event["question"];
    let of = |name: &str| event[name].as_u64().unwrap();
    (
        of("id"),
        of("number"),
        texts(&question["lines"]),
        texts(&question["buttons"]),
    )
}

/// Presses the button with this text.
fn press(test: &Test, number: usize, button: &str) -> Vec<String> {
    let (id, question, lines, buttons) = question_of(test, number);
    let at = buttons.iter().position(|b| b == button);
    assert!(at.is_some(), "{button} is not among {buttons:?}");
    test.jobs.answer(id, question, at);
    lines
}

/// What `crash-prompt.log` says, without the times.
fn notes(test: &Test) -> Vec<String> {
    let log = fs::read_to_string(test.install.logs().join("launcher/crash-prompt.log"));
    let log = log.unwrap_or_default();
    log.lines()
        .map(|line| line.split_once("Z ").unwrap().1.to_owned())
        .collect()
}

fn idle(test: &Test) {
    until("end", || {
        !test.reports.checks.queue().working && !test.jobs.busy()
    });
}

fn sent() -> Vec<String> {
    vec![answer(200, "{\"ok\":true}")]
}

const CAPTURE: &str = "Capture extra GPU data for the next game only";

#[test]
fn a_crash_is_asked_about_and_sent_once() {
    let (test, server, log) = crashed_install("crash-send", "", sent());
    after_run(&test.ctx, run_of(&log, Some(-1_073_741_819)));
    let (_, _, lines, _) = question_of(&test, 1);
    assert!(
        lines[0].starts_with("The game closed unexpectedly."),
        "{lines:?}"
    );
    assert_eq!(lines.last().unwrap(), "Exit code 0xC0000005");
    assert_eq!(server.texts(), [""; 0], "sent before the answer");
    assert!(presence::is_crashed(&test.ctx));
    press(&test, 1, "Send report");
    assert_eq!(press(&test, 2, "No")[0], CAPTURE);
    assert_eq!(press(&test, 3, "OK"), ["Sent. Thank you!"]);
    idle(&test);
    let sent = server.texts();
    assert!(
        sent.len() == 1
            && sent[0].contains("\"kind\":\"crash\"")
            && sent[0].contains("run-20261217-205432.log.err")
    );
    assert_eq!(test.settings().get("CrashSeen"), ticks(at(100)).to_string());
    assert!(test.settings().is("CrashData", "Off"));
    assert_eq!(
        notes(&test),
        [
            "detected: fatal log, exit 0xC0000005, attempt 1",
            "delivery accepted"
        ]
    );
    assert!(!all_told(&test).contains("jxt_"));
    // The next look, with the launcher's next start, does not ask again.
    assert_eq!(start(&test), "skip: already handled, exit unknown");
    idle(&test);
}

#[test]
fn nothing_is_sent_without_the_players_yes() {
    let answers = [
        ("Ask", "Cancel", "dismissed"),
        ("Ask", "Save logs", "local save selected"),
        ("Never", "Save logs", "local save selected"),
        ("Never", "Cancel", "dismissed"),
    ];
    for (i, (reports, button, noted)) in answers.into_iter().enumerate() {
        let ini = format!("CrashReports={reports}\r\nCrashData=Next game\r\n");
        let (test, server, log) = crashed_install(&format!("crash-consent-{i}"), &ini, sent());
        after_run(&test.ctx, run_of(&log, None));
        let (_, _, lines, buttons) = question_of(&test, 1);
        assert_eq!(
            buttons.contains(&"Send report".to_owned()),
            reports == "Ask"
        );
        if reports == "Never" {
            assert_eq!(
                lines,
                [
                    "The game closed unexpectedly.",
                    "Save logs to your desktop for a bug report?"
                ]
            );
        }
        press(&test, 1, button);
        let saves = button == "Save logs";
        if saves {
            assert!(press(&test, 2, "OK")[0].starts_with("Logs saved"));
        }
        idle(&test);
        assert_eq!(test.install.root.join("Desktop").exists(), saves);
        assert_eq!(notes(&test).last().unwrap(), noted);
        assert_eq!(test.settings().get("CrashSeen"), ticks(at(100)).to_string());
        assert_eq!(server.texts(), [""; 0]);
    }
}

#[test]
fn an_automatic_report_only_speaks_up_when_it_fails() {
    let answers = vec![answer(500, ""), answer(200, "{\"ok\":true}")];
    let (test, server, log) = crashed_install("crash-always", "CrashReports=Always\r\n", answers);
    after_run(&test.ctx, run_of(&log, None));
    let lines = press(&test, 1, "Retry");
    assert_eq!(
        lines,
        [
            "Delivery could not be confirmed (http 500). Tools > Save Logs saves the logs to your desktop.",
            "You can retry or save the logs to your desktop."
        ]
    );
    assert_eq!(press(&test, 2, "OK"), ["Sent. Thank you!"]);
    idle(&test);
    assert_eq!(server.asked().len(), 2);
    assert_eq!(
        notes(&test)[1..],
        ["delivery failed: http 500", "delivery accepted"]
    );
    assert!(all_told(&test).contains("msg.gpuCrashTip"));

    let (test, server, log) = crashed_install(
        "crash-always-well",
        "CrashReports=Always\r\nCrashData=Next game\r\n",
        sent(),
    );
    after_run(&test.ctx, run_of(&log, None));
    until("report", || server.asked().len() == 1);
    idle(&test);
    assert!(!all_told(&test).contains("question") && !all_told(&test).contains("toast"));
    assert_eq!(test.settings().get("CrashSeen"), ticks(at(100)).to_string());
}

#[test]
fn a_full_limit_and_a_refused_key_offer_no_retry() {
    let refusal = |word: &str| answer(429, &json!({ "ok": false, "error": word }).to_string());
    let cases = [
        ("rate_limited", LOGIN, "Not sent. This connection", LOGIN),
        ("daily_limit", LOGIN, "", LOGIN),
        (
            "bad_tester_key",
            LOGIN,
            "Not sent: your tester login has ended, and",
            "",
        ),
        // What an earlier launcher took stays.
        (
            "bad_tester_key",
            "jxt_made_up_key_0000001",
            "Not sent: your tester login has ended. Log in again",
            "jxt_made_up_key_0000001",
        ),
    ];
    for (i, (word, key, told, left)) in cases.into_iter().enumerate() {
        // A second report would get an answer, but there must be none.
        let answers = vec![refusal(word), answer(200, "{\"ok\":true}")];
        let (test, server, log) = crashed_install(
            &format!("crash-refused-{i}"),
            "CrashReports=Always\r\n",
            answers,
        );
        test.change(&[("TesterKey", key)]).unwrap();
        after_run(&test.ctx, run_of(&log, None));
        let (_, _, lines, buttons) = question_of(&test, 1);
        assert_eq!(buttons, ["Save logs", "Cancel"], "{word}");
        assert!(lines[0].starts_with(told), "{lines:?}");
        assert_eq!(
            lines.last().unwrap(),
            "Save the logs to your desktop instead?"
        );
        press(&test, 1, "Save logs");
        assert!(press(&test, 2, "OK")[0].starts_with("Logs saved"));
        idle(&test);
        assert_eq!(test.settings().get("TesterKey"), left);
        let asked = server.texts();
        assert!(asked.len() == 1 && asked[0].contains(key), "{word}");
    }
}

#[test]
fn a_question_that_is_open_when_the_launcher_closes_comes_again() {
    for (i, reports) in ["Ask", "Never"].into_iter().enumerate() {
        let (test, server, log) = crashed_install(
            &format!("crash-close-{i}"),
            &format!("CrashReports={reports}\r\n"),
            sent(),
        );
        after_run(&test.ctx, run_of(&log, None));
        question_of(&test, 1);
        test.jobs.close();
        idle(&test);
        assert_eq!(test.settings().get("CrashSeen"), "5");
        assert_eq!(server.texts(), [""; 0]);
        assert_eq!(notes(&test).len(), 1);
    }
    // The same while an automatic report is on its way.
    let (test, server, log) = crashed_install(
        "crash-close-always",
        "CrashReports=Always\r\n",
        vec![SILENCE.to_owned()],
    );
    after_run(&test.ctx, run_of(&log, None));
    until("report", || server.asked().len() == 1);
    test.jobs.close();
    idle(&test);
    assert_eq!(test.settings().get("CrashSeen"), "5");
}

#[test]
fn a_crash_is_asked_about_again_when_the_launcher_closes_before_it_was_sent() {
    // While the second question is open, on the way to the relay, and at the question after a failure.
    let failing = || vec![answer(500, "")];
    let cases: [(&str, Vec<String>, usize, usize); 4] = [
        ("second", sent(), 2, 0),
        ("sending", vec![SILENCE.to_owned()], 2, 1),
        ("retry", failing(), 3, 1),
        ("cancelled", sent(), 2, 0),
    ];
    for (name, answers, questions, reports) in cases {
        let (test, server, log) = crashed_install(&format!("crash-again-{name}"), "", answers);
        after_run(&test.ctx, run_of(&log, None));
        press(&test, 1, "Send report");
        question_of(&test, 2);
        if name == "sending" || name == "retry" {
            press(&test, 2, "No");
            until("report", || server.asked().len() == 1);
        }
        question_of(&test, questions);
        if name == "cancelled" {
            test.jobs.cancel();
        } else {
            test.jobs.close();
        }
        idle(&test);
        assert_eq!(test.settings().get("CrashSeen"), "5", "{name}");
        assert_eq!(server.asked().len(), reports, "{name}");
        let (next, asks) = next_start(&test, &format!("crash-again-{name}-next"));
        assert!(asks, "{name}: {:?}", notes(&next));
        press(&next, 1, "Cancel");
        idle(&next);
    }
}

#[test]
fn a_dismissed_question_about_gpu_data_is_a_no() {
    let (test, server, log) = crashed_install("crash-dismissed", "", sent());
    after_run(&test.ctx, run_of(&log, None));
    press(&test, 1, "Send report");
    let (id, number, lines, _) = question_of(&test, 2);
    assert_eq!(lines[0], CAPTURE);
    test.jobs.answer(id, number, None);
    press(&test, 3, "OK");
    idle(&test);
    assert_eq!(server.asked().len(), 1);
    assert_eq!(test.settings().get("CrashSeen"), ticks(at(100)).to_string());
    assert!(test.settings().is("CrashData", "Off"));
    assert!(!next_start(&test, "crash-dismissed-next").1);
}

#[test]
fn a_report_the_player_gives_up_is_not_asked_about_again() {
    // It is out when Cancel comes, and one of them arrives.
    let answers = [
        (200, "{\"ok\":true}", "msg.reportSent"),
        (500, "", "msg.reportFail"),
    ];
    for (status, body, told) in answers {
        let held = Held::new(answer(status, body));
        let name = format!("crash-give-up-{status}");
        let relay = held.relay.clone();
        let (test, log) = crashed_with(&name, "CrashReports=Always\r\n", relay);
        after_run(&test.ctx, run_of(&log, None));
        held.arrived();
        test.jobs.cancel();
        until("step", || all_told(&test).contains("reports.alreadyOut"));
        held.answer();
        idle(&test);
        assert!(all_told(&test).contains(told), "{status}");
        assert!(!all_told(&test).contains("question"), "{status}");
        assert_eq!(test.settings().get("CrashSeen"), ticks(at(100)).to_string());
    }
}

#[test]
fn a_report_of_an_exit_code_alone_has_no_logs() {
    let started = |log: Option<PathBuf>, seconds| Ended {
        log,
        code: Some(-1_073_741_819),
        started: Some(at(seconds)),
        process: 44,
    };
    // The only log is from a game before this one.
    for (name, with_log) in [("crash-exit-only", false), ("crash-exit-log", true)] {
        let (test, server, log) = crashed_install(name, "CrashReports=Always\r\n", sent());
        let log = with_log.then_some(log);
        let seconds = if with_log { 90 } else { 5000 };
        // Saved while the game ran. It must not go out by itself.
        let settings = "local/jaxe/data/ABCD/settings.ini";
        put(&test, settings, "x=1", at(seconds + 5));
        after_run(&test.ctx, started(log, seconds));
        until("report", || server.asked().len() == 1);
        idle(&test);
        let sent = server.texts().remove(0);
        assert!(sent.contains("\"kind\":\"crash\""));
        assert_eq!(sent.contains("name=\"logs\""), with_log, "{name}");
        assert_eq!(sent.contains("run-20261217-205432"), with_log, "{name}");
        assert_eq!(
            sent.contains("Game exited unexpectedly (0xC0000005)"),
            !with_log,
            "{name}"
        );
    }
}

#[test]
fn the_player_can_ask_for_gpu_data_and_the_amd_fix() {
    let (test, _server, log) = crashed_install("crash-amd", "", sent());
    test.machine.set(Hardware {
        is_amd: true,
        generation: Gen::Rdna3,
        ..Hardware::default()
    });
    after_run(&test.ctx, run_of(&log, None));
    press(&test, 1, "Send report");
    assert_eq!(press(&test, 2, "Yes")[0], CAPTURE);
    press(&test, 3, "OK");
    assert!(press(&test, 4, "Yes")[0].contains("graphics driver stopping the game"));
    idle(&test);
    let settings = test.settings();
    assert!(settings.is("CrashData", "Next game") && settings.is("CrashFix", "On (all AMD cards)"));
    assert!(notes(&test).contains(&"GPU capture requested for next game".to_owned()));
}

/// The engine's answer for a driver that has its own 512 MiB, from a program in the engine's place.
fn nvidia_install(name: &str) -> (Test, Server, PathBuf, std::sync::MutexGuard<'static, ()>) {
    // The helpers of the launcher are known to the whole program, and other tests count them.
    let one = crate::process::helper_tests();
    let (test, server, log) = crashed_install(name, "CrashData=Next game\r\n", sent());
    test.machine.set(Hardware {
        gpu: "NVIDIA GeForce RTX 3060".into(),
        ..Hardware::default()
    });
    let line = "jaxe.exe: in no profile, shader heap not set (the driver's 512 MiB)";
    #[cfg(unix)]
    testing::program(&test.install.engine(), &format!("echo \"{line}\""));
    #[cfg(windows)]
    crate::process::stand_in::put(
        &test.install.engine(),
        &format!("nv-profile: out {line}\\n"),
    );
    (test, server, log, one)
}

#[test]
fn after_a_device_removed_crash_an_nvidia_card_is_offered_the_shader_heap() {
    let (test, _server, log, _one) = nvidia_install("crash-nvidia");
    after_run(&test.ctx, run_of(&log, None));
    press(&test, 1, "Send report");
    press(&test, 2, "OK");
    let (_, _, lines, buttons) = question_of(&test, 3);
    assert!(
        lines[0].contains("graphics driver stopping the game"),
        "{lines:?}"
    );
    assert!(lines[1].starts_with("Raise NVIDIA's shader heap for the game to 2048 MiB?"));
    let all = lines.join("\n");
    assert!(
        all.contains("administrator rights") && all.contains("To undo it"),
        "{all}"
    );
    assert!(all.contains("has not been verified"), "{all}");
    assert_eq!(buttons, ["Set to 2048 MiB", "Cancel"]);
    // No AMD fix on this card, and nothing set by a No.
    press(&test, 3, "Cancel");
    idle(&test);
    let questions = test
        .events()
        .into_iter()
        .filter(|(_, e)| e["type"] == "question");
    assert_eq!(questions.count(), 3);
    assert!(test.settings().is("CrashFix", "Auto"));
    assert_eq!(test.facts()["shaderHeap"]["state"], "notSet");
}

/// A yes goes on to Windows' question, which no test reaches: the launcher says that nothing was changed.
#[test]
fn a_yes_to_the_shader_heap_goes_to_windows_and_its_outcome_is_told() {
    let (test, _server, log, _one) = nvidia_install("crash-nvidia-yes");
    after_run(&test.ctx, run_of(&log, None));
    press(&test, 1, "Send report");
    press(&test, 2, "OK");
    press(&test, 3, "Set to 2048 MiB");
    let lines = press(&test, 4, "OK");
    assert!(
        lines[0]
            .starts_with("Nothing was changed: the engine could not be started as administrator.")
    );
    idle(&test);
    assert_eq!(test.facts()["shaderHeap"]["state"], "notSet");
}

/// Set already, in a profile of the player's own, an engine without the word: nothing more is asked.
#[test]
fn a_shader_heap_that_needs_nothing_is_not_offered() {
    let (test, _server, log, _one) = nvidia_install("crash-nvidia-old");
    #[cfg(unix)]
    testing::program(&test.install.engine(), "exit 2");
    #[cfg(windows)]
    crate::process::stand_in::put(&test.install.engine(), "exit 2");
    after_run(&test.ctx, run_of(&log, None));
    press(&test, 1, "Send report");
    press(&test, 2, "OK");
    idle(&test);
    let questions = test
        .events()
        .into_iter()
        .filter(|(_, e)| e["type"] == "question");
    assert_eq!(questions.count(), 2);
    assert!(test.facts()["shaderHeap"].is_null());
}

/// A start reads the settings once, so an answer beside it would only count for the next one.
#[test]
fn no_start_runs_beside_the_question_so_the_next_one_has_the_answer() {
    let (test, _server, log) = crashed_install("crash-start", "", sent());
    test.machine.set(Hardware {
        is_amd: true,
        generation: Gen::Rdna3,
        ..Hardware::default()
    });
    after_run(&test.ctx, run_of(&log, None));
    for (number, button) in [(1, "Send report"), (2, "Yes"), (3, "OK"), (4, "Yes")] {
        question_of(&test, number);
        for name in ["play", "preview", "resume"] {
            let answer = crate::start::action(&test.ctx, name, Value::Null);
            assert!(matches!(answer, Err(Refusal::Busy)), "{name}");
        }
        press(&test, number, button);
    }
    idle(&test);
    // What `start::play::launch` reads now.
    assert!(test.settings().is("CrashFix", "On (all AMD cards)"));
}

#[test]
fn the_question_waits_for_other_work_and_belongs_to_the_older_game() {
    let (test, server, log) = crashed_install("crash-later", "CrashData=Next game\r\n", sent());
    let (go, wait) = channel::<()>();
    job::start(&test.ctx, "test.other", move |_, _| {
        let _ = wait.recv();
        Ok(None)
    })
    .unwrap();
    after_run(&test.ctx, run_of(&log, None));
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!all_told(&test).contains("question"));
    // Another game starts meanwhile, and its log is the newest now.
    next_run(&test.ctx, at(200));
    put(
        &test,
        "jaxe/logs/run-20261218-000000.log.err",
        "INFO started",
        at(300),
    );
    go.send(()).unwrap();
    let lines = press(&test, 1, "Send report");
    assert!(lines[0].starts_with("The game closed unexpectedly."));
    assert_eq!(
        lines[1],
        "This is about an earlier game session, not the latest one."
    );
    press(&test, 2, "OK");
    idle(&test);
    let sent = server.texts().remove(0);
    assert!(sent.contains("run-20261217-205432.log.err") && !sent.contains("run-20261218"));
    assert_eq!(notes(&test)[0], "defer: next game started");
    assert_eq!(test.settings().get("CrashSeen"), ticks(at(100)).to_string());
}

#[test]
fn a_log_that_comes_late_is_waited_for_and_a_quiet_end_is_not_asked_about() {
    let (test, _server, log) = crashed_install("crash-late", "CrashData=Next game\r\n", vec![]);
    put(&test, "jaxe/logs/run-20261217-205432.log.err", "", at(100));
    after_run(&test.ctx, run_of(&log, None));
    until("first look", || !notes(&test).is_empty());
    put(
        &test,
        "jaxe/logs/run-20261217-205432.log.err",
        "INFO title: suspending (window closed)\r\n",
        at(101),
    );
    idle(&test);
    let notes_now = notes(&test);
    assert_eq!(notes_now[0], "retry 1: waiting for logs, exit unknown");
    assert_eq!(notes_now.last().unwrap(), "skip: normal quit, exit unknown");
    assert!(!all_told(&test).contains("question"));
    // Two games that end one after the other are both looked at.
    put(
        &test,
        "jaxe/logs/run-20261217-205432.log.err",
        DEVICE_REMOVED,
        at(102),
    );
    let other = put(
        &test,
        "jaxe/logs/run-20261217-215432.log.err",
        DEVICE_REMOVED,
        at(202),
    );
    after_run(&test.ctx, run_of(&log, None));
    after_run(
        &test.ctx,
        Ended {
            started: Some(at(150)),
            ..run_of(&other, None)
        },
    );
    press(&test, 1, "Cancel");
    press(&test, 2, "Cancel");
    idle(&test);
    assert_eq!(test.settings().get("CrashSeen"), ticks(at(202)).to_string());
}

#[test]
fn without_a_window_nobody_is_asked() {
    let (test, server, log) = crashed_install("crash-nogui", "CrashReports=Always\r\n", sent());
    test.reports.checks.asking.store(false, Ordering::Relaxed);
    after_run(&test.ctx, run_of(&log, None));
    idle(&test);
    assert_eq!(notes(&test), ["defer: game running, closing or no GUI"]);
    assert_eq!(server.texts(), [""; 0]);
    assert_eq!(test.settings().get("CrashSeen"), "5");
}

#[test]
fn the_note_starts_anew_when_it_is_long() {
    let test = testing::ctx("crash-note");
    note(&test.ctx, "one");
    note(&test.ctx, "two");
    assert_eq!(notes(&test), ["one", "two"]);
    test.file("jaxe/logs/launcher/crash-prompt.log", "x".repeat(70 << 10));
    note(&test.ctx, "three");
    assert_eq!(notes(&test), ["three"]);
}
