//! The tester login with Fluxer: OAuth2 with PKCE in the player's browser, which comes back to a port of this PC. The
//! relay gives a key for it. The key stays in Rust and in `jaxe.ini`; no error, log or event has it.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::relay::{Body, LOOK, Relay, call, version};
use super::{Outside, pattern};
use crate::ctx::Ctx;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Ui};

/// The only page a login is opened on.
const HOST: &str = "https://fluxer.com/";
/// The relay asks Fluxer up to four times, 8 seconds each at most.
const RELAY_SECONDS: u64 = 40;
/// How long a connection may take to say what it wants, and how many may take their time at once.
const REQUEST: Duration = Duration::from_secs(2);
const LARGEST_REQUEST: usize = 16 << 10;
const CONNECTIONS: usize = 16;

/// What the relay gives for a login.
pub struct Login {
    key: String,
    pub name: String,
}

pub fn base64url(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    bytes
        .chunks(3)
        .flat_map(|three| {
            let bits = three.iter().fold(0u32, |bits, b| bits << 8 | u32::from(*b))
                << (8 * (3 - three.len()));
            (0..=three.len())
                .map(move |i| char::from(LETTERS[(bits >> (18 - 6 * i) & 63) as usize]))
        })
        .collect()
}

/// Whether a key is from a login. An earlier launcher had others typed in.
pub fn is_login(key: &str) -> bool {
    key.starts_with("jxt_fx_")
}

/// Runs a call to the relay while the player can still give up. What it brings after that is dropped.
fn patiently<T: Send + 'static>(
    ui: &dyn Ui,
    work: impl FnOnce() -> T + Send + 'static,
) -> Done<Option<T>> {
    let (done, result) = channel();
    thread::spawn(move || done.send(work()));
    loop {
        match result.recv_timeout(LOOK) {
            Ok(value) => return Ok(Some(value)),
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Err(RecvTimeoutError::Timeout) => ui.check()?,
        }
    }
}

/// `Invoke-FluxerLogin`: the relay's answer, or a word about what went wrong.
fn run(ui: &dyn Ui, outside: &Arc<Outside>, install: &str) -> Done<Result<Login, String>> {
    let failed = |word: &str| Ok(Err(word.to_owned()));
    let relay = outside.relay.clone();
    let address = relay.login("/v1/login");
    let own = version(install).to_owned();
    let config = match patiently(ui, move || call(&address, &own, RELAY_SECONDS, None))? {
        Some(Ok(config)) => config,
        Some(Err(word)) => return Ok(Err(word)),
        None => return failed("unknown"),
    };
    // The browser is only ever sent to Fluxer, whatever the answer says.
    static PATH: LazyLock<Regex> = pattern!("^[A-Za-z0-9/_.-]{1,200}$");
    static NUMBER: LazyLock<Regex> = pattern!("^[0-9]{1,32}$");
    let text = |name: &str| config[name].as_str().unwrap_or_default().to_owned();
    let (authorize, client) = (text("authorize"), text("client_id"));
    let is_fluxer = authorize
        .strip_prefix(HOST)
        .is_some_and(|path| PATH.is_match(path));
    if !is_fluxer || !NUMBER.is_match(&client) {
        return failed("bad_address");
    }
    let mut ports = outside.ports.iter();
    let Some(listener) =
        ports.find_map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).ok())
    else {
        return failed("login_ports");
    };
    let mut random = [0; 64];
    super::random(&mut random)?;
    let (verifier, state) = (base64url(&random[..32]), base64url(&random[32..]));
    let challenge = base64url(&Sha256::digest(&verifier));
    let port = listener.local_addr()?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let page = format!(
        "{authorize}?response_type=code&client_id={client}&scope=identify\
         &redirect_uri=http%3A%2F%2F127.0.0.1%3A{port}%2Fcallback\
         &state={state}&code_challenge={challenge}&code_challenge_method=S256"
    );
    if !(outside.browse)(&page) {
        return failed("login_browser");
    }
    ui.step(text!("reports.loginWait"), None);
    let code = match wait(ui, &listener, &state, outside.patience)? {
        Some(Back::Code(code)) => code,
        Some(Back::Denied) => return failed("login_denied"),
        None => return failed("login_timeout"),
    };
    drop(listener);
    ui.step(text!("reports.loginCheck"), None);
    let content = json!({ "code": code, "verifier": verifier, "redirect_uri": redirect });
    let own = version(install).to_owned();
    let answer = patiently(ui, move || {
        post(&relay, &own, "/v1/login", &content, RELAY_SECONDS)
    })?;
    Ok(match answer {
        Some(answer) => answer.and_then(|answer| read(&answer)),
        None => Err("unknown".to_owned()),
    })
}

