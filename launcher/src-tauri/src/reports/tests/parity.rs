//! The same made-up logs through both launchers.

use super::*;
use crate::reports::{diagnosis, save};

/// Lines from pieces that matter for the redaction, in every order.
fn lines(count: usize, folder: &str) -> Vec<String> {
    const PIECES: &[&str] = &[
        "2026-12-17T20:54:34.120Z  INFO jaxe_gpu::host:",
        "jaxe: panic on thread main",
        "\u{1b}[31m",
        "\u{1b}[0m",
        "C:\\Users\\ExampleTester\\AppData\\Local\\jaxe",
        "c:/users/EXAMPLETESTER/x",
        "EXAMPLE-PC",
        "\\\\example-pc\\share",
        "EXAMPLE-DOMAIN\\ExampleTester",
        "someone@example.org",
        "exampletester@example.org",
        "FOLDER",
        "jxt_abcdefghijklmnop0123",
        "JXT_ABCDEFGHIJKLMNOP",
        "jxt_short",
        "jxt_fx_AAAAAAAAAAAAAAAA-_b",
        "https://example.org/a?token=abc123&x=1",
        "https://example.org/?access_token=abc",
        "https://a:b@example.org/",
        "TesterKey=secret",
        "\"password\": \"secret\"",
        "Authorization: Bearer secret",
        "X-Jaxe-Tester: jxt_x",
        "api_key=1",
        "apikey = 2",
        "client-secret:3",
        "refresh_token=4",
        "mytoken=5",
        "shaderDirectory=C:\\x",
        "JAXE_MESH_COUNTS=exact",
        "JAXE_A=1.5;",
        "JAXE_B = -20",
        "JAXE_C=on;JAXE_D=C:\\private",
        "JAXE_E=1.123456789",
        "jaxe_url=1",
        "JAXE_COOP_NAME=1",
        "JAXE_COOP_MODE=1",
        "JAXE_API_KEY=12345",
        "'JAXE_F'='auto'",
        "JAXE_G=\u{e9}\u{e9}",
        "XJAXE_H=secret",
        "JAXE_I=trace x",
        "JAXE_J=",
        "192.168.0.12",
        "10.0.0.1:27015",
        "1.2.3.4.5",
        "999.1.1.1",
        "fe80::1",
        "::1",
        "2001:db8::ff00:42:8329",
        "1:2:3:4:5:6:7:8",
        "20:54:34",
        "12:34:56:78",
        "[fe80::1]:80",
        "a::b::c",
        "deadbeef",
        "0x887A0006",
        "\u{4f60}\u{597d}",
        "\u{1f600}",
        "=",
        ":",
        ";",
        ",",
        "(",
        ")",
        "\"",
        "'",
        "\t",
        "\r",
        "\n",
        "\r\n",
        ".fe80::1",
        "_token=7",
        "-token=8",
    ];
    let mut dice = Dice(20_261_217);
    (0..count)
        .map(|_| {
            let mut line = String::new();
            for _ in 0..=dice.below(6) {
                line += dice.pick(PIECES).replace("FOLDER", folder).as_str();
                line += dice.pick(&[" ", " ", " ", ";", "", "/", "\n", ", "]);
            }
            line
        })
        .filter(|line| !super::hides_more(line))
        .collect()
}

const STATES: &[&str] = &[
    "Error: no table of the pieces' functions for this build (pieces): streamed buffers cannot be bound",
    "Error: no table of the pieces' functions for this build (pieces): streamed buffers cannot be bound (build 0123456789ABCDEF)",
    "Error: Jaxe requires D3D12 enhanced barriers (0x887A0004).",
    "Error: Jaxe requires D3D12 enhanced barriers (0x887A0005).",
    "Error: Jaxe could not initialize Direct3D 12 (0x887A0004).",
    "Error: Jaxe could not initialize Direct3D 12 (0x887E0003).  ",
    "jaxe: host GPU failure: no compatible hardware adapter selected; D3D12 returned a software adapter",
    "error: no replacement shaders: none of these folders exists",
    "Error: the replacement shaders' folder custom cannot be read: x",
    " Error: no replacement shaders: indented",
    "Error: precompile stalled during pipelines after 60s without progress",
    "The configuration of the host exe is invalid. (0x887E0003)",
    "Error: no D3D12 device",
    "streamed memory: the host refused to commit pages of the arena len=0x730000 win32_error\u{1b}[0m=\u{1b}[0m1455 system_committed_bytes=3145728 system_commit_limit_bytes=4508876",
    "the host refused to commit pages of the arena; error=Windows (os error 1455)",
    "the host refused to commit pages of the arena; error=Windows (os error 1450)",
    "win32_error=1455",
    " memory allocation of 3998691 bytes failed",
    "memory allocation of 12 bytes failed badly",
    "jaxe: unhandled exception",
    "title: suspending (quit)",
];

