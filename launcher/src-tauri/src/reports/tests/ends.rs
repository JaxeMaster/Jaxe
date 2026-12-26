//! Which end is a crash, beside `Invoke-CrashCheck`.

use super::*;
use crate::hardware::Gen;
use crate::reports::crash::ask;
use crate::reports::look::{Check, Look, look, ticks};
use crate::ui::Script;

const CLEAN: &str = "INFO title: suspending (window closed)\r\n";
const LOGS: &[Option<&str>] = &[
    None,
    Some(""),
    Some("INFO started\r\n"),
    Some(CLEAN),
    Some("INFO title: suspending (quit)\r\nERROR title: calls terminate\r\n"),
    Some(DEVICE_REMOVED),
    Some(
        "WARN host device removed; ordinary diagnostics\r\njaxe: unhandled exception 0xc0000005\r\n",
    ),
    Some("Error: no replacement shaders: x\r\n"),
    Some("WARN jaxe: unhandled exception 0xc0000005 seen first\r\n"),
    Some("unreadable"),
];
const HISTORIES: &[Option<&str>] = &[
    None,
    Some("jaxe: host GPU failure: x (0x887A0006)\r\n"),
    Some("jaxe: host GPU responding again: after 5 s\r\n"),
    Some("jaxe: unhandled exception\r\n"),
    Some(""),
];

fn world(
    log: usize,
    history: usize,
    title: Option<u64>,
) -> (Test, Option<PathBuf>, Option<testing::Held>) {
    let test = install(&format!("crash-world-{log}-{history}-{title:?}"));
    test.machine.set(Hardware {
        is_amd: true,
        generation: Gen::Rdna3,
        ..Hardware::default()
    });
    let run = "jaxe/logs/run-20261217-205432.log.err";
    let path = LOGS[log].map(|content| put(&test, run, content, at(100)));
    let is_unreadable = |_: &&PathBuf| LOGS[log] == Some("unreadable");
    let unreadable = path.as_ref().filter(is_unreadable);
    let unreadable = unreadable.map(|path| testing::unreadable(path));
    let data = "local/jaxe/data/ABCD";
    fs::create_dir_all(test.dir().join(data)).unwrap();
    if let Some(record) = HISTORIES[history] {
        let time = 1_797_000_101;
        // The last of these is a file without records.
        let text = if history == 4 {
            "nothing\r\n".to_owned()
        } else {
            format!("unix time {time}, process 44\r\n{record}")
        };
        put(&test, &format!("{data}/crashes.log"), text, at(101));
    }
    if let Some(seconds) = title {
        put(
            &test,
            &format!("{data}/temp/game.crash.log"),
            "game",
            at(seconds),
        );
    }
    (test, path, unreadable)
}

struct Case {
    world: usize,
    check: Check,
    seen: i64,
    reports: &'static str,
    capture: &'static str,
}

/// An end for the run of each world. Not every one with every world, which takes PowerShell minutes.
fn cases(paths: &[Option<PathBuf>]) -> Vec<Case> {
    const REMOVED: i32 = 0x887A_0006_u32.cast_signed();
    let codes = [
        None,
        Some(0),
        Some(1),
        Some(-1_073_741_510),
        Some(-1_073_741_819),
        Some(REMOVED),
    ];
    let runs = [
        (None, None),
        (Some(90), None),
        (Some(90), Some(500)),
        (Some(100), Some(101)),
        (Some(400), None),
    ];
    let mut dice = Dice(20_261_224);
    let mut case = |world: usize, path: &Option<PathBuf>| {
        let (started, before) = runs[dice.below(runs.len())];
        let startup = started.is_none();
        let session = Session {
            path: path.clone().filter(|_| !startup && dice.below(4) > 0),
            started: started.map(at),
            before: before.map(at),
            process: started.filter(|_| dice.below(3) > 0).map(|_| 44),
        };
        Case {
            world,
            check: Check {
                id: 1,
                session,
                code: codes[dice.below(codes.len())].filter(|_| !startup),
                attempts: 1 + dice.below(3) as u32,
                startup,
            },
            seen: [0, 0, ticks(at(50)), ticks(at(100)), ticks(at(5000))][dice.below(5)],
            reports: dice.pick(&["Ask", "Never", "Always"]),
            capture: dice.pick(&["Off", "Off", "Next game"]),
        }
    };
    let mut cases: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(world, path)| case(world, path))
        .collect();
    // The last chance for a log that cannot be read, which the dice hardly give.
    let world = (LOGS.len() - 1) * HISTORIES.len() * 3;
    let mut last = case(world, &paths[world]);
    last.check = Check {
        id: 1,
        attempts: 3,
        ..Check::default()
    };
    (last.check.session.started, last.seen) = (Some(at(90)), 0);
    cases.push(last);
    cases
}

/// Paragraphs as lines.
fn flat(text: &str) -> String {
    let lines: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
    lines.join("\n")
}

/// The PowerShell launcher tells of an earlier game in place of the first sentence, always in English. Here it is a
/// sentence of its own after the translated text.
fn as_theirs(text: &str) -> String {
    let own = "\nThis is about an earlier game session, not the latest one.";
    if !text.contains(own) {
        return text.to_owned();
    }
    let earlier = "An earlier game session closed unexpectedly.";
    text.replace(own, "")
        .replacen("The game closed unexpectedly.", earlier, 1)
}