fn post(
    relay: &Relay,
    version: &str,
    path: &str,
    content: &Value,
    seconds: u64,
) -> Result<Value, String> {
    let content = content.to_string().into_bytes();
    let body = Body::new("application/json; charset=utf-8", content);
    call(&relay.login(path), version, seconds, Some(body))
}

fn read(answer: &Value) -> Result<Login, String> {
    static KEY: LazyLock<Regex> = pattern!("^jxt_fx_[A-Za-z0-9_-]{16,90}$");
    let key = answer["key"].as_str().unwrap_or_default();
    if !KEY.is_match(key) {
        return Err("unknown".to_owned());
    }
    Ok(Login {
        key: key.to_owned(),
        name: clean_name(answer["name"].as_str().unwrap_or_default()),
    })
}

/// A Fluxer tag has letters, digits, `_` and `#`.
pub fn clean_name(name: &str) -> String {
    let fits = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '#');
    name.chars().filter(fits).take(64).collect()
}

/// How the browser came back.
#[derive(Debug, PartialEq, Eq)]
enum Back {
    Code(String),
    Denied,
}

/// Waits for the request with this login's `state`. Browsers also open connections they say nothing on, and other pages
/// could send some: each is heard on its own thread, and only the right one counts.
fn wait(
    ui: &dyn Ui,
    listener: &TcpListener,
    state: &str,
    patience: Duration,
) -> Done<Option<Back>> {
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    let (heard, back): (_, Receiver<Back>) = channel();
    let alive = Arc::new(());
    while start.elapsed() < patience {
        ui.check()?;
        if let Ok(back) = back.recv_timeout(LOOK / 4) {
            return Ok(Some(back));
        }
        while Arc::strong_count(&alive) <= CONNECTIONS
            && let Ok((peer, _)) = listener.accept()
        {
            let (heard, state, alive) = (heard.clone(), state.to_owned(), alive.clone());
            thread::spawn(move || {
                let _ = hear(peer, &state, &heard);
                drop(alive);
            });
        }
    }
    Ok(None)
}

/// Reads one request and answers it: the last page of the login for the right one, 404 for any other. Only the first
/// line counts, so of a long request the start is enough: browsers send this port all their cookies for 127.0.0.1.
fn hear(mut peer: TcpStream, state: &str, heard: &Sender<Back>) -> io::Result<()> {
    peer.set_nonblocking(false)?;
    peer.set_write_timeout(Some(REQUEST))?;
    let start = Instant::now();
    let mut request = vec![];
    let is_long = |request: &[u8]| request.len() >= LARGEST_REQUEST;
    while !is_long(&request) && !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let left = REQUEST.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        peer.set_read_timeout(Some(left))?;
        let mut part = [0; 4096];
        match peer.read(&mut part)? {
            0 => return Ok(()),
            n => request.extend_from_slice(&part[..n]),
        }
    }
    let back = read_request(&String::from_utf8_lossy(&request), state);
    let (status, page) = match back {
        Some(_) => ("200 OK", last_page()),
        None => ("404 Not Found", String::new()),
    };
    let length = page.len();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {length}\r\n\
         Referrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    );
    // The login goes on even when the browser does not wait for the page.
    let _ = peer.write_all((head + &page).as_bytes());
    if let Some(back) = back {
        let _ = heard.send(back);
    }
    if is_long(&request) {
        // Closed with a part of the request unread, the connection would take the page with it.
        peer.shutdown(Shutdown::Write)?;
        peer.set_read_timeout(Some(REQUEST))?;
        let start = Instant::now();
        while start.elapsed() < REQUEST && peer.read(&mut [0; 4096])? > 0 {}
    }
    Ok(())
}