#[test]
fn texts_are_made_safe_as_in_the_powershell_launcher() {
    let names = Names {
        folder: folder(),
        ..names()
    };
    let shield = Shield::new(&names);
    let texts_in = lines(5500, &names.folder);
    assert!(texts_in.len() > 4500, "{}", texts_in.len());
    let mut cases = cases(&names);
    cases["secrets"] = json!(texts_in);
    cases["texts"] = json!(texts_in);
    let mut states: Vec<(String, String)> = vec![];
    for a in STATES {
        states.push(((*a).to_owned(), String::new()));
        for b in STATES {
            states.push((format!("{a}\r\n{b}"), String::new()));
            states.push(((*a).to_owned(), format!("{b}\n")));
            states.push((format!("{a}\n{a}\nx {b}\n{}", STATES[17]), String::new()));
        }
    }
    cases["diagnoses"] = states
        .iter()
        .map(|(tail, commit)| json!({ "tail": tail, "commit": commit }))
        .collect();
    let mut histories = vec![];
    let base = 1_797_000_000;
    let text: String = ["one", "", "jaxe: two", "three", "four"]
        .iter()
        .enumerate()
        .map(|(i, line)| record(base + 100 * i as u64, 40 + i as u32 / 2, line))
        .collect();
    for text in [
        format!("cut record\r\n{text}"),
        String::new(),
        "no record".to_owned(),
        text.replace("\r\n", "\n"),
    ] {
        for started in [None, Some(0), Some(150), Some(900)] {
            for before in [None, Some(200), Some(301)] {
                for process in [None, Some(40), Some(41)] {
                    for made in [None, Some(at(200))] {
                        histories.push((text.clone(), session(started, before, process), made));
                    }
                }
            }
        }
    }
    cases["histories"] = histories
        .iter()
        .map(|(text, session, made)| json!({ "text": text, "session": session_json(session), "made": millis(*made) }))
        .collect();
    let theirs = answers(&cases);

    assert_eq!(theirs["folder"], names.folder);
    for ((line, secrets_of), safe) in texts_in
        .iter()
        .zip(texts(&theirs["secrets"]))
        .zip(texts(&theirs["texts"]))
    {
        assert_eq!(secrets(line), secrets_of, "{line:?}");
        assert_eq!(shield.text(line), safe, "{line:?}");
    }
    for ((tail, commit), text) in states.iter().zip(texts(&theirs["diagnoses"])) {
        let ours: Vec<_> = diagnosis(tail, commit).iter().map(Text::english).collect();
        assert_eq!(ours.join("\n"), text, "{tail:?} after {commit:?}");
    }
    for ((text, session, made), theirs) in histories
        .iter()
        .zip(theirs["histories"].as_array().unwrap())
    {
        let case = format!("{session:?} {made:?} of {text:?}");
        assert_eq!(
            history(text, session, *made),
            theirs["all"].as_str().unwrap(),
            "{case}"
        );
        assert_eq!(
            latest(text, session, *made).unwrap_or_default(),
            theirs["latest"].as_str().unwrap(),
            "{case}"
        );
    }
    let words = [
        "prepare",
        "timeout",
        "offline",
        "http 500",
        "channel_error",
        "rate_limited",
    ];
    let sent = texts(&theirs["results"]);
    for (word, text) in words.iter().zip(&sent) {
        assert_eq!(result_text(&Err((*word).to_owned()))[0].english(), *text);
    }
    assert_eq!(result_text(&Ok(false))[0].english(), sent[6]);
    assert_eq!(result_text(&Ok(true))[0].english(), sent[7]);
}

/// Secrets and what can make one of a value. They are put together with anything between them.
const SECRETS: &[&str] = &[
    "jxt_aaaaaaaaaaaaaaaa",
    "jxt_fx_bbbbbbbbbbbbbbbb",
    "jxt_",
    "-password=hunter2",
    "_TOKEN=abc123",
    "password: hunter3",
    "TesterKey=oldkeyvalue",
    "X-Jaxe-Tester: oldkey4",
    "shaderDirectory=C:\\private5",
    "client_secret = value6",
    "JAXE_",
    "JAXE_API_KEY=value7",
    "JAXE_COOP_BIND\"=value8",
    "JAXE_SESSION_ID: value9",
    "JAXE_OWN=C:\\private10",
    "JAXE_A=1;",
    "JAXE_B = on",
    "=",
    "192.168.1.20",
    "10.0.0.113",
    ".127",
    "fe80::1",
    "2001:db8:1:2:3:4:5:6",
    "KioskTester",
    "KIOSK-PC",
    "KIOSK-FIRST",
];

