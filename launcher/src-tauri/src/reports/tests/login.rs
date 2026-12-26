//! The login against a relay and a browser of the test's own.

use sha2::{Digest, Sha256};

use super::*;
use crate::reports::login;
use crate::ui::Script;

const AUTHORIZE: &str = "https://fluxer.com/oauth2/authorize";
const KEY: &str = "jxt_fx_made-up_key_for_a_test_0001";

fn open_login() -> String {
    answer(
        200,
        &json!({ "ok": true, "authorize": AUTHORIZE, "client_id": "1234567890" }).to_string(),
    )
}

fn key_for(name: &str) -> String {
    answer(
        200,
        &json!({ "ok": true, "key": KEY, "name": name }).to_string(),
    )
}

fn refusal(status: u16, word: &str) -> String {
    answer(status, &json!({ "ok": false, "error": word }).to_string())
}

/// What a page's address says after this name.
fn part(address: &str, name: &str) -> String {
    let query = address.split_once('?').unwrap().1;
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    let value = pairs.find(|(key, _)| *key == name).unwrap().1;
    value.replace("%3A", ":").replace("%2F", "/")
}

/// One request to the launcher and its answer.
fn visit(port: u16, request: &str) -> String {
    let mut peer = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let _ = write!(peer, "GET {request} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    let mut answer = String::new();
    let _ = peer.read_to_string(&mut answer);
    answer
}

fn port_of(page: &str) -> u16 {
    let redirect = part(page, "redirect_uri");
    let port = redirect.strip_prefix("http://127.0.0.1:").unwrap();
    port.strip_suffix("/callback").unwrap().parse().unwrap()
}

/// A browser that comes back with this query, where `STATE` is the login's own.
pub fn browser(query: &'static str) -> Box<dyn Fn(&str) -> bool + Send + Sync> {
    Box::new(move |page| {
        let (port, state) = (port_of(page), part(page, "state"));
        let query = query.replace("STATE", &state);
        std::thread::spawn(move || visit(port, &format!("/callback?{query}")));
        true
    })
}

fn saved(test: &Test) -> (String, Option<String>) {
    let key = test.settings().get("TesterKey").to_owned();
    (key, test.store.raw("TesterName"))
}

fn fact(test: &Test) -> Value {
    refresh(&test.ctx);
    test.facts()["tester"].clone()
}

fn nobody() -> Value {
    json!({ "loggedIn": false, "earlier": false, "name": null })
}

#[test]
fn a_tester_logs_in_and_the_key_stays_in_rust() {
    let test = testing::ctx("login");
    let server = Server::new(vec![open_login(), key_for("Example\u{7}Tester#1234 <b>")]);
    let pages: Arc<Mutex<Vec<String>>> = Arc::default();
    let (seen, last) = (pages.clone(), Arc::new(Mutex::new(String::new())));
    let last_page = last.clone();
    outside(&test, |outside| {
        outside.relay = server.relay();
        outside.ports = vec![0];
        outside.browse = Box::new(move |page| {
            seen.lock().unwrap().push(page.to_owned());
            let (port, state) = (port_of(page), part(page, "state"));
            let last = last_page.clone();
            std::thread::spawn(move || {
                // What browsers and other pages also do. None of it may end the login or bring a code.
                let _silent: Vec<_> = (0..3)
                    .map(|_| TcpStream::connect(("127.0.0.1", port)))
                    .collect();
                for other in [
                    "/favicon.ico".to_owned(),
                    "/callback?code=stolen&state=guess".to_owned(),
                    "/callback?code=stolen".to_owned(),
                    format!("/other?code=stolen&state={state}"),
                    "/callback?error=access_denied&state=".to_owned(),
                ] {
                    assert!(visit(port, &other).starts_with("HTTP/1.1 404 "), "{other}");
                }
                *last.lock().unwrap() =
                    visit(port, &format!("/callback?code=a%2Bb+c&state={state}"));
            });
            true
        });
    });
    action(&test.ctx, "login", Value::Null).unwrap();
    let (outcome, lines) = ended(&test, "reports.login");
    assert_eq!(outcome, "done", "{lines:?}");
    assert_eq!(
        lines,
        ["Logged in as ExampleTester#1234b. Reports from this PC now have the tester limits."]
    );
    assert_eq!(
        saved(&test),
        (KEY.to_owned(), Some("ExampleTester#1234b".to_owned()))
    );
    assert_eq!(
        fact(&test),
        json!({ "loggedIn": true, "earlier": false, "name": "ExampleTester#1234b" })
    );
    until("last page", || !last.lock().unwrap().is_empty());
    let last = last.lock().unwrap().clone();
    assert!(last.starts_with("HTTP/1.1 200 ") && last.contains("Go back to the jaxe launcher"));

    let pages = pages.lock().unwrap();
    let page = &pages[0];
    assert!(page.starts_with(&format!(
        "{AUTHORIZE}?response_type=code&client_id=1234567890&scope=identify&"
    )));
    assert_eq!(part(page, "code_challenge_method"), "S256");
    let asked = server.texts();
    assert!(asked[0].starts_with("GET /v1/login HTTP/1.1\r\n"));
    assert!(asked[1].starts_with("POST /v1/login HTTP/1.1\r\n"));
    let sent: Value = serde_json::from_str(asked[1].split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(sent["code"], "a+b+c");
    assert_eq!(sent["redirect_uri"], part(page, "redirect_uri"));
    let challenge = Sha256::digest(sent["verifier"].as_str().unwrap());
    assert_eq!(part(page, "code_challenge"), login::base64url(&challenge));
    assert!(
        part(page, "state").len() == 43
            && part(page, "state") != sent["verifier"].as_str().unwrap()
    );
    for request in &asked {
        let request = request.to_lowercase();
        assert!(request.contains("user-agent: jaxe-launcher/") && !request.contains("origin:"));
    }
    // Neither the window nor the browser got what only the relay and the launcher may know.
    let told = all_told(&test) + page + &last;
    for secret in [
        "jxt_",
        "TesterKey",
        "a+b",
        sent["verifier"].as_str().unwrap(),
    ] {
        assert!(!told.contains(secret), "{secret}");
    }
}

#[test]
fn two_logins_have_other_secrets() {
    let pages: Vec<_> = (0..2)
        .map(|i| {
            let test = testing::ctx(&format!("login-random-{i}"));
            let server = Server::new(vec![open_login()]);
            let (send, page) = std::sync::mpsc::channel();
            outside(&test, |outside| {
                outside.relay = server.relay();
                outside.ports = vec![0];
                outside.browse = Box::new(move |page| send.send(page.to_owned()).is_err());
            });
            assert!(login::log_in(&test.ctx, &Script::default()).is_err());
            page.recv().unwrap()
        })
        .collect();
    for name in ["state", "code_challenge"] {
        assert_ne!(part(&pages[0], name), part(&pages[1], name));
    }
}

/// How a login ends whose browser comes back with `query`.
fn end(name: &str, answers: Vec<String>, query: Option<&'static str>) -> String {
    let test = testing::ctx(name);
    test.change(&[("TesterKey", "jxt_the_one_from_before")])
        .unwrap();
    let server = Server::new(answers);
    outside(&test, |outside| {
        outside.relay = server.relay();
        if let Some(query) = query {
            outside.ports = vec![0];
            outside.browse = browser(query);
        }
    });
    let end = login::log_in(&test.ctx, &Script::default());
    // An earlier login stays when a new one does not work.
    assert_eq!(saved(&test).0, "jxt_the_one_from_before");
    let Err(Stop::Failed(lines)) = end else {
        panic!("{end:?}")
    };
    lines[0].english()
}

const OFF: &str = "The login with Fluxer is not switched on yet. You can send reports without it.";
const OFFLINE: &str = "The report service cannot be reached. Check your connection.";

#[test]
fn a_relay_without_the_login_says_so_before_the_browser_opens() {
    let config = |authorize: &str, client: &str| {
        answer(
            200,
            &json!({ "ok": true, "authorize": authorize, "client_id": client }).to_string(),
        )
    };
    let failed = |word: &str| format!("The login did not work ({word}). Try again later.");
    let bad = failed("bad_address");
    let cases = [
        (refusal(503, "login_off"), OFF.to_owned()),
        (refusal(404, "not_found"), OFF.to_owned()),
        (answer(404, "<html>nothing here"), OFF.to_owned()),
        (answer(405, ""), failed("http 405")),
        (
            answer(500, "{\"ok\":false,\"error\":\"<script>jxt_x\"}"),
            failed("http 500"),
        ),
        (answer(200, "{\"ok\":tr"), failed("http 200")),
        (answer(200, &"x".repeat(70 << 10)), failed("http 200")),
        (
            "HTTP/1.1 302 x\r\nLocation: https://example.org/\r\nContent-Length: 0\r\n\r\n"
                .to_owned(),
            failed("http 302"),
        ),
        ("no server at all\r\n\r\n".to_owned(), OFFLINE.to_owned()),
        (String::new(), OFFLINE.to_owned()),
        (
            refusal(429, "too_many_logins"),
            "Too many logins from this connection. Try again in an hour.".to_owned(),
        ),
        (
            config("http://fluxer.com/oauth2/authorize", "1"),
            bad.clone(),
        ),
        (config("https://fluxer.com.example.org/x", "1"), bad.clone()),
        (config("https://fluxer.com@example.org/x", "1"), bad.clone()),
        (config("https://example.org/fluxer.com/", "1"), bad.clone()),
        (config("https://fluxer.com/a?b=c", "1"), bad.clone()),
        (config("https://fluxer.com/a\" & calc", "1"), bad.clone()),
        (config("file:///C:/Windows/notepad.exe", "1"), bad.clone()),
        (config(AUTHORIZE, "1&scope=all"), bad.clone()),
        (answer(200, "{\"ok\":true}"), bad),
    ];
    for (i, (answer, text)) in cases.into_iter().enumerate() {
        assert_eq!(
            end(&format!("login-off-{i}"), vec![answer.clone()], None),
            text,
            "{answer}"
        );
    }
}

#[test]
fn a_login_the_relay_does_not_take_says_why() {
    let failed = |word: &str| format!("The login did not work ({word}). Try again later.");
    let key = |key: &str| {
        answer(
            200,
            &json!({ "ok": true, "key": key, "name": "x" }).to_string(),
        )
    };
    let cases = [
        (
            refusal(403, "not_tester"),
            "You are logged in at Fluxer, but this account does not have the Tester role in the jaxe community.".to_owned(),
        ),
        (refusal(400, "bad_login"), failed("bad_login")),
        (refusal(502, "fluxer_failed"), failed("fluxer_failed")),
        (refusal(503, "login_off"), OFF.to_owned()),
        (answer(500, "x"), failed("http 500")),
        (String::new(), OFFLINE.to_owned()),
        (key("jxt_fx_short"), failed("unknown")),
        (key("jxt_fx_has a space in it 0001"), failed("unknown")),
        (key("jxt_fx_two_lines_of_text\r\nTheme=Gold"), failed("unknown")),
        (key(&format!("jxt_fx_{}", "x".repeat(200))), failed("unknown")),
    ];
    for (i, (answer, text)) in cases.into_iter().enumerate() {
        let name = format!("login-refused-{i}");
        assert_eq!(
            end(
                &name,
                vec![open_login(), answer.clone()],
                Some("code=1&state=STATE")
            ),
            text,
            "{answer}"
        );
    }
    let denied = "The login was cancelled in the browser.";
    for (i, query) in ["error=access_denied&state=STATE", "code=&state=STATE"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            end(
                &format!("login-denied-{i}"),
                vec![open_login()],
                Some(query)
            ),
            denied
        );
    }
}

#[test]
fn taken_ports_no_browser_and_no_answer_are_told() {
    let try_with = |name: &str, change: &dyn Fn(&mut Outside)| {
        let test = testing::ctx(name);
        let server = Server::new(vec![open_login()]);
        outside(&test, |outside| {
            outside.relay = server.relay();
            outside.patience = Duration::from_millis(300);
            change(outside);
        });
        match login::log_in(&test.ctx, &Script::default()) {
            Err(Stop::Failed(lines)) => lines[0].english(),
            other => panic!("{other:?}"),
        }
    };
    let taken: Vec<_> = (0..2)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let ports: Vec<_> = taken
        .iter()
        .map(|l| l.local_addr().unwrap().port())
        .collect();
    assert_eq!(
        try_with("login-ports", &|outside| outside.ports = ports.clone()),
        format!(
            "Another program uses the ports the login needs ({}, {}). Close it and try again.",
            ports[0], ports[1]
        )
    );
    let no_browser = try_with("login-browser", &|outside| {
        outside.ports = vec![ports[0], 0];
        outside.browse = Box::new(|_| false);
    });
    assert_eq!(no_browser, "The browser could not be opened.");
    let no_answer = try_with("login-timeout", &|outside| {
        outside.ports = vec![0];
        outside.browse = Box::new(|_| true);
    });
    assert_eq!(no_answer, "No answer from the browser. Try again.");
}

#[test]
fn a_login_can_be_given_up_at_any_moment() {
    for (i, answers) in [
        vec![SILENCE.to_owned()],
        vec![open_login()],
        vec![open_login(), SILENCE.to_owned()],
    ]
    .into_iter()
    .enumerate()
    {
        let test = testing::ctx(&format!("login-cancel-{i}"));
        let server = Server::new(answers.clone());
        outside(&test, |outside| {
            outside.relay = server.relay();
            outside.ports = vec![0];
            outside.browse = match i {
                2 => browser("code=1&state=STATE"),
                _ => Box::new(|_| true),
            };
        });
        action(&test.ctx, "login", Value::Null).unwrap();
        until("request", || server.asked().len() == answers.len());
        std::thread::sleep(Duration::from_millis(150));
        let start = Instant::now();
        test.jobs.cancel();
        assert_eq!(ended(&test, "reports.login").0, "cancelled");
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(saved(&test), (String::new(), None));
    }
}

#[test]
fn a_login_that_cannot_be_kept_is_told_without_the_key() {
    let test = testing::ctx("login-unsaved");
    let server = Server::new(vec![open_login(), key_for("ExampleTester")]);
    fs::remove_file(test.install.ini()).unwrap();
    outside(&test, |outside| {
        outside.relay = server.relay();
        outside.ports = vec![0];
        outside.browse = browser("code=1&state=STATE");
    });
    action(&test.ctx, "login", Value::Null).unwrap();
    let (outcome, lines) = ended(&test, "reports.login");
    assert_eq!(outcome, "failed");
    assert_eq!(
        lines,
        [
            "The login worked, but the launcher could not keep it: jaxe.ini could not be written. Try again."
        ]
    );
    assert!(!all_told(&test).contains("jxt_"));
}

#[test]
fn logging_out_forgets_key_and_name_also_when_offline() {
    let out = [
        (vec![answer(200, "{\"ok\":true}")], 1),
        (vec![refusal(404, "not_found")], 1),
        (vec![], 0),
    ];
    for (i, (answers, calls)) in out.into_iter().enumerate() {
        let test = testing::ctx(&format!("logout-{i}"));
        test.change(&[("TesterKey", KEY), ("TesterName", "ExampleTester")])
            .unwrap();
        assert_eq!(
            fact(&test),
            json!({ "loggedIn": true, "earlier": false, "name": "ExampleTester" })
        );
        let server = Server::new(answers);
        outside(&test, |outside| {
            if calls > 0 {
                outside.relay = server.relay();
            }
        });
        action(&test.ctx, "logout", Value::Null).unwrap();
        let (outcome, lines) = ended(&test, "reports.logout");
        assert_eq!(outcome, "done");
        assert_eq!(
            lines,
            ["Logged out. Reports from this PC now have the normal limits."]
        );
        assert_eq!(saved(&test), (String::new(), Some(String::new())));
        assert_eq!(fact(&test), nobody());
        assert_eq!(server.asked().len(), calls);
        if let Some(asked) = server.texts().first() {
            assert!(asked.starts_with("POST /v1/logout HTTP/1.1\r\n"));
            assert!(asked.ends_with(&json!({ "key": KEY }).to_string()));
        }
        assert!(!all_told(&test).contains("jxt_"));
    }
}

#[test]
fn a_key_typed_into_an_earlier_launcher_is_no_login_and_can_be_removed() {
    let test = testing::ctx("login-typed");
    assert_eq!(fact(&test), nobody());
    let earlier = json!({ "loggedIn": false, "earlier": true, "name": null });
    // A mistyped one as well, and a name does not make a login of it.
    for ini in [
        "TesterKey=jxt_typed_by_hand_000001\r\n",
        "TesterKey=  mistyped \r\n",
        "TesterKey=jxt_typed_by_hand_000001\r\nTesterName=ExampleTester\r\n",
    ] {
        test.file("jaxe/jaxe.ini", ini);
        assert_eq!(fact(&test), earlier, "{ini}");
    }
    // It is not one of the login's keys, so there is nothing to end at the relay.
    let server = Server::new(vec![answer(200, "{\"ok\":true}")]);
    outside(&test, |outside| outside.relay = server.relay());
    let done = login::log_out(&test.ctx).unwrap().unwrap();
    assert_eq!(
        done.english(),
        "Logged out. Reports from this PC now have the normal limits."
    );
    assert_eq!(server.asked().len(), 0);
    assert_eq!(fact(&test), nobody());
    // A name that stayed without its key, and one that somebody wrote into the file.
    test.file(
        "jaxe/jaxe.ini",
        "TesterKey=\r\nTesterName=ExampleTester\r\n",
    );
    assert_eq!(fact(&test), nobody());
    let ini = format!("TesterKey={KEY}\r\nTesterName=<b>\r\n");
    test.file("jaxe/jaxe.ini", ini);
    assert_eq!(
        fact(&test),
        json!({ "loggedIn": true, "earlier": false, "name": "b" })
    );
    assert!(!all_told(&test).contains("jxt_"));
}

#[test]
fn the_window_can_neither_read_nor_set_the_login() {
    let test = testing::ctx("login-hidden");
    test.change(&[("TesterKey", KEY), ("TesterName", "ExampleTester")])
        .unwrap();
    let snapshot = serde_json::to_string(&test.store.load()).unwrap();
    assert!(!snapshot.contains("Tester"));
    for key in ["TesterKey", "TesterName"] {
        let changes = [(key.to_owned(), "x".to_owned())].into();
        assert!(test.store.save(&changes, |_| true).is_err(), "{key}");
    }
}

#[test]
fn a_browser_that_comes_in_pieces_is_understood_and_a_flood_is_not_kept() {
    let test = testing::ctx("login-pieces");
    let server = Server::new(vec![open_login(), key_for("")]);
    outside(&test, |outside| {
        outside.relay = server.relay();
        outside.ports = vec![0];
        outside.browse = Box::new(|page| {
            let (port, state) = (port_of(page), part(page, "state"));
            std::thread::spawn(move || {
                let flood = "x".repeat(40 << 10);
                let _ = std::panic::catch_unwind(|| {
                    visit(port, &format!("/callback?code=1&state={flood}"))
                });
                let mut peer = TcpStream::connect(("127.0.0.1", port)).unwrap();
                for piece in format!("GET /callback?state={state}&code=1 HTTP/1.1\r\nA: b\r\n\r\n")
                    .as_bytes()
                    .chunks(20)
                {
                    peer.write_all(piece).unwrap();
                    std::thread::sleep(Duration::from_millis(20));
                }
                let _ = peer.read(&mut [0; 100]);
            });
            true
        });
    });
    let done = login::log_in(&test.ctx, &Script::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        done.english(),
        "Logged in. Reports from this PC now have the tester limits."
    );
    assert_eq!(
        fact(&test),
        json!({ "loggedIn": true, "earlier": false, "name": null })
    );
}

#[test]
fn a_browser_with_long_headers_gets_in_and_sees_the_page() {
    let test = testing::ctx("login-long");
    let server = Server::new(vec![open_login(), key_for("ExampleTester")]);
    let (told, answers) = std::sync::mpsc::channel();
    outside(&test, |outside| {
        outside.relay = server.relay();
        outside.ports = vec![0];
        outside.patience = Duration::from_secs(5);
        outside.browse = Box::new(move |page| {
            let (port, state, told) = (port_of(page), part(page, "state"), told.clone());
            std::thread::spawn(move || {
                // Cookies of other pages on this PC go to every port of it.
                let ask = |state: &str| {
                    let mut peer = TcpStream::connect(("127.0.0.1", port)).unwrap();
                    let cookie = "c".repeat(100 << 10);
                    let _ = write!(
                        peer,
                        "GET /callback?code=1&state={state} HTTP/1.1\r\nCookie: {cookie}\r\n\r\n"
                    );
                    let mut answer = String::new();
                    let end = peer.read_to_string(&mut answer).map_err(|e| e.kind());
                    told.send((answer, end.is_ok())).unwrap();
                };
                ask("guess");
                ask(&state);
            });
            true
        });
    });
    let done = login::log_in(&test.ctx, &Script::default());
    assert!(done.is_ok(), "{done:?}");
    assert_eq!(saved(&test).0, KEY);
    let answers: Vec<(String, bool)> = answers.into_iter().take(2).collect();
    assert!(answers[0].0.starts_with("HTTP/1.1 404 ") && answers[0].1);
    assert!(answers[1].0.contains("Go back to the jaxe launcher") && answers[1].1);
}
