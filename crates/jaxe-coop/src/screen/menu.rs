//! Co-op's page of the settings menu (F10; pad: as the menu is opened there): the
//! menu shows it as its Co-op tab, between Game and Keys, and asks it for its rows about
//! four times a second while it shows (`jaxe_hle::settings::set_other_page`). Its rows, in
//! four parts under headings:
//!
//! - **Play**: host, stop, join one of the recent hosts, the clipboard's address or one
//!   typed, join the last host again, copy this PC's address;
//! - **Connection**: state, the other player, ping, loss, traffic, every check;
//! - **Settings**: co-op's own `settings.ini`;
//! - **Debug**: counters for us.
//!
//! It drives co-op through [`crate::control`] in this process: commands are lines of
//! its `HELP`, run on a thread of their own (a name is looked up there, never on the input
//! poll's thread). What shows is drawn from `control::status_text`'s lines.
//!
//! The notices ("Kite joined", "connection lost") slide in under co-op's status panel and
//! out again when the last one has had its time ([`Toasts`]).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::feed::Slid;
use jaxe_abi::page::{OtherPage, PageAct, PageKind, PageRow, PageView};
use jaxe_abi::panel::{Band, Panel, Row, Span, Tone};

const TOAST_IN: Duration = Duration::from_millis(200);
const TOAST_OUT: Duration = Duration::from_millis(260);
/// A second press of Stop within this long stops while someone is connected.
const CONFIRM_FOR: Duration = Duration::from_secs(3);
/// An answer stays this long at the bottom of the page.
const SAID_FOR: Duration = Duration::from_secs(4);
/// Notices shown at once, newest last.
const TOASTS: usize = 3;

