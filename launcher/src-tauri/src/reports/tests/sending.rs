//! Reports to a relay of the test's own, and the zips on the desktop.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::reports::export::{export, export_above};
use crate::reports::relay::{Body, LOGIN_ENDED, call, report, send};
use crate::reports::save;
use crate::ui::{Script, Stop};

/// One that was typed into an earlier launcher, and one of a login.
const KEY: &str = "jxt_made-up_key_for_a_test_0001";
const LOGIN: &str = "jxt_fx_made-up_key_for_a_test_0001";
const SECRETS: &str = "2026 INFO JAXE_PRIVATE_TOKEN=hunter2 TesterKey=jxt_made-up_key_for_a_test_0001\r\n\
    TesterName=Example Tester\r\nhttps://example.org/%3Djxt_made-up_key_for_a_test_0001 at 192.168.0.7 fe80::1\r\n";

fn accepted() -> String {
    answer(200, "{\"ok\":true}")
}

/// The parts of a request by their names.
fn parts(request: &[u8]) -> (String, Value, Option<Vec<(String, String)>>) {
    let find =
        |bytes: &[u8], what: &str| bytes.windows(what.len()).position(|w| w == what.as_bytes());
    let head = String::from_utf8(request[..find(request, "\r\n\r\n").unwrap()].to_vec()).unwrap();
    let boundary = head
        .split("boundary=")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap();
    let mut body = &request[head.len() + 4..];
    assert!(body.starts_with(format!("--{boundary}\r\n").as_bytes()));
    let mut found = vec![];
    while let Some(start) = find(body, "\r\n\r\n") {
        let end = find(body, &format!("\r\n--{boundary}")).unwrap();
        let named = String::from_utf8(body[..start].to_vec()).unwrap();
        found.push((named, body[start + 4..end].to_vec()));
        body = &body[end + 2..];
    }
    assert_eq!(body, format!("--{boundary}--\r\n").as_bytes());
    assert!(found[0].0.contains("name=\"meta\"") && found.len() <= 2);
    let meta = serde_json::from_slice(&found[0].1).unwrap();
    let logs = found.get(1).map(|(named, zip)| {
        assert!(
            named.contains("name=\"logs\"; filename=\"logs.zip\"")
                && named.contains("application/zip")
        );
        let dir = TempDir::new("reports-zip").unwrap();
        let path = dir.path().join("logs.zip");
        fs::write(&path, zip).unwrap();
        entries(&path)
    });
    (head, meta, logs)
}

/// An install whose last run is full of things that must stay on this PC.
fn private_install(name: &str) -> Test {
    let test = install(name);
    put(
        &test,
        "jaxe/logs/run-20261217-205432.log.err",
        format!("{SECRETS}{DEVICE_REMOVED}\r\n"),
        at(100),
    );
    put(&test, "jaxe/logs/run-20261217-205432.log", SECRETS, at(99));
    put(
        &test,
        "jaxe/logs/settings-20261217-205432.txt",
        format!("a | b | c GB RAM | d\r\n{SECRETS}"),
        at(98),
    );
    put(
        &test,
        "jaxe/logs/launcher/launcher-20261217-205432.jaxe.ini",
        SECRETS,
        at(97),
    );
    put(
        &test,
        "jaxe/logs/launcher/crash-prompt.log",
        SECRETS,
        at(97),
    );
    put(
        &test,
        "jaxe/logs/compile/precompile-20261217-200000-1.err",
        SECRETS,
        at(96),
    );
    put(
        &test,
        "local/jaxe/data/ABCD/crashes.log",
        format!("unix time 1797000100, process 4\r\n{SECRETS}"),
        at(100),
    );
    put(&test, "local/jaxe/data/ABCD/settings.ini", SECRETS, at(90));
    put(
        &test,
        "local/jaxe/data/ABCD/temp/game.crash.log",
        SECRETS,
        at(100),
    );
    let ini = format!(
        "Theme=Red\r\nTesterKey={KEY}\r\nTesterName=Example Tester\r\nCrashReports=Ask\r\n"
    );
    test.file("jaxe/jaxe.ini", ini);
    test
}

/// No secret, and with `all` no address and name of the PC either.
fn assert_clean(what: &str, text: &str, all: bool) {
    let always = ["jxt_", "hunter2", "Example Tester"];
    let sent = ["192.168.0.7", "fe80::1"];
    for secret in always.iter().chain(sent.iter().filter(|_| all)) {
        assert!(!text.contains(secret), "{secret} in {what}: {text}");
    }
}

