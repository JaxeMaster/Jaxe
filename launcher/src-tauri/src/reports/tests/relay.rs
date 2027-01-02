//! The calls themselves: who they say they are, that they go nowhere else, and that a report can be given up.

use std::sync::atomic::Ordering;

use ureq::Agent;

use super::*;
use crate::reports::login;
use crate::reports::relay::{Body, GIVEN_UP, call_with, send, version};
use crate::ui::{Script, Stop};

const LOGIN: &str = "jxt_fx_made-up_key_for_a_test_0001";

#[test]
fn every_call_carries_the_version_of_the_install() {
    let versions = [
        (Some("2026.12.24.3\r\n"), "2026.12.24.3"),
        (Some("2026.12.24.3\r\nX-Other: 1"), "unknown"),
        (Some("a version"), "unknown"),
        (Some(""), "unknown"),
        (None, "2026.12.09.2"),
    ];
    for (i, (file, expected)) in versions.into_iter().enumerate() {
        let test = install(&format!("relay-version-{i}"));
        if let Some(text) = file {
            test.file("jaxe/version.txt", text);
        }
        test.change(&[("TesterKey", LOGIN)]).unwrap();
        let config = json!({
            "ok": true, "authorize": "https://fluxer.com/oauth2/authorize", "client_id": "1",
        });
        let fine = || answer(200, "{\"ok\":true}");
        let refused = answer(403, "{\"ok\":false,\"error\":\"not_tester\"}");
        let server = Server::new(vec![
            fine(),
            answer(200, &config.to_string()),
            refused,
            fine(),
        ]);
        outside(&test, |outside| {
            outside.relay = server.relay();
            outside.ports = vec![0];
            outside.browse = super::login::browser("code=1&state=STATE");
        });
        let ui = Script::default();
        let about = About::Feedback("a report");
        assert_eq!(
            crate::reports::send(&test.ctx, &ui, &about, false),
            Ok(false)
        );
        assert!(login::log_in(&test.ctx, &ui).is_err());
        login::log_out(&test.ctx).unwrap();
        let asked = server.texts();
        let calls: Vec<_> = asked
            .iter()
            .map(|request| request.lines().next().unwrap())
            .collect();
        assert_eq!(
            calls,
            [
                "POST /v1/report HTTP/1.1",
                "GET /v1/login HTTP/1.1",
                "POST /v1/login HTTP/1.1",
                "POST /v1/logout HTTP/1.1"
            ]
        );
        for request in &asked {
            let request = request.to_lowercase();
            let agents: Vec<_> = request
                .lines()
                .filter_map(|line| line.strip_prefix("user-agent: "))
                .collect();
            assert_eq!(agents, [format!("jaxe-launcher/{expected}")]);
        }
        assert!(asked[0].contains(&format!("\"version\":\"{expected}\"")));
    }
    assert_eq!(version(&"1".repeat(32)), "1".repeat(32));
    assert_eq!(version(&"1".repeat(33)), "unknown");
}