fn compare(test: &Test, case: &Case, theirs: &Value, name: &str) {
    let ini = format!(
        "CrashSeen={}\r\nCrashReports={}\r\nCrashData={}\r\nCrashFix=Auto\r\n",
        case.seen, case.reports, case.capture
    );
    // Old enough to be read at once.
    put(test, "jaxe/jaxe.ini", ini, at(0));
    let look = look(&test.ctx, &case.check);
    let (reason, retry) = match &look {
        Look::Nothing(reason) => (reason, false),
        Look::Wait(reason) => (reason, true),
        Look::Crash(crash) => (&crash.reason, false),
    };
    assert_eq!(reason, theirs["decision"].as_str().unwrap(), "{name}");
    assert_eq!(retry, theirs["retry"], "{name}");
    let asked: Vec<_> = theirs["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|text| flat(text.as_str().unwrap()))
        .collect();
    let mut offered = false;
    let mut told = vec![];
    if let Look::Crash(crash) = look {
        let exit = crash.exit.map(|_| {
            format!(
                "Game exited unexpectedly ({})",
                crash.code.as_ref().unwrap()
            )
        });
        assert_eq!(
            exit.unwrap_or_default(),
            theirs["exit"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(crash.exit == Some(false), theirs["withoutLogs"], "{name}");
        let mut answers = [Some(1); 8];
        answers[0] = Some(if case.reports == "Never" { 0 } else { 1 });
        let ui = Script::answering(&answers);
        ask(&test.ctx, &ui, &crash).unwrap_or_else(|stop| {
            // The unreadable log cannot be saved either.
            assert!(
                LOGS[LOGS.len() - 1].is_some() && name.contains("unreadable"),
                "{stop:?} {name}"
            );
            None
        });
        for text in ui.told() {
            if text.starts_with("Capture extra GPU data") || text.starts_with("GPU crash detected")
            {
                offered = true;
            } else if ![
                "Logs saved",
                "There are no logs",
                "Delivery could",
                "Could not prepare",
            ]
            .iter()
            .any(|own| text.starts_with(own))
            {
                told.push(as_theirs(&flat(&text)));
            }
        }
    }
    if name.contains("unreadable") {
        // Here the failed saving ended the questions.
        assert!(asked.starts_with(&told), "{told:?}\n{asked:?}\n{name}");
    } else {
        assert_eq!(told, asked, "{name}");
        assert_eq!(offered, theirs["offered"], "{name}");
    }
    let seen = test.settings().get("CrashSeen").to_owned();
    assert_eq!(seen, theirs["seen"].as_str().unwrap(), "{name}");
}

#[test]
fn the_same_ends_are_crashes_as_in_the_powershell_launcher() {
    let mut worlds = vec![];
    let mut paths_of = vec![];
    let mut named = vec![];
    let mut unreadable = vec![];
    for (log, content) in LOGS.iter().enumerate() {
        for (history, record) in HISTORIES.iter().enumerate() {
            for title in [None, Some(60), Some(102)] {
                let (test, path, held) = world(log, history, title);
                unreadable.extend(held);
                outside(&test, |_| {});
                worlds.push(test);
                paths_of.push(path);
                named.push(format!("{content:?}, {record:?}, {title:?}"));
            }
        }
    }
    let cases = cases(&paths_of);
    let checks: Vec<_> = cases
        .iter()
        .map(|case| {
            let paths = paths(&worlds[case.world]);
            let mut json = json!({
                "root": paths.root, "data": paths.data, "session": session_json(&case.check.session),
                "code": case.check.code, "attempts": case.check.attempts, "startup": case.check.startup,
                "seen": case.seen.to_string(), "reports": case.reports, "capture": case.capture,
            });
            json["session"]["started"] = json!(millis(case.check.session.started));
            json
        })
        .collect();
    let names = names();
    let theirs = answers(&json!({
        "user": names.user, "pc": names.pc, "domain": names.domain, "checks": checks,
        "hardware": { "Cpu": "x", "Gpu": "x", "RamGB": 1, "VramGB": 1, "IsAMD": true, "Gen": "RDNA3" },
    }));
    let theirs = theirs["checks"].as_array().unwrap();
    assert_eq!(theirs.len(), cases.len());
    let mut decisions = std::collections::BTreeMap::new();
    for their in theirs {
        let words: Vec<_> = their["decision"]
            .as_str()
            .unwrap()
            .split([',', ':'])
            .take(2)
            .collect();
        *decisions.entry(words.concat()).or_insert(0) += 1;
    }
    // Each kind of end is among them.
    assert!(decisions.len() >= 9, "{decisions:?}");
    assert!(
        decisions.contains_key("skip unreadable log"),
        "{decisions:?}"
    );
    std::thread::scope(|scope| {
        for (i, test) in worlds.iter().enumerate() {
            let (cases, named) = (&cases, &named);
            scope.spawn(move || {
                for (case, theirs) in cases.iter().zip(theirs).filter(|(case, _)| case.world == i) {
                    let of = format!(
                        "{} seen {} {} {}: {:?}",
                        named[i], case.seen, case.reports, case.capture, case.check
                    );
                    compare(test, case, theirs, &of);
                }
            });
        }
    });
}