#[test]
fn feedback_goes_out_whole_with_the_key_in_its_header_only() {
    let test = private_install("send-feedback");
    let server = Server::new(vec![accepted(), accepted()]);
    outside(&test, |outside| outside.relay = server.relay());
    let words =
        format!("  It stutters \u{e9}\u{1f600}\nafter an hour. My key is {KEY}, at 192.168.0.7  ");
    for logs in [true, false] {
        action(
            &test.ctx,
            "feedback",
            json!({ "text": words, "logs": logs }),
        )
        .unwrap();
        until("report", || {
            server.asked().len() == if logs { 1 } else { 2 }
        });
        until("end", || !test.jobs.busy());
        let (head, meta, zip) = parts(server.asked().last().unwrap());
        assert!(head.starts_with("POST /v1/report HTTP/1.1\r\n"));
        assert!(
            head.to_lowercase()
                .lines()
                .any(|line| line == format!("x-jaxe-tester: {KEY}"))
        );
        let head = head.to_lowercase();
        assert!(head.contains("jaxe-launcher/") && !head.contains("origin:"));
        // The relay reads how long a report is from here.
        assert!(head.contains("content-length: ") && !head.contains("transfer-encoding"));
        assert_eq!(meta["kind"], "feedback");
        assert_eq!(
            meta["message"],
            "It stutters \u{e9}\u{1f600}\nafter an hour. My key is <redacted>, at <ip>"
        );
        assert!(meta.get("started_utc").is_none());
        assert_clean("the facts", &meta.to_string(), true);
        assert_eq!(zip.is_some(), logs);
        for (name, text) in zip.unwrap_or_default() {
            assert_clean(&name, &text, true);
            assert!(
                !name.starts_with("launcher") && !name.contains("jaxe.ini"),
                "{name}"
            );
        }
    }
    let (outcome, lines) = ended(&test, "reports.feedback");
    assert_eq!(
        (&*outcome, lines),
        ("done", vec!["Sent. Thank you!".to_owned()])
    );
    assert_clean("the window", &all_told(&test), true);
}

#[test]
fn feedback_from_the_window_is_checked() {
    let test = testing::ctx("send-input");
    let mut cases = vec![
        json!({ "text": "too short", "logs": true }),
        json!({ "text": "x".repeat(1501), "logs": false }),
        json!({ "text": "\u{1f600}".repeat(751), "logs": false }),
        json!({ "text": "with a \u{0} inside", "logs": false }),
        json!({ "text": "without the choice" }),
        json!({ "logs": true }),
        Value::Null,
    ];
    cases.push(json!({ "text": "               ", "logs": true }));
    for case in cases {
        let refused = action(&test.ctx, "feedback", case.clone());
        assert_eq!(refused, Err(Refusal::Unknown), "{case}");
    }
    for name in ["other", "", "crash", "feedback "] {
        assert_eq!(action(&test.ctx, name, Value::Null), Err(Refusal::Unknown));
    }
}

#[test]
fn a_key_goes_only_to_the_built_in_relay() {
    let test = private_install("send-elsewhere");
    let server = Server::new(vec![accepted()]);
    outside(&test, |outside| {
        outside.relay.reports = server.address.clone()
    });
    assert_eq!(send_feedback(&test, true), Ok(false));
    assert!(
        !server.texts()[0].contains("jxt_") && !server.texts()[0].to_lowercase().contains("tester")
    );
    assert_eq!(test.settings().get("TesterKey"), KEY);
}

fn send_feedback(test: &Test, logs: bool) -> Result<bool, String> {
    let about = About::Feedback("a report");
    crate::reports::send(&test.ctx, &Script::default(), &about, logs)
}

#[test]
fn a_relay_that_never_got_the_key_cannot_end_the_login() {
    let test = private_install("send-elsewhere-refused");
    test.change(&[("TesterKey", LOGIN)]).unwrap();
    let refused = answer(403, "{\"ok\":false,\"error\":\"bad_tester_key\"}");
    let server = Server::new(vec![refused]);
    outside(&test, |outside| {
        outside.relay.reports = server.address.clone()
    });
    assert_eq!(
        send_feedback(&test, false),
        Err("bad_tester_key".to_owned())
    );
    assert!(!server.texts()[0].contains("jxt_"));
    assert_eq!(test.settings().get("TesterKey"), LOGIN);
}

/// What a report brings with these answers, and the key after it.
fn result(name: &str, key: &str, answers: Vec<String>) -> (Result<bool, String>, String) {
    let test = private_install(name);
    test.change(&[("TesterKey", key)]).unwrap();
    let server = Server::new(answers);
    outside(&test, |outside| outside.relay = server.relay());
    let result = send_feedback(&test, false);
    let left = test.settings().get("TesterKey").to_owned();
    assert_eq!(
        left.is_empty(),
        test.store.raw("TesterName").unwrap().is_empty()
    );
    (result, left)
}