#[test]
fn a_redirect_is_not_followed_with_a_report_or_a_key() {
    // The launcher's own agent would follow one to HTTPS. This one would follow any.
    let agent: Agent = Agent::config_builder()
        .max_redirects(10)
        .build()
        .new_agent();
    for status in [301, 302, 303, 307, 308] {
        for post in [false, true] {
            let fine = answer(200, "{\"ok\":true}");
            let elsewhere = Server::new(vec![fine]);
            let to = &elsewhere.address;
            let server = Server::new(vec![format!(
                "HTTP/1.1 {status} x\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )]);
            let body = post.then(|| {
                let mut body = Body::new("text/plain", b"a report".to_vec());
                body.key = Some(LOGIN.to_owned());
                body
            });
            assert_eq!(
                call_with(&agent, &server.address, "9.9", 5, body),
                Err(format!("http {status}"))
            );
            assert_eq!(elsewhere.asked().len(), 0, "{status}, {post}");
        }
    }
}

#[test]
fn a_report_given_up_on_its_way_does_not_arrive() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1/report", listener.local_addr().unwrap());
    let relay = Relay {
        reports: address.clone(),
        builtin: address,
    };
    // More than the system keeps for a relay that does not read.
    let whole = 64 << 20;
    let ui = Arc::new(Script::default());
    let (given_up, over) = std::sync::mpsc::channel::<()>();
    let player = ui.clone();
    let server = std::thread::spawn(move || {
        let mut start = vec![0; 1000];
        // Other programs also look at what listens on this PC.
        let mut peer = loop {
            let (mut peer, _) = listener.accept().unwrap();
            if peer.read_exact(&mut start).is_ok() && start.starts_with(b"POST ") {
                break peer;
            }
        };
        player.stop.store(true, Ordering::Relaxed);
        over.recv().unwrap();
        // The line works again.
        start.len() + std::io::copy(&mut peer, &mut std::io::sink()).unwrap_or(0) as usize
    });
    let start = Instant::now();
    let report = Body::new("text/plain", vec![b'x'; whole]);
    assert_eq!(send(&*ui, &relay, "9.9", report), Err(GIVEN_UP.to_owned()));
    assert!(start.elapsed() < Duration::from_secs(5));
    given_up.send(()).unwrap();
    let got = server.join().unwrap();
    assert!(got < whole, "{got}");

    // Given up before it began.
    let server = Server::new(vec![answer(200, "{\"ok\":true}")]);
    let report = Body::new("text/plain", b"x".to_vec());
    assert_eq!(
        send(&*ui, &server.relay(), "9.9", report),
        Err(GIVEN_UP.to_owned())
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(server.asked().len(), 0);
}

/// Gives a feedback up when it is out already. How its job ends then, and what the window was told.
fn too_late(name: &str, answer: String) -> (String, String) {
    let test = install(name);
    let held = Held::new(answer);
    outside(&test, |outside| outside.relay = held.relay.clone());
    let words = json!({ "text": "a report of a test", "logs": false });
    action(&test.ctx, "feedback", words).unwrap();
    held.arrived();
    test.jobs.cancel();
    until("step", || all_told(&test).contains("reports.alreadyOut"));
    assert!(test.jobs.busy());
    held.answer();
    let (outcome, lines) = ended(&test, "reports.feedback");
    let toasts = test.events().into_iter().map(|(_, event)| event);
    let toasts = toasts.filter(|event| event["type"] == "toast");
    let toasts = toasts.map(|event| english(&event["text"]));
    (outcome, lines.into_iter().chain(toasts).collect())
}

#[test]
fn a_report_that_is_out_is_waited_for_and_told_as_it_is() {
    assert_eq!(
        too_late("relay-late", answer(200, "{\"ok\":true}")),
        ("done".to_owned(), "Sent. Thank you!".to_owned())
    );
    let (outcome, told) = too_late("relay-late-refused", answer(500, "x"));
    assert_eq!(outcome, "cancelled");
    assert!(
        told.starts_with("Delivery could not be confirmed (http 500)."),
        "{told}"
    );
}

#[test]
fn a_feedback_given_up_in_time_says_that_it_was_not_sent() {
    let test = install("relay-in-time");
    // Nobody answers there, not even with a connection.
    outside(&test, |outside| {
        outside.relay.reports = "http://127.0.0.1:1/v1/report".to_owned();
    });
    let ui = Script::default();
    ui.stop.store(true, Ordering::Relaxed);
    let about = About::Feedback("a report");
    let result = crate::reports::send(&test.ctx, &ui, &about, true);
    assert_eq!(result, Err(GIVEN_UP.to_owned()));
    let lines = result_text(&result);
    assert_eq!(crate::reports::given_up(&ui, lines), Stop::Cancelled);
    assert_eq!(ui.told(), ["Cancelled. The report was not sent."]);
}