fn last_page() -> String {
    let text = text!("reports.loginPage").english();
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>jaxe</title>\
         <p style=\"font:18px system-ui;margin:15vh auto;max-width:30em;text-align:center\">{text}"
    )
}

/// What a request brings. `None` for one that is not this login's.
fn read_request(request: &str, state: &str) -> Option<Back> {
    static CALLBACK: LazyLock<Regex> = pattern!(r"^GET /callback\?(\S+) HTTP/1");
    let query = &CALLBACK.captures(request)?[1];
    let value = |name: &str| {
        let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
        pairs
            .find(|(key, _)| *key == name)
            .map(|(_, value)| unescape(value))
    };
    if value("state").as_deref() != Some(state) {
        return None;
    }
    Some(match value("code").filter(|code| !code.is_empty()) {
        Some(code) => Back::Code(code),
        None => Back::Denied,
    })
}

/// `Uri.UnescapeDataString`: `%2B` is a plus, and a plus stays one.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes
            .get(at + 1..at + 3)
            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit));
        let code = code
            .filter(|_| bytes[at] == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok());
        match code.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                plain.push(byte);
                at += 3;
            }
            None => {
                plain.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&plain).into_owned()
}

/// `Get-LoginErrorText`.
fn error_text(word: &str, ports: &[u16]) -> Text {
    match word {
        "not_tester" => text!("reports.notTester"),
        // A relay from before the login does not know its address.
        "login_off" | "not_found" | "http 404" => text!("reports.loginOff"),
        "login_denied" => text!("reports.loginDenied"),
        "login_timeout" => text!("reports.loginTimeout"),
        "login_ports" => {
            let ports: Vec<_> = ports.iter().map(u16::to_string).collect();
            text!("reports.loginPorts", &ports.join(", "))
        }
        "login_browser" => text!("reports.loginBrowser"),
        "too_many_logins" => text!("reports.loginMany"),
        "offline" | "timeout" => text!("reports.loginOffline"),
        word => text!("reports.loginFailed", word),
    }
}

/// Logs in, keeps the key and says who it is.
pub fn log_in(ctx: &Ctx, ui: &dyn Ui) -> Done<Option<Text>> {
    let outside = ctx.reports.outside();
    ui.step(text!("reports.loginStart"), None);
    let result = run(ui, outside, &ctx.install.version());
    // The browser is in front of the launcher now.
    ctx.window.show(true);
    let login = result?.map_err(|word| error_text(&word, &outside.ports))?;
    let saved = ctx.change(&[("TesterKey", &login.key), ("TesterName", &login.name)]);
    saved.map_err(|_| text!("reports.loginNotSaved"))?;
    Ok(Some(match login.name.as_str() {
        "" => text!("reports.loginDoneNoName"),
        name => text!("reports.loginDone", name),
    }))
}

/// Forgets the login, or the key of an earlier launcher, and tells the relay of a login. When that cannot be reached, the
/// login ends there once it goes unused.
pub fn log_out(ctx: &Ctx) -> Done<Option<Text>> {
    let key = ctx.settings().get("TesterKey").trim().to_owned();
    forget(ctx).map_err(|()| text!("reports.logoutNotSaved"))?;
    if is_login(&key) {
        let _ = post(
            &ctx.reports.outside().relay,
            version(&ctx.install.version()),
            "/v1/logout",
            &json!({ "key": key }),
            10,
        );
    }
    Ok(Some(text!("reports.logoutDone")))
}

pub fn forget(ctx: &Ctx) -> Result<(), ()> {
    let forgotten = ctx.change(&[("TesterKey", ""), ("TesterName", "")]);
    forgotten.map(drop).map_err(drop)
}