#[test]
fn every_answer_of_the_relay_has_its_result_and_only_a_refused_login_ends() {
    let refusal = |status: u16, word: &str| {
        answer(status, &json!({ "ok": false, "error": word }).to_string())
    };
    let cases = [
        (accepted(), Ok(false)),
        (answer(200, "{\"ok\":true,\"duplicate\":true}"), Ok(true)),
        (answer(200, "{\"ok\":true,\"duplicate\":\"no\"}"), Ok(false)),
        (refusal(429, "rate_limited"), Err("rate_limited")),
        (refusal(429, "daily_limit"), Err("daily_limit")),
        (refusal(502, "channel_error"), Err("channel_error")),
        (refusal(413, "Too big: jxt_x"), Err("http 413")),
        (answer(503, "busy"), Err("http 503")),
        (answer(200, "{\"ok\":false}"), Err("http 200")),
        (
            "HTTP/1.1 307 x\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n"
                .to_owned(),
            Err("http 307"),
        ),
        (String::new(), Err("offline")),
    ];
    for (i, (answer, expected)) in cases.into_iter().enumerate() {
        let (result, key) = result(&format!("send-answer-{i}"), LOGIN, vec![answer.clone()]);
        assert_eq!(result, expected.map_err(str::to_owned), "{answer}");
        assert_eq!(key, LOGIN, "{answer}");
    }
    let refused = || vec![refusal(403, "bad_tester_key")];
    let ended = result("send-ended-login", LOGIN, refused());
    assert_eq!(ended, (Err(LOGIN_ENDED.to_owned()), String::new()));
    // What the player typed into an earlier launcher stays. One that cannot be a key is not sent at all.
    let bad = Err("bad_tester_key".to_owned());
    let earlier = result("send-earlier-key", KEY, refused());
    assert_eq!(earlier, (bad.clone(), KEY.to_owned()));
    let odd = result("send-odd-key", "jxt_x\u{e9}", vec![]);
    assert_eq!(odd, (bad.clone(), "jxt_x\u{e9}".to_owned()));
    let text = |result| result_text(&result)[0].english();
    assert_eq!(
        text(bad),
        "Not sent: your tester login has ended. Log in again or log out under Tools > Tester Login, then send again."
    );
    assert_eq!(
        text(Err(LOGIN_ENDED.to_owned())),
        "Not sent: your tester login has ended, and this PC is logged out now. You can log in again under Tools > Tester Login."
    );
    let text = result_text(&Err("daily_limit".to_owned()));
    assert!(
        text[0].english().contains("00:00 UTC")
            && text[1].english().starts_with("Your local reset time is 20")
    );
}

#[test]
fn a_newer_login_survives_the_end_of_the_one_before() {
    let test = private_install("send-relogin");
    test.change(&[("TesterKey", LOGIN)]).unwrap();
    let (listener, newer) = (TcpListener::bind("127.0.0.1:0").unwrap(), test.ctx.clone());
    let address = format!("http://{}/v1/report", listener.local_addr().unwrap());
    let relay = std::thread::spawn(move || {
        let (mut peer, _) = next_request(&listener);
        newer
            .change(&[("TesterKey", "jxt_fx_the_newer_login_0001")])
            .unwrap();
        let _ =
            peer.write_all(answer(403, "{\"ok\":false,\"error\":\"bad_tester_key\"}").as_bytes());
    });
    outside(&test, |outside| {
        outside.relay = Relay {
            reports: address.clone(),
            builtin: address,
        };
    });
    assert!(send_feedback(&test, false).is_err());
    relay.join().unwrap();
    assert_eq!(
        test.settings().get("TesterKey"),
        "jxt_fx_the_newer_login_0001"
    );
}

#[test]
fn a_slow_relay_is_a_timeout_and_a_closed_one_is_offline() {
    let ask = |url: &str, seconds: u64| {
        let mut body = Body::new("text/plain", b"x".to_vec());
        body.key = Some(KEY.to_owned());
        (
            call(url, "9.9", seconds, None),
            call(url, "9.9", seconds, Some(body)),
        )
    };
    let slow = Server::new(vec![SILENCE.to_owned(), SILENCE.to_owned()]);
    let start = Instant::now();
    assert_eq!(ask(&slow.address, 1).0, Err("timeout".to_owned()));
    assert!(start.elapsed() < Duration::from_secs(6));
    let offline = Err("offline".to_owned());
    // Windows knocks at a closed port of its own for two seconds before it gives up.
    assert_eq!(
        ask("http://127.0.0.1:1/", 10),
        (offline.clone(), offline.clone())
    );
    // Not a mistake that could name the address or the key.
    assert_eq!(ask("http://example.org/", 1), (offline.clone(), offline));
}