/// Characters that end a word for one of .NET and Rust and not for the other, that are another case of an ASCII letter,
/// or digits and spaces outside ASCII.
const BETWEEN: &[&str] = &[
    "",
    "",
    "",
    "",
    " ",
    "\t",
    "\r",
    "\n",
    "_",
    "-",
    ".",
    ":",
    ";",
    "/",
    "\"",
    "x",
    "7",
    "%3D",
    "\u{20000}",
    "\u{903}",
    "\u{24b6}",
    "\u{212a}",
    "\u{17f}",
    "\u{130}",
    "\u{131}",
    "\u{e9}",
    "\u{b2}",
    "\u{200c}",
    "\u{200d}",
    "\u{301}",
    "\u{20dd}",
    "\u{a0}",
    "\u{2028}",
    "\u{85}",
    "\u{b}",
    "\u{663}",
    "\u{1d7d1}",
    "\u{10428}",
    "\u{feff}",
];

/// The same word with other letters that are the same without regard to case, also those outside ASCII.
fn disguised(word: &str, dice: &mut Dice) -> String {
    let mut other = |c: char| match (c.to_ascii_lowercase(), dice.below(24)) {
        ('k', 0..3) => '\u{212a}',
        ('s', 0..3) => '\u{17f}',
        ('i', 0..3) => '\u{130}',
        ('i', 3..6) => '\u{131}',
        ('1'..='9', 0) => '\u{663}',
        (_, 6) => c.to_ascii_uppercase(),
        (lower, 7) => lower,
        _ => c,
    };
    word.chars().map(&mut other).collect()
}

fn lines_with_secrets(count: usize) -> Vec<String> {
    let mut dice = Dice(20_261_224);
    let between = |dice: &mut Dice| match dice.below(4) {
        0 => char::from_u32(dice.below(0x3_0000) as u32).map_or_else(String::new, String::from),
        _ => dice.pick(BETWEEN).to_owned(),
    };
    let line = |_| {
        let mut line = between(&mut dice);
        for _ in 0..=dice.below(3) {
            let secret = dice.pick(SECRETS);
            line += &disguised(secret, &mut dice);
            line += &between(&mut dice);
        }
        line
    };
    (0..count).map(line).collect()
}

/// A part of the line that one launcher took away and the other did not.
fn left_over(line: &str, theirs: &str, ours: &str) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut parts = chars.windows(4).map(|part| part.iter().collect::<String>());
    parts.find(|part| !theirs.contains(part) && ours.contains(part))
}

#[test]
fn nothing_the_powershell_launcher_takes_away_stays_here() {
    let names = Names {
        user: "KioskTester".to_owned(),
        pc: "KIOSK-PC".to_owned(),
        folder: folder(),
        domain: "KIOSK-FIRST".to_owned(),
    };
    let shield = Shield::new(&names);
    let mut lines: Vec<String> = [
        "xjxt_aaaaaaaaaaaaaaaa-password=hunter2",
        "JAXE_jxt_aaaaaaaaaaaaaaaa_TOKEN=abc123",
        "\u{20000}192.168.1.20",
        "\u{20000}fe80::1",
        "\u{903}TesterKey=oldkeyvalue",
        "\u{24b6}password=hunter2",
        "\u{301}jxt_aaaaaaaaaaaaaaaa-192.168.1.20",
        "jxt_aaaaaaaaaaaaaaaa::1:2:3",
        "JAXE_x\u{24b6}shaderDirectory=1;private5",
        "JAXE_OWN=\u{1d7d1}\u{1d7d1}\u{1d7d1}\u{1d7d1}",
    ]
    .map(str::to_owned)
    .into();
    lines.extend(lines_with_secrets(6000));
    let mut cases = cases(&names);
    cases["secrets"] = json!(lines);
    cases["texts"] = json!(lines);
    cases["turkish"] = json!(lines);
    let theirs = answers(&cases);
    let mut taken = 0;
    for (i, line) in lines.iter().enumerate() {
        let (keys, all) = (secrets(line), shield.text(line));
        for (name, ours) in [("secrets", &keys), ("texts", &all), ("turkish", &all)] {
            let theirs = theirs[name][i].as_str().unwrap();
            taken += usize::from(theirs != line);
            let left = left_over(line, theirs, ours);
            assert_eq!(
                left, None,
                "{name} of {line:?}\ntheirs {theirs:?}\nours   {ours:?}"
            );
        }
    }
    assert!(taken > lines.len(), "{taken}");
}

