//! The zips and the headline of a crash, beside the PowerShell launcher's.

use super::*;

const FAILURES: &[&str] = &[
    DEVICE_REMOVED,
    "2026-12-17T20:54:34.120Z ERROR jaxe_gpu::host: host GPU device removed after 12 submissions, 3 queued; breadcrumbs: no breadcrumbs (0x887A0001); device removed: hung (0x887A0006); page fault at 0x1",
    "jaxe: host GPU failure: host GPU device removed after a submission; device removed: x 0x887a0005; list A stopped at command 0 of 9 (op 4) its pipelines {\"[compute 0123456789abcdef]\"}",
    "jaxe: host GPU failure: host GPU device removed after 7 submissions; list A stopped at command 0 of 9 (op 4); list B stopped at command 5 of 9 (op 12); command 5 (op 12): draw [vertex 0123456789abcdef, pixel fedcba9876543210]; end",
    "jaxe: host GPU failure: host GPU device removed after 7 submissions; list A stopped at command 0 of 9 (op 4) its pipelines {\"[compute 0123456789abcdef]\"}; list B stopped at command 0 of 3 (op 4)",
    "jaxe: host GPU failure: host GPU device removed while waiting (0x887A0007)",
    "jaxe: unhandled exception 0xc0000005 at 0x00007ff612345678 (read of 0x0) in C:\\Users\\ExampleTester\\x.dll",
    "jaxe: panic on thread \u{130}stanbul-1 (worker)",
    "thread 'main' panicked at src/main.rs:1:2:",
    "host abort (the process exits with code 3)",
    "ERROR jaxe::copyback: copies back: no readback buffer; stopping",
    "WARN mips: the title's branch is unknown; stopping",
    "title: calls terminate",
    "title: passed an invalid parameter to a function",
    "\u{1b}[31mERROR\u{1b}[0m something unhandled exception",
    "nothing of note",
];