#[test]
fn a_crash_report_names_the_run_and_a_long_log_is_cut_until_it_fits() {
    let test = private_install("send-crash");
    let mut noise = vec![0; 3 << 20];
    crate::reports::random(&mut noise).unwrap();
    // Text that no packing makes smaller, which the relay would not take whole. Without `_`, or it can look like a key.
    let noise: String = noise.iter().map(|b| char::from(33 + b % 62)).collect();
    for i in 0..4 {
        put(
            &test,
            &format!("jaxe/logs/perf-{i}.txt"),
            &noise,
            at(200 + i),
        );
    }
    let log = put(
        &test,
        "jaxe/logs/run-20261217-205432.log.err",
        format!("{noise}\r\n{SECRETS}{DEVICE_REMOVED}\r\n"),
        at(100),
    );
    put(
        &test,
        "jaxe/logs/settings-20261217-205432.txt",
        "Example CPU | 16 threads | 32 GB RAM | Example GPU RDNA3 16 GB\r\nOther  | x\r\nx\r\nx\r\nrelease=2026.12.17.1 mode=play startedUtc=2026-12-17T20:54:32Z\r\n",
        at(98),
    );
    let server = Server::new(vec![accepted(), accepted()]);
    let session = Session {
        path: Some(log),
        ..Session::default()
    };
    let settings = test.settings();
    let bundle = crate::reports::bundle(&test.ctx, &settings);
    for exit in [None, Some("Game exited unexpectedly (0xC0000005)")] {
        let about = About::Crash {
            session: &session,
            exit,
        };
        let make = |stop| report(&about, true, &bundle, &Hardware::default(), "9.9", &|| stop);
        assert!(make(true).is_err(), "packing goes on after Cancel");
        let made = make(false).unwrap();
        send(&Script::default(), &server.relay(), "9.9", made).unwrap();
    }
    let asked = server.asked();
    let (_, meta, zip) = parts(&asked[0]);
    let zip = zip.unwrap();
    assert_eq!(
        (&meta["kind"], &meta["version"]),
        (&json!("crash"), &json!("2026.12.17.1"))
    );
    assert_eq!(
        (&meta["launcher_version"], &meta["run_mode"]),
        (&json!("9.9"), &json!("play"))
    );
    assert!(
        meta["summary"].as_str().unwrap().contains("device removed"),
        "{meta}"
    );
    assert!(!meta["signature"].as_str().unwrap().is_empty());
    let names: Vec<_> = zip.iter().map(|(name, _)| name.as_str()).collect();
    assert!(
        names.contains(&"run-20261217-205432.log.err") && !names.contains(&"perf-3.txt"),
        "{names:?}"
    );
    for (name, text) in &zip {
        assert_clean(name, text, true);
    }
    assert!(
        asked[0].len() < 1900 << 10 && asked[0].len() > 100 << 10,
        "{}",
        asked[0].len()
    );
    // An end that only its exit code shows must not get the name of a crash.
    let (_, meta, _) = parts(&asked[1]);
    assert_eq!(
        (&meta["signature"], &meta["message"]),
        (&json!(""), &json!(""))
    );
    assert_eq!(meta["summary"], "Game exited unexpectedly (0xC0000005)");
    let left = fs::read_dir(&bundle.temp).unwrap().count();
    assert_eq!(left, 0, "zips stay in the temporary folder");
}

fn on_desktop(test: &Test) -> Vec<PathBuf> {
    let files = fs::read_dir(test.install.root.join("Desktop"))
        .into_iter()
        .flatten();
    let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    files.sort();
    files
}

#[test]
fn saved_logs_have_no_secrets_and_leave_nothing_else_behind() {
    let test = private_install("save");
    let ui = Script::default();
    save::save(&test.ctx, &ui, None).unwrap();
    let files = on_desktop(&test);
    let name = name_of(&files[0]);
    assert_eq!(files.len(), 1);
    assert!(
        regex::Regex::new(r"^jaxe-logs-\d{8}-\d{6}.*\.zip$")
            .unwrap()
            .is_match(&name),
        "{name}"
    );
    assert_eq!(
        ui.told(),
        [format!(
            "Logs saved to your desktop. Attach this ZIP to your report.\n{name}"
        )]
    );
    let saved = entries(&files[0]);
    assert!(saved.len() >= 8, "{saved:?}");
    for (name, text) in &saved {
        assert_clean(name, text, false);
    }
    assert_eq!(fs::read_dir(temp(&test.ctx)).unwrap().count(), 0);
}