#[test]
fn the_end_of_a_log_is_cut_as_in_the_powershell_launcher() {
    let names = Names {
        folder: folder(),
        ..names()
    };
    let shield = Shield::new(&names);
    let test = testing::ctx("tails");
    let startup = "2026-12-17T20:54:34.120Z  INFO jaxe::advisor: memory configuration dimms=2 configured_min_mts=Some(6000) firmware_max_at_min_mts=None\n\
        2026-12-17T20:54:34Z  INFO jaxe_gpu::overlay::drives: storage device role=\"game\" info=bus=NVMe media_hint=SSD model=\"Example ExampleTester\" pcie_current=Gen4x4 temperature_c=40\n";
    let line = "2026 line \u{e9} \u{1f600} of ExampleTester at 10.0.0.1\n";
    let secret = format!("JAXE_TEST_TOKEN={}\n", "synthetic-secret ".repeat(2000));
    let files = [
        ("short", "a\nb".to_owned()),
        ("empty", String::new()),
        ("exact", "x".repeat(30_000)),
        (
            "lines",
            startup.to_owned() + &line.repeat(9000) + DEVICE_REMOVED,
        ),
        ("masked", secret.repeat(20) + "jaxe: host abort"),
        ("one-line", "\u{1f600}y".repeat(150_000)),
        (
            "long-secret",
            format!("JAXE_TEST_TOKEN={}\nend", "s".repeat(180_000)),
        ),
        (
            "huge",
            startup.to_owned() + &line.repeat(60_000) + &"z".repeat(70_000) + "\nend",
        ),
    ];
    let mut wanted = vec![];
    for (name, text) in &files {
        let wide = |big: bool| -> Vec<u8> {
            let units = std::iter::once(0xfeff).chain(text.encode_utf16());
            units
                .flat_map(|u: u16| {
                    if big {
                        u.to_be_bytes()
                    } else {
                        u.to_le_bytes()
                    }
                })
                .collect()
        };
        let marked = [b"\xef\xbb\xbf", text.as_bytes()].concat();
        let kinds = [
            ("utf8", text.clone().into_bytes()),
            ("mark", marked),
            ("le", wide(false)),
            ("be", wide(true)),
        ];
        for (kind, bytes) in kinds {
            let path = test.file(&format!("{name}-{kind}.log"), bytes);
            for limit in [5000, 30_000, 120_000] {
                for hardware in [false, true] {
                    wanted.push((path.clone(), limit, hardware));
                }
            }
        }
    }
    let mut cases = cases(&names);
    cases["tails"] = wanted
        .iter()
        .map(
            |(path, limit, hardware)| json!({ "path": path, "limit": limit, "hardware": hardware }),
        )
        .collect();
    let theirs = answers(&cases);
    for ((path, limit, hardware), theirs) in wanted.iter().zip(texts(&theirs["tails"])) {
        let ours = tail(path, *limit, *hardware, &shield).unwrap();
        assert!(!ours.contains("synthetic-secret"));
        let case = format!("{} {limit} {hardware}", path.display());
        assert!(
            ours == theirs,
            "{case}\n{:?}\n{:?}",
            start(&ours),
            start(theirs)
        );
    }
}

#[test]
fn the_newest_thirty_starts_stay_as_in_the_powershell_launcher() {
    let make = |name: &str| {
        let test = testing::ctx(name);
        for i in 10..45 {
            for file in [
                "run-S.log",
                "run-S.log.err",
                "settings-S.txt",
                "launcher/launcher-S.jaxe.ini",
            ] {
                if i % 7 != 0 || file != "run-S.log" {
                    test.file(
                        &format!(
                            "jaxe/logs/{}",
                            file.replace('S', &format!("202612{i}-000000"))
                        ),
                        "x",
                    );
                }
            }
        }
        for file in [
            "run-old.log.err",
            "perf.txt",
            "Run-20200101-000000.log",
            "launcher/launcher-20200101-000000.jaxe.ini.bak",
            "run-20200101-000000.log.err.zip",
        ] {
            test.file(&format!("jaxe/logs/{file}"), "x");
        }
        test
    };
    let (ours, theirs) = (make("old-ours"), make("old-theirs"));
    let mut cases = cases(&names());
    cases["old"] = json!(theirs.install.root);
    let names = answers(&cases);
    save::remove_old(&ours.install.logs(), 30);
    let mut left = vec![];
    for folder in [ours.install.logs(), ours.install.logs().join("launcher")] {
        let files = fs::read_dir(folder).unwrap().map(|file| file.unwrap());
        left.extend(
            files
                .filter(|f| f.path().is_file())
                .map(|f| f.file_name().into_string().unwrap()),
        );
    }
    left.sort();
    let mut theirs: Vec<_> = texts(&names["old"])
        .into_iter()
        .map(str::to_owned)
        .collect();
    theirs.sort();
    assert_eq!(left, theirs);
    assert!(left.len() > 110 && !left.iter().any(|name| name.contains("20261211")));
}