const GOOD: Tone = Tone::Now;
const BAD: Tone = Tone::Rgb([236, 96, 96]);

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// How far `since` is into `of`, 0 to 1.
fn progress(since: Instant, of: Duration, now: Instant) -> f32 {
    (now.saturating_duration_since(since).as_secs_f32() / of.as_secs_f32()).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// The status
// ---------------------------------------------------------------------------

/// `control::status_text`'s `key=value` lines (some keys repeat).
#[derive(Default, Clone)]
pub struct Status(Vec<(String, String)>);

impl Status {
    pub fn parse(text: &str) -> Self {
        Self(
            text.lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map_or("", |(_, v)| v.as_str())
    }

    pub fn all(&self, key: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn loaded(&self) -> bool {
        self.get("loaded") == "1"
    }

    fn phase(&self) -> &str {
        self.get("phase")
    }

    fn running(&self) -> bool {
        matches!(
            self.phase(),
            "hosting" | "connecting" | "connected" | "reconnecting"
        )
    }

    fn guest(&self) -> bool {
        self.get("role") == "guest"
    }

    /// This PC's address for the other player: its LAN address and the port hosted on.
    pub fn my_address(&self) -> String {
        let port = self
            .get("local")
            .rsplit(':')
            .next()
            .filter(|p| *p != "0" && !p.is_empty())
            .unwrap_or(self.get("set.port"));
        let ip = if self.get("lan").is_empty() {
            "?"
        } else {
            self.get("lan")
        };
        format!("{ip}:{port}")
    }
}

/// "1m 20s", "12s".
fn duration(seconds: &str) -> String {
    let s: u64 = seconds.parse().unwrap_or(0);
    if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// What co-op is doing, in one line for a player, and its colour.
pub fn summary(s: &Status) -> (String, Tone) {
    let peer = if s.get("peer").is_empty() {
        "the other player"
    } else {
        s.get("peer")
    };
    let ping = if s.get("rtt_ms").is_empty() {
        String::new()
    } else {
        format!(", {} ms", s.get("rtt_ms"))
    };
    match s.phase() {
        "off" => ("co-op is not loaded in this run".into(), Tone::Dim),
        "standby" => ("not playing together".into(), Tone::Dim),
        "hosting" => (
            format!("hosting: waiting on {}", s.my_address()),
            Tone::Value,
        ),
        "connecting" => (
            format!("joining {} ({})", s.get("host"), duration(s.get("for_s"))),
            Tone::Value,
        ),
        "reconnecting" => (
            format!("connection lost: retrying ({})", duration(s.get("for_s"))),
            BAD,
        ),
        "connected" => (format!("playing with {peer}{ping}"), GOOD),
        "stopping" => (format!("turning off: {} left", s.get("left")), Tone::Dim),
        other => (other.into(), Tone::Dim),
    }
}

/// An address as typed or pasted, if it looks like one (`host[:port]`, IPv6 in brackets).
pub fn address_in(text: &str) -> Option<String> {
    let t = text.lines().next()?.trim();
    let ok = !t.is_empty()
        && t.len() <= 64
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '[' | ']' | '-'));
    ok.then(|| t.to_string())
}

// ---------------------------------------------------------------------------
// The page's rows
// ---------------------------------------------------------------------------

fn row(label: impl Into<String>, kind: PageKind, about: impl Into<String>) -> PageRow {
    PageRow {
        label: label.into(),
        kind,
        tone: Tone::Value,
        when: ("", Tone::Dim),
        about: about.into(),
        effect: (String::new(), Tone::Dim),
        state: String::new(),
    }
}

fn heading(label: &str) -> PageRow {
    row(label, PageKind::Heading, "")
}

fn button(label: impl Into<String>, value: impl Into<String>, about: impl Into<String>) -> PageRow {
    row(label, PageKind::Button(value.into()), about)
}

fn info(label: impl Into<String>, value: impl Into<String>, about: impl Into<String>) -> PageRow {
    row(label, PageKind::Info(value.into()), about)
}

fn bad(mut r: PageRow, is: bool) -> PageRow {
    if is {
        r.tone = BAD;
    }
    r
}

fn choice(label: &str, picks: &[&str], current: &str, about: &str) -> PageRow {
    let picks: Vec<String> = picks.iter().map(|o| o.to_string()).collect();
    let at = picks.iter().position(|o| o == current).unwrap_or(0);
    row(label, PageKind::Choice { picks, at }, about)
}

const FROM_CLIPBOARD: &str = "address in clipboard";
const THIS_PC: &str = "127.0.0.1";

/// The labels of the rows that stop co-op.
const STOP: [&str; 3] = ["Stop hosting", "Disconnect", "Press again to stop"];

fn play_rows(s: &Status, confirming: bool) -> Vec<PageRow> {
    if !s.loaded() {
        let why = if s.get("error").is_empty() {
            "Settings below: Start with game = standby, then start the game again."
        } else {
            s.get("error")
        };
        let mut off = info("Co-op is off in this run", "-", why);
        off.tone = Tone::Dim;
        return vec![off];
    }
    let mut rows = Vec::new();
    match s.phase() {
        "standby" => rows.push(button(
            "Host a game",
            "",
            format!("The other player joins {}.", s.my_address()),
        )),
        "stopping" => rows.push(button(
            "Turning off",
            s.get("left"),
            "Removing what co-op made.",
        )),
        _ => {
            let label = match (confirming, s.guest()) {
                (true, _) => STOP[2],
                (false, true) => STOP[1],
                (false, false) => STOP[0],
            };
            let about = if confirming {
                "The other player is still here."
            } else {
                "Everything co-op made is removed, the crowd given back."
            };
            rows.push(button(label, "", about));
        }
    }
    let mut hosts: Vec<&str> = s.all("recent");
    if !hosts.contains(&THIS_PC) {
        hosts.push(THIS_PC);
    }
    hosts.push(FROM_CLIPBOARD);
    let about = if s.running() && s.guest() {
        "Joining another host leaves this one."
    } else {
        "Enter, Left/Right: a recent host or the clipboard's address, Enter: join."
    };
    let first = s.all("recent").first().copied().unwrap_or(THIS_PC);
    rows.push(choice("Join", &hosts, first, about));
    rows.push(row(
        "Type an address",
        PageKind::Typed,
        "Enter, type it (digits, dots, a colon and port), Enter to join.",
    ));
    if !s.get("set.peer").is_empty() {
        rows.push(button("Join the last host again", s.get("set.peer"), ""));
    }
    rows.push(button(
        "Copy my address",
        s.my_address(),
        format!(
            "To send to the other player; port {} must reach this PC.",
            s.get("set.port")
        ),
    ));
    rows
}

fn connection_rows(s: &Status) -> Vec<PageRow> {
    let (line, tone) = summary(s);
    let mut state = info(
        "State",
        format!("{} ({})", s.phase(), duration(s.get("for_s"))),
        line,
    );
    state.tone = tone;
    let mut rows = vec![state];
    if s.running() || s.phase() == "stopping" {
        let me = if s.guest() {
            format!("Guest of {}.", s.get("host"))
        } else {
            format!("Host on {}.", s.my_address())
        };
        rows.push(info(
            "Player",
            if s.get("peer").is_empty() {
                "-"
            } else {
                s.get("peer")
            },
            me,
        ));
        let ping = if s.get("rtt_ms").is_empty() {
            "-".to_string()
        } else {
            format!("{} ms", s.get("rtt_ms"))
        };
        rows.push(info(
            "Ping",
            ping,
            "The time a message takes there and back.",
        ));
        let loss: f32 = s.get("loss").parse().unwrap_or(0.0);
        let shown = if s.get("loss").is_empty() {
            "-".to_string()
        } else {
            format!("{}%", s.get("loss"))
        };
        rows.push(bad(
            info(
                "Loss",
                shown,
                "Packets that never came, over the last second.",
            ),
            loss >= 5.0,
        ));
        rows.push(info(
            "Traffic",
            format!("in {} / out {} kbit/s", s.get("kbps_in"), s.get("kbps_out")),
            format!("{} sent, {} received.", s.get("sent"), s.get("received")),
        ));
        if !s.get("apart_m").is_empty() {
            rows.push(info(
                "Apart",
                format!("{} m", s.get("apart_m")),
                "Between the two players.",
            ));
        }
        if !s.get("crowd").is_empty() {
            rows.push(info(
                "Crowd",
                s.get("crowd"),
                "Shared when the players are near.",
            ));
        }
        for check in s.all("check").into_iter().take(6) {
            let mut parts = check.splitn(3, '|');
            let (name, ok, detail) = (
                parts.next().unwrap_or(""),
                parts.next() == Some("1"),
                parts.next().unwrap_or(""),
            );
            rows.push(bad(
                info(name, if ok { "ok" } else { "wrong" }, detail),
                !ok,
            ));
        }
    }
    rows
}

/// The name choices: the saved one, the Windows user's, "player".
fn names(current: &str) -> Vec<String> {
    let mut out = vec![current.to_string()];
    for n in [
        std::env::var("USERNAME").unwrap_or_default(),
        "player".to_string(),
    ] {
        let n: String = n.chars().take(16).collect();
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// The settings rows (label, the key of `set KEY VALUE`).
const SETTING_KEYS: [(&str, &str); 9] = [
    ("Start with game", "start"),
    ("Name", "name"),
    ("Port", "port"),
    ("Host's crowd", "crowd"),
    ("Host's clock", "time"),
    ("Host's weather", "weather"),
    ("Other player shown", "ghost"),
    ("Status panel", "hud"),
    ("Notices", "toasts"),
];

/// A setting's row: set at once, or at the next start, and saved.
fn setting(label: &str, picks: &[&str], current: &str, about: &str, next_start: bool) -> PageRow {
    let mut r = choice(label, picks, current, about);
    if next_start {
        r.when = ("next start", Tone::Later);
        r.effect = (
            "Saved in co-op's settings.ini; takes effect at the next start.".into(),
            Tone::Later,
        );
    } else {
        r.when = ("now", Tone::Now);
        r.effect = (
            "Saved in co-op's settings.ini and used at once.".into(),
            Tone::Now,
        );
    }
    r
}

fn settings_rows(s: &Status) -> Vec<PageRow> {
    let ports: Vec<String> = (7790..=7799).map(|p| p.to_string()).collect();
    let ports: Vec<&str> = ports.iter().map(String::as_str).collect();
    let names = names(s.get("set.name"));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let on_off = ["on", "off"];
    vec![
        setting(
            "Start with game",
            &["off", "standby", "on"],
            s.get("set.start"),
            "standby: co-op is loaded and waits for Host or Join; on: it hosts or joins at once.",
            true,
        ),
        setting(
            "Name",
            &names,
            s.get("set.name"),
            "Shown over your head (at the next Host or Join).",
            false,
        ),
        setting(
            "Port",
            &ports,
            s.get("set.port"),
            "Hosted on, and joined when an address has none.",
            false,
        ),
        setting(
            "Host's crowd",
            &on_off,
            s.get("set.crowd"),
            "Guest: the host's people and traffic replace yours when near.",
            false,
        ),
        setting(
            "Host's clock",
            &on_off,
            s.get("set.time"),
            "Guest: the host's time of day.",
            false,
        ),
        setting(
            "Host's weather",
            &["state", "type", "off"],
            s.get("set.weather"),
            "Guest: state = both weathers and the blend; type = the weather alone.",
            false,
        ),
        setting(
            "Other player shown",
            &on_off,
            s.get("set.ghost"),
            "Their character in your world.",
            false,
        ),
        setting(
            "Status panel",
            &["full", "compact", "off"],
            s.get("set.hud"),
            "Co-op's panel in the top right corner.",
            false,
        ),
        setting(
            "Notices",
            &on_off,
            s.get("set.toasts"),
            "Joined, left, connection lost: under the status panel.",
            false,
        ),
        button(
            "Forget recent hosts",
            format!("{} kept", s.all("recent").len()),
            "Empties the Join list (this PC stays).",
        ),
    ]
}

fn debug_rows(s: &Status) -> Vec<PageRow> {
    vec![
        info(
            "Phase",
            s.phase(),
            format!(
                "Role {}, socket {}, LAN {}.",
                s.get("role"),
                s.get("local"),
                s.get("lan")
            ),
        ),
        info(
            "Packets",
            format!("{} / {}", s.get("sent"), s.get("received")),
            format!(
                "Sent / received; {} lost, {} late.",
                s.get("lost"),
                s.get("late")
            ),
        ),
        info(
            "Reliable",
            format!("{} waiting", s.get("waiting")),
            format!("{} sent again.", s.get("resent")),
        ),
        info("By type", "", s.get("by_type")),
        info(
            "Ticks",
            format!("{} /s", s.get("ticks")),
            format!("Copies and creations left: {}.", s.get("left")),
        ),
        bad(
            info(
                "Last error",
                if s.get("error").is_empty() {
                    "none"
                } else {
                    "see below"
                },
                s.get("error"),
            ),
            !s.get("error").is_empty(),
        ),
        info(
            "Debug port",
            "menu ...",
            "coop-peer cmd \"menu host|join ADDR|off|set ...\" runs these commands.",
        ),
    ]
}

/// The whole page for `s`.
fn view_of(s: &Status, confirming: bool, said: Option<&str>) -> PageView {
    let mut rows = vec![heading("Play")];
    rows.extend(play_rows(s, confirming));
    if s.loaded() {
        rows.push(heading("Connection"));
        rows.extend(connection_rows(s));
    }
    rows.push(heading("Settings"));
    rows.extend(settings_rows(s));
    rows.push(heading("Debug"));
    rows.extend(debug_rows(s));
    let note = said.map(|said| {
        let tone = if said.starts_with("error") { BAD } else { GOOD };
        (
            said.trim_start_matches("ok ")
                .trim_start_matches("error ")
                .to_string(),
            tone,
        )
    });
    let (about, _) = summary(s);
    PageView {
        about: format!("Co-op: {about}."),
        rows,
        note,
    }
}

// ---------------------------------------------------------------------------
// What a row does
// ---------------------------------------------------------------------------

/// What an act asks of the page's owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Send(String),
    JoinClipboard,
    CopyAddress,
}

/// The page's own state: a stop waiting for its second press, the last answer.
#[derive(Default)]
pub struct Page {
    confirm_until: Option<Instant>,
    said: Option<(String, Instant)>,
}

impl Page {
    fn confirming(&self, now: Instant) -> bool {
        self.confirm_until.is_some_and(|t| now < t)
    }

    pub fn view(&self, s: &Status, now: Instant) -> PageView {
        let said = self
            .said
            .as_ref()
            .filter(|(_, at)| now.saturating_duration_since(*at) < SAID_FOR)
            .map(|(t, _)| t.as_str());
        view_of(s, self.confirming(now), said)
    }

    /// Row `label` acted on with `s` the status: what to do, if anything.
    pub fn act(&mut self, s: &Status, label: &str, act: PageAct, now: Instant) -> Option<Do> {
        let d = match act {
            PageAct::Press => match label {
                "Host a game" => Do::Send("host".into()),
                l if STOP.contains(&l) => {
                    if s.phase() == "connected" && !self.confirming(now) {
                        self.confirm_until = Some(now + CONFIRM_FOR);
                        return None;
                    }
                    Do::Send("off".into())
                }
                "Join the last host again" => Do::Send("retry".into()),
                "Copy my address" => Do::CopyAddress,
                "Forget recent hosts" => Do::Send("forget".into()),
                _ => return None,
            },
            PageAct::Pick(pick) if label == "Join" => match pick.as_str() {
                FROM_CLIPBOARD => Do::JoinClipboard,
                host => Do::Send(format!("join {host}")),
            },
            PageAct::Pick(pick) => {
                let key = SETTING_KEYS.iter().find(|(l, _)| *l == label)?.1;
                Do::Send(format!("set {key} {pick}"))
            }
            PageAct::Typed(text) => match address_in(&text) {
                Some(addr) => Do::Send(format!("join {addr}")),
                None => {
                    self.said = Some(("error that is not an address".into(), now));
                    return None;
                }
            },
        };
        self.confirm_until = None;
        Some(d)
    }

    pub fn say(&mut self, answer: String, now: Instant) {
        self.said = Some((answer, now));
    }
}

// ---------------------------------------------------------------------------
// Notices
// ---------------------------------------------------------------------------

/// The notices panel: the newest few, newest last.
pub fn toast_panel(texts: &[String]) -> Panel {
    let start = texts.len().saturating_sub(TOASTS);
    let rows = texts[start..]
        .iter()
        .map(|t| Row {
            band: Band::Plain,
            spans: vec![span(1, cut(t, 38), Tone::Value)],
        })
        .collect();
    Panel { columns: 40, rows }
}

#[derive(Default)]
pub struct Toasts {
    /// The panel shown, its number, when it came in; and when it began to leave.
    shown: Option<Panel>,
    number: u64,
    came: Option<Instant>,
    leaving: Option<Instant>,
}

impl Toasts {
    /// The notices younger than their time, oldest first (`texts`), as a sliding panel for now.
    pub fn frame(&mut self, texts: &[String], last: u64, now: Instant) -> Option<Slid> {
        if texts.is_empty() {
            let left = self.shown.as_ref()?;
            let at = *self.leaving.get_or_insert(now);
            let t = progress(at, TOAST_OUT, now);
            if t >= 1.0 {
                *self = Self {
                    number: self.number,
                    ..Self::default()
                };
                return None;
            }
            let panel = (last != self.number).then(|| left.clone());
            return Some(Slid {
                number: self.number,
                panel,
                off: ease_out(t),
            });
        }
        let panel = toast_panel(texts);
        if self.shown.as_ref() != Some(&panel) || self.leaving.is_some() {
            if self.shown.is_none() || self.leaving.is_some() {
                self.came = Some(now);
            }
            self.leaving = None;
            self.number += 1;
            self.shown = Some(panel);
        }
        let off = 1.0 - ease_out(progress(self.came.unwrap_or(now), TOAST_IN, now));
        let panel = (last != self.number).then(|| self.shown.clone()).flatten();
        Some(Slid {
            number: self.number,
            panel,
            off,
        })
    }
}

// ---------------------------------------------------------------------------
// The program's side: the page given to the settings menu, the overlay's feed
// ---------------------------------------------------------------------------

static PAGE: Mutex<Option<Page>> = Mutex::new(None);
static TOASTS_SHOWN: Mutex<Option<Toasts>> = Mutex::new(None);

/// The answer of the last thing done, while it is new: `ok ...` or `error ...`.
pub(crate) fn said_now() -> Option<String> {
    let now = Instant::now();
    with(|p| {
        p.said
            .as_ref()
            .filter(|(_, at)| now.saturating_duration_since(*at) < SAID_FOR)
            .map(|(t, _)| t.clone())
    })
}

fn with<T>(f: impl FnOnce(&mut Page) -> T) -> T {
    let mut guard = PAGE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Page::default))
}

/// The page given to the settings menu.
pub const OTHER_PAGE: OtherPage = OtherPage { view, act };

fn status() -> Status {
    Status::parse(&crate::control::status_text())
}

fn view() -> PageView {
    // Read outside the page's lock.
    let s = status();
    let now = Instant::now();
    with(|p| p.view(&s, now))
}

fn act(label: &str, act: PageAct) {
    let s = status();
    let now = Instant::now();
    if let Some(d) = with(|p| p.act(&s, label, act, now)) {
        run(d, s.my_address());
    }
}

/// The menu's threads running (none may be when co-op's DLL is unloaded).
static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Waits (at most `within`) for the menu's threads to end; whether they did.
pub fn wait_threads(within: Duration) -> bool {
    let until = Instant::now() + within;
    while RUNNING.load(std::sync::atomic::Ordering::Acquire) > 0 {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Does what an act asked, on a thread of its own (a name looked up, the clipboard).
/// Does `d` on a thread of its own; its answer shows as the page's note ([`said_now`]).
pub(crate) fn run(d: Do, address: String) {
    RUNNING.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let _ = std::thread::Builder::new().name("coop-menu".into()).spawn(move || {
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                RUNNING.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
        }
        let _done = Done;
        let answer = match d {
            Do::Send(line) => match crate::control::command(&line) {
                Ok(said) => format!("ok {said}"),
                Err(why) => format!("error {why}"),
            },
            Do::JoinClipboard => match clipboard().as_deref().and_then(address_in) {
                Some(addr) => match crate::control::command(&format!("join {addr}")) {
                    Ok(said) => format!("ok {said}"),
                    Err(why) => format!("error {why}"),
                },
                None => "error no address in the clipboard (copy one like 192.168.1.20 or 203.0.113.5:7790)".into(),
            },
            Do::CopyAddress => {
                if set_clipboard(&address) {
                    format!("ok {address} copied")
                } else {
                    "error the clipboard could not be opened".into()
                }
            }
        };
        tracing::info!("coop: menu: {answer}");
        let now = Instant::now();
        with(|p| p.say(answer, now));
    });
}

#[cfg(windows)]
fn clipboard() -> Option<String> {
    super::clip::get()
}

#[cfg(not(windows))]
fn clipboard() -> Option<String> {
    None
}

#[cfg(windows)]
fn set_clipboard(text: &str) -> bool {
    super::clip::set(text)
}

#[cfg(not(windows))]
fn set_clipboard(_: &str) -> bool {
    false
}

/// The overlay's feed for the notices.
pub fn toast_frame(last: u64) -> Option<Slid> {
    let now = Instant::now();
    let texts: Vec<String> = crate::control::notices_aged()
        .into_iter()
        .map(|(_, t)| t)
        .collect();
    let mut guard = TOASTS_SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(Toasts::default)
        .frame(&texts, last, now)
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

fn cut(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STANDBY: &str = "loaded=1\nphase=standby\nrole=host\nlocal=\nlan=192.168.1.5\nset.port=7790\nset.peer=\nset.name=Ann\nset.start=standby\nset.crowd=on\nset.time=on\nset.weather=state\nset.ghost=on\nset.hud=full\nset.toasts=on\nrecent=10.0.0.2\n";
    const CONNECTED: &str = "loaded=1\nphase=connected\nrole=guest\nhost=10.0.0.2:7790\npeer=Kite\nrtt_ms=23\nloss=1.0\nfor_s=12\napart_m=12\ncrowd=shared 38\nkbps_in=40.0\nkbps_out=52.5\ncheck=clock|1|2 s apart\ncheck=weather|0|differs\nset.port=7790\nset.peer=10.0.0.2\nset.weather=state\nrecent=10.0.0.2\nrecent=127.0.0.1\n";

    fn labels(v: &PageView) -> Vec<&str> {
        v.rows.iter().map(|r| r.label.as_str()).collect()
    }

    fn find<'a>(v: &'a PageView, label: &str) -> &'a PageRow {
        v.rows
            .iter()
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("no row {label}"))
    }

    #[test]
    fn the_page_has_its_four_parts() {
        let t = Instant::now();
        let v = Page::default().view(&Status::parse(STANDBY), t);
        let headings: Vec<&str> = v
            .rows
            .iter()
            .filter(|r| r.kind == PageKind::Heading)
            .map(|r| r.label.as_str())
            .collect();
        assert_eq!(headings, ["Play", "Connection", "Settings", "Debug"]);
        assert_eq!(
            &labels(&v)[..5],
            [
                "Play",
                "Host a game",
                "Join",
                "Type an address",
                "Copy my address"
            ]
        );
        assert_eq!(
            find(&v, "Copy my address").kind,
            PageKind::Button("192.168.1.5:7790".into())
        );
        assert!(v.about.contains("not playing together"), "{}", v.about);
        // Not loaded: no connection part, the settings still there to turn it on.
        let off = Page::default().view(&Status::parse("loaded=0\nphase=off\nset.start=off\n"), t);
        assert_eq!(off.rows[1].label, "Co-op is off in this run");
        assert!(!labels(&off).contains(&"Connection") && labels(&off).contains(&"Start with game"));
    }

    #[test]
    fn a_setting_sends_its_set_command_with_the_pick() {
        let t = Instant::now();
        let s = Status::parse(STANDBY);
        let mut p = Page::default();
        let v = p.view(&s, t);
        assert_eq!(
            find(&v, "Host's weather").kind,
            PageKind::Choice {
                picks: vec!["state".into(), "type".into(), "off".into()],
                at: 0
            }
        );
        assert_eq!(find(&v, "Start with game").when.0, "next start");
        assert_eq!(
            p.act(&s, "Host's weather", PageAct::Pick("off".into()), t),
            Some(Do::Send("set weather off".into()))
        );
        assert_eq!(
            p.act(&s, "Forget recent hosts", PageAct::Press, t),
            Some(Do::Send("forget".into()))
        );
        assert_eq!(
            p.act(&s, "Host a game", PageAct::Press, t),
            Some(Do::Send("host".into()))
        );
    }

    #[test]
    fn stop_asks_twice_only_when_someone_is_there() {
        let t = Instant::now();
        let s = Status::parse(CONNECTED);
        let mut p = Page::default();
        assert_eq!(p.act(&s, "Disconnect", PageAct::Press, t), None);
        assert!(labels(&p.view(&s, t)).contains(&"Press again to stop"));
        assert_eq!(
            p.act(&s, "Press again to stop", PageAct::Press, t),
            Some(Do::Send("off".into()))
        );
        // Alone: at once.
        let hosting = Status::parse("loaded=1\nphase=hosting\nrole=host\n");
        assert_eq!(
            Page::default().act(&hosting, "Stop hosting", PageAct::Press, t),
            Some(Do::Send("off".into()))
        );
        // The confirmation runs out.
        let mut p = Page::default();
        p.act(&s, "Disconnect", PageAct::Press, t);
        assert!(labels(&p.view(&s, t + CONFIRM_FOR)).contains(&"Disconnect"));
    }

    #[test]
    fn join_from_the_list_the_clipboard_or_typed() {
        let t = Instant::now();
        let s = Status::parse(CONNECTED);
        let mut p = Page::default();
        let v = p.view(&s, t);
        let PageKind::Choice { picks, at } = &find(&v, "Join").kind else {
            panic!("Join is a choice")
        };
        assert_eq!(
            (picks.as_slice(), *at),
            (
                ["10.0.0.2", "127.0.0.1", FROM_CLIPBOARD]
                    .map(String::from)
                    .as_slice(),
                0
            )
        );
        assert_eq!(
            p.act(&s, "Join", PageAct::Pick("127.0.0.1".into()), t),
            Some(Do::Send("join 127.0.0.1".into()))
        );
        assert_eq!(
            p.act(&s, "Join", PageAct::Pick(FROM_CLIPBOARD.into()), t),
            Some(Do::JoinClipboard)
        );
        assert_eq!(
            p.act(
                &s,
                "Type an address",
                PageAct::Typed("10.0.0.9:7791".into()),
                t
            ),
            Some(Do::Send("join 10.0.0.9:7791".into()))
        );
        assert_eq!(
            p.act(&s, "Type an address", PageAct::Typed("no way".into()), t),
            None
        );
        assert_eq!(
            p.view(&s, t).note,
            Some(("that is not an address".into(), BAD))
        );
        assert_eq!(p.view(&s, t + SAID_FOR).note, None);
        assert_eq!(
            find(&v, "Join the last host again").kind,
            PageKind::Button("10.0.0.2".into())
        );
    }

    #[test]
    fn the_connection_part_shows_what_goes_wrong_in_red() {
        let v = Page::default().view(&Status::parse(CONNECTED), Instant::now());
        assert_eq!(find(&v, "State").tone, GOOD);
        assert_eq!(find(&v, "weather").tone, BAD);
        assert_eq!(find(&v, "clock").tone, Tone::Value);
        assert_eq!(find(&v, "Ping").kind, PageKind::Info("23 ms".into()));
        assert!(v.about.contains("playing with Kite, 23 ms"), "{}", v.about);
    }

    #[test]
    fn rows_fit_the_settings_menu() {
        // The menu's value column is 26 wide, its label column 32.
        for status in [STANDBY, CONNECTED] {
            for r in Page::default()
                .view(&Status::parse(status), Instant::now())
                .rows
            {
                assert!(r.label.len() < 32, "{}", r.label);
                if let PageKind::Choice { picks, .. } = &r.kind {
                    for pick in picks {
                        assert!(pick.len() + 4 < 26, "{pick}");
                    }
                }
            }
        }
    }

    #[test]
    fn notices_slide_in_stay_and_slide_out() {
        let t = Instant::now();
        let mut toasts = Toasts::default();
        assert!(toasts.frame(&[], 0, t).is_none());
        let one = vec!["Kite joined".to_string()];
        let first = toasts.frame(&one, 0, t).unwrap();
        assert_eq!((first.off, first.panel.is_some()), (1.0, true));
        let later = toasts.frame(&one, first.number, t + TOAST_IN).unwrap();
        assert_eq!((later.off, later.panel.is_none()), (0.0, true));
        // A second notice: drawn again, not slid again.
        let two = vec![
            "Kite joined".to_string(),
            "hosting on port 7790".to_string(),
        ];
        let more = toasts.frame(&two, later.number, t + TOAST_IN * 2).unwrap();
        assert_eq!((more.off, more.panel.map(|p| p.rows.len())), (0.0, Some(2)));
        // None left: slides out, then gone.
        let out = toasts.frame(&[], more.number, t + TOAST_IN * 3).unwrap();
        assert_eq!(out.off, 0.0);
        assert!(
            toasts
                .frame(&[], more.number, t + TOAST_IN * 3 + TOAST_OUT / 2)
                .unwrap()
                .off
                > 0.5
        );
        assert!(
            toasts
                .frame(&[], more.number, t + TOAST_IN * 3 + TOAST_OUT)
                .is_none()
        );
    }

    #[test]
    fn only_addresses_are_taken() {
        assert_eq!(
            address_in(" 192.168.1.20:7790 \nmore"),
            Some("192.168.1.20:7790".into())
        );
        assert_eq!(
            address_in("[2001:db8::1]:7790"),
            Some("[2001:db8::1]:7790".into())
        );
        assert_eq!(address_in("rm -rf /"), None);
    }
}