/// An install with the files of several runs, measurements, a compile and the game's own reports. `lines`: how long the
/// logs are.
fn full_install(name: &str, lines: usize) -> Test {
    let test = install(name);
    let logs = |file: &str| format!("jaxe/logs/{file}");
    let head = "2026-12-17T20:54:34.120Z  INFO jaxe_gpu::overlay::threads: host processor cpu=\"Example CPU 9\" logical_threads=Some(16)\r\n\
        2026-12-17T20:54:34.121Z  INFO jaxe_gpu::host: host device: selected high-performance adapter adapter=Example RX 9 vendor=0x1002 vram_mb=16304\r\n";
    let events = "2026-12-17T20:54:35.120Z  INFO jaxe_gpu::session: boot stage=device elapsed_ms=120\r\n\
        2026-12-17T20:55:01Z  INFO jaxe_gpu::perflog: perf log: mark mark=3 frame=120 errors=0 category=stutter\r\n\
        2026-12-17T20:55:02.5Z  WARN jaxe_gpu::stall: stall: no frame begun for 12 s (frame 77); ExampleTester waits\r\n\
        2026-12-17T20:55:03Z  INFO jaxe_gpu::frame_trace: hitch attribution frame=90 interval_us=120000 signal=gpu_wait strongest_us=90000\r\n\
        2026-12-17T20:55:04Z  INFO jaxe_gpu::host: hitch totals ge100_ms=4 ge500_ms=2\r\n";
    let spikes: String = (0..40)
        .map(|i| {
            format!(
                "2026-12-17T20:56:{i:02}Z  INFO jaxe_gpu::overlay::threads: frame spike {}.0 ms (recent median 16.6 ms), GPU waits 1.0 ms, longest pipeline wait 0.0 ms. Nearby sample thread=x frame={i}\r\n",
                100 - i
            )
        })
        .collect();
    let filler = "JAXE_TEST_TOKEN=secret-value and C:\\Users\\ExampleTester\\file 192.168.0.4\r\n"
        .repeat(lines);
    for (i, stamp) in ["20261217-205432", "20261216-101010", "20261215-090909"]
        .iter()
        .enumerate()
    {
        let time = 5000 - 1000 * i as u64;
        let log = format!("{head}{events}{spikes}{filler}{DEVICE_REMOVED}\r\n");
        put(&test, &logs(&format!("run-{stamp}.log.err")), log, at(time));
        put(
            &test,
            &logs(&format!("run-{stamp}.log")),
            "TesterKey=secret\r\nout",
            at(time - 1),
        );
        let settings = format!(
            "Example CPU 7 | 16 threads | 32 GB RAM | Example RX 7 RDNA3 16 GB\r\nRX 7000 (lighter)  | x\r\nthird\r\n\
             engine=C:\\x\\jaxe.exe sha256={} rxStamp=1\r\nrelease=2026.12.17.{i} mode=play startedUtc=2026-12-17T20:54:32Z\r\nmore",
            "AB".repeat(32)
        );
        put(
            &test,
            &logs(&format!("settings-{stamp}.txt")),
            settings,
            at(time - 2),
        );
        put(
            &test,
            &logs(&format!("launcher/launcher-{stamp}.jaxe.ini")),
            "Theme=Red\r\n",
            at(time - 3),
        );
    }
    for i in 0..9 {
        put(
            &test,
            &logs(&format!("perf-{i}.txt")),
            format!("measurement {i}"),
            at(6000 + i),
        );
    }
    put(&test, &logs("extra.json"), "{}", at(7000));
    put(&test, &logs("run-[copy].log"), "x", at(7001));
    put(
        &test,
        &logs("cull-20261217-205432.bin"),
        "\u{1}\u{2}",
        at(7002),
    );
    put(&test, &logs("cull-20261217-205432.inputs"), "in", at(7002));
    put(
        &test,
        &logs("journal-20261216-101010.bin"),
        "other run",
        at(7002),
    );
    put(
        &test,
        &logs("launcher/crash-prompt.log"),
        "2026 detected\r\n",
        at(7003),
    );
    for i in 1..3 {
        for end in ["txt", "log", "err"] {
            put(
                &test,
                &logs(&format!("compile/precompile-20261217-20000{i}-123.{end}")),
                format!("compile {i}"),
                at(100 - i),
            );
        }
    }
    let data = "local/jaxe/data/ABCD";
    for i in 0..5 {
        put(
            &test,
            &format!("{data}/temp/game{i}.crash.log"),
            format!("game crash {i}"),
            at(4990 + i),
        );
    }
    put(
        &test,
        &format!("{data}/temp/\u{e9}.crash.log"),
        "another name",
        at(4980),
    );
    let unix = 1_797_000_000;
    let crashes: String = (0..6)
        .map(|i| {
            record(
                unix + 1000 * i,
                40 + i as u32,
                &format!("jaxe: unhandled exception 0xc000000{i} (x)"),
            )
        })
        .collect();
    put(&test, &format!("{data}/crashes.log"), crashes, at(5001));
    put(
        &test,
        &format!("{data}/settings.ini"),
        "resolution=1\r\n",
        at(4999),
    );
    test
}

fn hardware() -> Hardware {
    Hardware {
        cpu: "Host CPU".to_owned(),
        gpu: "Host GPU".to_owned(),
        ram_gb: 64,
        vram_gb: 24,
        ..Hardware::default()
    }
}