#[test]
fn a_large_report_gets_a_small_one_beside_it() {
    let test = private_install("save-large");
    let settings = test.settings();
    let bundle = crate::reports::bundle(&test.ctx, &settings);
    put(
        &test,
        "jaxe/logs/cull-20261217-205432.bin",
        vec![7; 9000],
        at(100),
    );
    let run = |limit| {
        let desktop = test.dir().join(format!("desktop-{limit}"));
        fs::create_dir_all(&desktop).unwrap();
        export_above(limit, &bundle, &desktop, None, &|| false)
            .unwrap()
            .unwrap()
    };
    let full = fs::metadata(run(1 << 20).full).unwrap().len();
    assert!(run(1 << 20).share.is_none());
    let both = run(full - 1);
    let (share, size) = both.share.unwrap();
    assert_eq!(
        name_of(&share),
        name_of(&both.full).replace("jaxe-logs-", "jaxe-share-")
    );
    assert!(size < full && fs::metadata(&share).unwrap().len() == size);
    let small = entries(&share);
    assert!(small.iter().all(|(name, _)| !name.ends_with(".bin")));
    for (name, text) in small {
        assert_clean(&name, &text, true);
    }
    // Not even the small one is small enough: the full one stays.
    let only = run(10);
    assert!(only.share.is_none() && only.full.is_file());
}

#[test]
fn nothing_to_save_is_no_failure() {
    let test = testing::ctx("save-nothing");
    let ui = Script::default();
    save::save(&test.ctx, &ui, None).unwrap();
    assert_eq!(ui.told(), ["There are no logs yet. Play once first."]);
    assert!(on_desktop(&test).is_empty());
}

#[test]
fn giving_up_while_packing_leaves_no_file() {
    let test = private_install("save-cancel");
    let settings = test.settings();
    let bundle = crate::reports::bundle(&test.ctx, &settings);
    let desktop = test.dir().join("desktop");
    fs::create_dir_all(&desktop).unwrap();
    // At every place that looks whether to stop.
    for stop_at in 0.. {
        let asked = AtomicUsize::new(0);
        let stopped = || asked.fetch_add(1, Ordering::Relaxed) >= stop_at;
        let result = export(&bundle, &desktop, None, &stopped);
        assert_eq!(fs::read_dir(&bundle.temp).unwrap().count(), 0, "{stop_at}");
        if result.is_ok() {
            assert!(stop_at > 3, "{stop_at}");
            break;
        }
        assert_eq!(fs::read_dir(&desktop).unwrap().count(), 0, "{stop_at}");
    }
    let ui = Script::default();
    ui.stop.store(true, Ordering::Relaxed);
    assert_eq!(save::save(&test.ctx, &ui, None), Err(Stop::Cancelled));
    assert!(on_desktop(&test).is_empty() && ui.told().is_empty());
}

#[cfg(unix)]
#[test]
fn a_desktop_or_log_that_cannot_be_used_is_told_and_leaves_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let failed = "Could not save logs. Check free disk space and desktop access, then try Tools > Save Logs again.";
    let mode =
        |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    let test = private_install("save-readonly");
    let desktop = test.install.root.join("Desktop");
    fs::create_dir_all(&desktop).unwrap();
    let try_with = |path: &Path, bad| {
        mode(path, bad);
        action(&test.ctx, "save", Value::Null).unwrap();
        until("start", || !test.jobs.busy());
        mode(path, 0o755);
        assert_eq!(
            ended(&test, "reports.save"),
            ("failed".to_owned(), vec![failed.to_owned()])
        );
        assert!(on_desktop(&test).is_empty());
        assert_eq!(fs::read_dir(temp(&test.ctx)).map_or(0, Iterator::count), 0);
    };
    try_with(&desktop, 0o555);
    try_with(
        &test.install.logs().join("run-20261217-205432.log.err"),
        0o000,
    );
    fs::create_dir_all(temp(&test.ctx)).unwrap();
    try_with(&temp(&test.ctx), 0o555);
}

#[cfg(unix)]
#[test]
fn an_unreadable_log_makes_no_report() {
    use std::os::unix::fs::PermissionsExt;
    let test = private_install("send-unreadable");
    let log = test.install.logs().join("run-20261217-205432.log.err");
    fs::set_permissions(&log, fs::Permissions::from_mode(0o000)).unwrap();
    outside(&test, |_| {});
    assert_eq!(send_feedback(&test, true), Err("prepare".to_owned()));
}