#[test]
fn a_bundle_has_the_files_of_the_powershell_launcher() {
    let names = Names {
        folder: folder(),
        ..names()
    };
    let test = full_install("bundle-parity", 6000);
    // An older launcher's logs, and one with nothing to choose from.
    let old = install("bundle-parity-old");
    for i in 0..8 {
        put(&old, &format!("jaxe/logs/run-old{i}.log.err"), "x", at(i));
        put(&old, &format!("jaxe/logs/note-{i}.txt"), "x", at(100 + i));
    }
    put(&old, "jaxe/logs/cull-old7.bin", "x", at(1));
    let empty = install("bundle-parity-empty");
    let logs = test.install.logs();
    let run = |stamp: &str| Some(logs.join(format!("run-{stamp}.log.err")));
    let of = |path, started, before, process| Session {
        path,
        ..session(started, before, process)
    };
    let sessions = [
        None,
        Some(of(run("20261217-205432"), None, None, None)),
        Some(of(run("20261216-101010"), Some(3900), Some(4500), Some(44))),
        Some(of(run("20261216-101010"), Some(3900), None, Some(44))),
        Some(of(run("20261201-000000"), Some(4992), None, None)),
        Some(of(None, None, None, None)),
    ];
    let mut wanted = vec![];
    for session in &sessions {
        for size in [
            Size::Whole,
            Size::Share(1 << 20),
            Size::Share(120_000),
            Size::Send(400_000),
            Size::Send(30_000),
        ] {
            wanted.push((&test, size, session.clone()));
        }
    }
    for other in [&old, &empty] {
        for size in [Size::Whole, Size::Share(120_000), Size::Send(30_000)] {
            wanted.push((other, size, None));
        }
    }
    let mut cases = cases(&names);
    cases["bundles"] = wanted
        .iter()
        .map(|(test, size, session)| {
            let Paths { root, data, temp } = paths(test);
            let (tail, compact) = match size {
                Size::Whole => (0, false),
                Size::Share(tail) => (*tail, true),
                Size::Send(tail) => (*tail, false),
            };
            json!({ "root": root, "data": data, "temp": temp, "tail": tail, "compact": compact,
                "session": session.as_ref().map(session_json) })
        })
        .collect();
    let theirs = answers(&cases);
    for ((test, size, session), theirs) in wanted.iter().zip(theirs["bundles"].as_array().unwrap())
    {
        let case = format!("{size:?} of {session:?}");
        let settings = test.settings();
        let bundle = Bundle {
            shield: Shield::new(&names),
            ..super::super::bundle(&test.ctx, &settings)
        };
        let zip = bundle.make(*size, session.as_ref(), &|| false).unwrap();
        let ours = zip.map(|zip| entries(&zip.0)).unwrap_or_default();
        let theirs: Vec<(&str, &str)> = theirs
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (entry[0].as_str().unwrap(), entry[1].as_str().unwrap()))
            .collect();
        let named: Vec<_> = ours.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            named,
            theirs.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            "{case}"
        );
        for ((name, ours), (_, theirs)) in ours.iter().zip(&theirs) {
            // Another area's part, and the line ends of the system PowerShell runs on.
            if name == "current.jaxe.ini" {
                continue;
            }
            let plain = |text: &str| {
                if name.starts_with("timeline-") {
                    text.replace("\r\n", "\n")
                } else {
                    text.to_owned()
                }
            };
            assert!(
                plain(ours) == plain(theirs),
                "{name} in {case}:\n{}\n---\n{}",
                start(ours),
                start(theirs)
            );
        }
    }
}

#[test]
fn a_crash_has_the_headline_and_context_of_the_powershell_launcher() {
    let names = Names {
        folder: folder(),
        ..names()
    };
    let shield = Shield::new(&names);
    let mut wanted = vec![];
    let mut tests = vec![];
    for (i, failure) in FAILURES.iter().enumerate() {
        let test = full_install(&format!("headline-{i}"), 200);
        let log = test.install.logs().join("run-20261217-205432.log.err");
        let old = fs::read_to_string(&log)
            .unwrap()
            .replace(DEVICE_REMOVED, failure);
        let other = FAILURES[(i + 5) % FAILURES.len()];
        fs::write(&log, format!("{old}later {other}\r\n")).unwrap();
        fs::write(
            test.install.logs().join("run-20261216-101010.log.err"),
            "no name for it",
        )
        .unwrap();
        let settings = test.install.logs().join("settings-20261217-205432.txt");
        match i % 3 {
            0 => fs::remove_file(settings).unwrap(),
            1 => {
                let polaris = fs::read_to_string(&settings)
                    .unwrap()
                    .replace("RX 7000 (lighter)", "RX 400/500 (lighter)")
                    .replace("RX 7 RDNA3 16 GB", "RX 580 Polaris 8 GB");
                fs::write(settings, polaris).unwrap();
            }
            _ => {}
        }
        let crashes = record(1_797_004_000, 44, failure) + &record(1_797_004_100, 45, other);
        fs::write(title_data(&test).join("crashes.log"), crashes).unwrap();
        let run = |stamp: &str| Some(test.install.logs().join(format!("run-{stamp}.log.err")));
        for session in [
            Session {
                path: run("20261217-205432"),
                ..Session::default()
            },
            Session {
                path: run("20261216-101010"),
                ..session(Some(3900), None, Some(44))
            },
            Session {
                path: run("20261216-101010"),
                ..session(Some(3900), Some(4100), None)
            },
            session(None, None, Some(45)),
            session(None, None, None),
        ] {
            wanted.push((i, session));
        }
        tests.push(test);
    }
    let mut cases = cases(&names);
    cases["headlines"] = wanted
        .iter()
        .map(|(i, session)| {
            let Paths { root, data, .. } = paths(&tests[*i]);
            json!({ "root": root, "data": data, "session": session_json(session) })
        })
        .collect();
    let theirs = answers(&cases);
    let (mut named, mut polaris) = (0, 0);
    for ((i, session), theirs) in wanted.iter().zip(theirs["headlines"].as_array().unwrap()) {
        let test = &tests[*i];
        let context = context(session, &test.install.logs(), &hardware(), &shield);
        let head = headline(
            session,
            &context,
            Some(&title_data(test).join("crashes.log")),
            &shield,
        )
        .unwrap();
        let known = [
            &context.version,
            &context.engine,
            &context.profile,
            &context.mode,
            &context.started,
            &context.cpu,
            &context.gpu,
            &context.ram_gb.to_string(),
            &context.vram_gb.to_string(),
        ];
        let case = format!("{} with {session:?}", FAILURES[*i]);
        assert_eq!(
            known.map(String::as_str).to_vec(),
            texts(&theirs["context"]),
            "{case}"
        );
        assert_eq!(head.summary, theirs["summary"].as_str().unwrap(), "{case}");
        assert_eq!(
            head.signature,
            theirs["signature"].as_str().unwrap(),
            "{case}"
        );
        named += usize::from(!head.signature.is_empty());
        polaris += usize::from(context.profile == "RX 400/500");
    }
    assert!(named > 40 && polaris > 4, "{named} {polaris}");
}

#[cfg(unix)]
#[test]
fn old_logs_behind_a_link_stay() {
    use std::os::unix::fs::symlink;
    let runs = |folder: &Path| {
        fs::create_dir_all(folder.join("launcher")).unwrap();
        for i in 10..13 {
            let stamp = format!("202612{i}-000000");
            fs::write(folder.join(format!("run-{stamp}.log")), "x").unwrap();
            let settings = format!("launcher/launcher-{stamp}.jaxe.ini");
            fs::write(folder.join(settings), "x").unwrap();
        }
    };
    let count = |folder: &Path| {
        let files = fs::read_dir(folder).unwrap().map(Result::unwrap);
        files.filter(|file| file.path().is_file()).count()
    };
    let test = testing::ctx("old-linked");
    let (elsewhere, link) = (test.dir().join("elsewhere"), test.dir().join("link"));
    runs(&elsewhere);
    symlink(&elsewhere, &link).unwrap();
    crate::reports::save::remove_old(&link, 1);
    assert_eq!(count(&elsewhere), 3);
    assert_eq!(count(&elsewhere.join("launcher")), 3);
    // Only the folder within is a link: what is beside it goes as ever.
    let logs = test.dir().join("logs");
    runs(&logs);
    fs::remove_dir_all(logs.join("launcher")).unwrap();
    symlink(elsewhere.join("launcher"), logs.join("launcher")).unwrap();
    crate::reports::save::remove_old(&logs, 1);
    assert_eq!(count(&logs), 1);
    assert_eq!(count(&elsewhere.join("launcher")), 3);
    // Without a link both are cleaned.
    crate::reports::save::remove_old(&elsewhere, 1);
    assert_eq!(count(&elsewhere), 1);
    assert_eq!(count(&elsewhere.join("launcher")), 1);
}
