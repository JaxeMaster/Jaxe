//! Co-op's own menu, in a window of co-op's over the game's: what co-op is doing in
//! large letters with the ping as it goes, and four tabs: Session (host, join, leave,
//! the address to give, the name), Player (the other player, and going to them), Sync
//! (what the guest takes of the host's world) and Screen (co-op's panels). A hotkey
//! opens it; while open it has the keyboard. Its commands are the debug port's and the
//! settings menu's ([`crate::control::command`]), run off this thread.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use jaxe_abi::panel::{Band, Panel, Row, Span, Tone};

use crate::control;
use crate::screen::menu::{Do, Status, address_in, run, said_now};

const COLUMNS: u16 = 60;
/// Item rows shown at once.
const VISIBLE: usize = 9;
const LABEL_AT: u16 = 2;
const VALUE_AT: u16 = 30;
/// How often what the menu shows is asked again.
const VIEW_EVERY: Duration = Duration::from_millis(250);
/// Pings kept for the graph (one each [`VIEW_EVERY`]: 15 s), and its top.
const PINGS: usize = 60;
const PING_TOP_MS: u32 = 200;
const TYPED_MAX: usize = 48;
/// How long a second Enter on Leave is waited for while connected.
const CONFIRM_FOR: Duration = Duration::from_secs(3);
const BAD: Tone = Tone::Rgb([236, 112, 99]);

/// A key the menu acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
    Backspace,
    Char(char),
}

/// Where the tabs start in the panel's title row.
const TABS_FROM: u16 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Session,
    Player,
    Sync,
    Screen,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Session, "Session"),
    (Tab::Player, "Player"),
    (Tab::Sync, "Sync"),
    (Tab::Screen, "Screen"),
];

/// What Enter on an item does.
#[derive(Debug, Clone, PartialEq)]
enum Act {
    /// A command line.
    Send(String),
    /// The next of a setting's picks (`set KEY PICK`).
    Cycle {
        key: &'static str,
        picks: &'static [&'static str],
        at: usize,
    },
    /// Typing starts; Enter sends the line made of it.
    Type(Typed),
    Leave,
    Clipboard,
    CopyAddress(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Typed {
    Join,
    Name,
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    label: String,
    value: String,
    tone: Tone,
    about: &'static str,
    act: Option<Act>,
}

fn info(label: impl Into<String>, value: impl Into<String>, tone: Tone) -> Item {
    Item {
        label: label.into(),
        value: value.into(),
        tone,
        about: "",
        act: None,
    }
}

fn item(label: impl Into<String>, value: impl Into<String>, about: &'static str, act: Act) -> Item {
    Item {
        label: label.into(),
        value: value.into(),
        tone: Tone::Value,
        about,
        act: Some(act),
    }
}

fn cycle(
    label: &str,
    key: &'static str,
    picks: &'static [&'static str],
    now: &str,
    about: &'static str,
) -> Item {
    let at = picks.iter().position(|p| *p == now).unwrap_or(0);
    item(label, picks[at], about, Act::Cycle { key, picks, at })
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// What the menu is made from: co-op's status and its settings, asked off the menu.
pub(crate) struct Source {
    pub status: fn() -> Status,
    pub settings: fn() -> control::Settings,
    pub said: fn() -> Option<String>,
    pub act: fn(Do, String),
}

pub(crate) const COOP: Source = Source {
    status: || Status::parse(&control::status_text()),
    settings: control::settings,
    said: said_now,
    act: run,
};

pub(crate) struct Menu {
    source: Source,
    status: Status,
    settings: Option<control::Settings>,
    viewed: Option<Instant>,
    pings: VecDeque<u32>,
    tab: usize,
    at: [usize; 4],
    typing: Option<(Typed, String)>,
    confirm_until: Option<Instant>,
    /// What the last Enter said here, before the command's own answer comes.
    note: Option<(String, Tone)>,
}

impl Menu {
    pub(crate) fn new(source: Source) -> Menu {
        Menu {
            source,
            status: Status::parse(""),
            settings: None,
            viewed: None,
            pings: VecDeque::new(),
            tab: 0,
            at: [0; 4],
            typing: None,
            confirm_until: None,
            note: None,
        }
    }

    /// Asks co-op again when it is time (or `force`); whether it was.
    pub(crate) fn refresh(&mut self, now: Instant, force: bool) -> bool {
        if !force
            && self
                .viewed
                .is_some_and(|at| now.saturating_duration_since(at) < VIEW_EVERY)
        {
            return false;
        }
        self.viewed = Some(now);
        self.status = (self.source.status)();
        self.settings = Some((self.source.settings)());
        if let Ok(ms) = self.status.get("rtt_ms").parse::<u32>() {
            self.pings.push_back(ms);
            if self.pings.len() > PINGS {
                self.pings.pop_front();
            }
        } else if !self.connected() {
            self.pings.clear();
        }
        if self.confirm_until.is_some_and(|t| now >= t) {
            self.confirm_until = None;
        }
        let n = self.items().len();
        let at = &mut self.at[self.tab];
        *at = (*at).min(n.saturating_sub(1));
        true
    }

    fn phase(&self) -> &str {
        self.status.get("phase")
    }

    fn running(&self) -> bool {
        matches!(
            self.phase(),
            "hosting" | "connecting" | "connected" | "reconnecting"
        )
    }

    fn connected(&self) -> bool {
        self.phase() == "connected"
    }

    /// The address to give the other player: this PC's LAN address and the port.
    fn my_address(&self) -> String {
        let port = self
            .status
            .get("local")
            .rsplit(':')
            .next()
            .unwrap_or("")
            .to_owned();
        let port = if port.is_empty() {
            self.status.get("set.port").to_owned()
        } else {
            port
        };
        match self.status.get("lan") {
            "" => format!(":{port}"),
            ip => format!("{ip}:{port}"),
        }
    }

    fn items(&self) -> Vec<Item> {
        let s = &self.status;
        let set = self.settings.clone().unwrap_or_default();
        match TABS[self.tab].0 {
            Tab::Session => {
                let mut v = Vec::new();
                if self.running() {
                    let leave = if self.confirm_until.is_some() {
                        "Enter again"
                    } else if s.get("role") == "guest" {
                        "disconnect"
                    } else {
                        "stop"
                    };
                    v.push(item(
                        "Leave",
                        leave,
                        "Ends co-op: what it made goes, the crowd comes back.",
                        Act::Leave,
                    ));
                    v.push(info("Role", s.get("role"), Tone::Text));
                    if s.get("role") == "host" {
                        let addr = self.my_address();
                        v.push(item(
                            "My address",
                            addr.clone(),
                            "Give this to the other player. Enter copies it.",
                            Act::CopyAddress(addr),
                        ));
                    } else {
                        v.push(info("Host", s.get("host"), Tone::Text));
                    }
                } else {
                    v.push(item(
                        "Host a game",
                        format!(":{}", set.port),
                        "Waits for the other player on this port.",
                        Act::Send("host".into()),
                    ));
                    v.push(item(
                        "Join an address",
                        "type it",
                        "Enter, then the host's address (and port), then Enter.",
                        Act::Type(Typed::Join),
                    ));
                    v.push(item(
                        "Join from the clipboard",
                        "Enter",
                        "Joins the address copied last.",
                        Act::Clipboard,
                    ));
                    for addr in set.recent.iter().take(4) {
                        v.push(item(
                            format!("Join {addr}"),
                            "Enter",
                            "A host joined before.",
                            Act::Send(format!("join {addr}")),
                        ));
                    }
                }
                v.push(item(
                    "Your name",
                    set.name.clone(),
                    "The name over your head on the other screen.",
                    Act::Type(Typed::Name),
                ));
                v
            }
            Tab::Player => {
                let peer = s.get("peer");
                if !self.connected() || peer.is_empty() {
                    return vec![info("Nobody here yet", "", Tone::Dim)];
                }
                let apart = s.get("apart_m");
                let mut v = vec![
                    info("Name", peer, Tone::Heading),
                    info(
                        "Distance",
                        if apart.is_empty() {
                            "-".to_owned()
                        } else {
                            format!("{apart} m")
                        },
                        Tone::Value,
                    ),
                    info(
                        "Ping",
                        ping_text(s.get("rtt_ms")),
                        ping_tone(s.get("rtt_ms")),
                    ),
                    info("Lost", format!("{} %", s.get("loss")), Tone::Value),
                    info(
                        "Data in / out",
                        format!("{} / {} kB/s", kb(s.get("kbps_in")), kb(s.get("kbps_out"))),
                        Tone::Value,
                    ),
                    info("Crowd", s.get("crowd"), Tone::Value),
                ];
                v.push(item(
                    "Teleport to them",
                    "Enter",
                    "Puts you two metres beside them.",
                    Act::Send("meet".into()),
                ));
                v
            }
            Tab::Sync => vec![
                cycle(
                    "Their crowd",
                    "crowd",
                    &["on", "off"],
                    on_off(set.crowd),
                    "Guest: the host's people and cars near you, in place of yours.",
                ),
                cycle(
                    "Their clock",
                    "time",
                    &["on", "off"],
                    on_off(set.time),
                    "Guest: the host's time of day.",
                ),
                cycle(
                    "Their weather",
                    "weather",
                    &["state", "type", "off"],
                    control::weather_word(set.weather),
                    "Guest: the host's weather (state: as it changes; type: the kind only).",
                ),
                cycle(
                    "Their character",
                    "ghost",
                    &["on", "off"],
                    on_off(set.ghost),
                    "The other player's character in your world.",
                ),
                cycle(
                    "How they move",
                    "puppet",
                    &["task", "warp"],
                    control::puppet_word(set.puppet),
                    "task: walks and drives to where they are; warp: put there.",
                ),
            ],
            Tab::Screen => vec![
                cycle(
                    "Status panel",
                    "hud",
                    &["full", "compact", "off"],
                    control::hud_word(set.hud),
                    "The panel in the top right corner.",
                ),
                cycle(
                    "Notices",
                    "toasts",
                    &["on", "off"],
                    on_off(set.toasts),
                    "Joined, left, lost: sliding in under the status.",
                ),
                cycle(
                    "Panels drawn in",
                    "overlay",
                    &["auto", "window", "host"],
                    control::overlay_word(set.overlay),
                    "auto: the program's overlay where it has one, else co-op's own windows; window; host.",
                ),
                info("Menu key", super::MENU_KEY_NAME, Tone::Value),
            ],
        }
    }

    /// The menu acted on by `key`: false when it is to close.
    pub(crate) fn key(&mut self, key: Key) -> bool {
        if let Some((what, text)) = self.typing.as_mut() {
            match key {
                Key::Char(c)
                    if text.chars().count() < TYPED_MAX && (c.is_ascii_graphic() || c == ' ') =>
                {
                    text.push(c)
                }
                Key::Backspace => {
                    text.pop();
                }
                Key::Enter => {
                    let (what, text) = (*what, std::mem::take(text));
                    self.typing = None;
                    self.typed(what, text.trim());
                }
                Key::Back => self.typing = None,
                _ => {}
            }
            return true;
        }
        let n = self.items().len();
        match key {
            Key::Up | Key::Down if n > 0 => {
                let at = &mut self.at[self.tab];
                *at = if key == Key::Down {
                    (*at + 1) % n
                } else {
                    (*at + n - 1) % n
                };
                self.confirm_until = None;
            }
            Key::Left | Key::Right => {
                let k = TABS.len();
                self.tab = if key == Key::Right {
                    (self.tab + 1) % k
                } else {
                    (self.tab + k - 1) % k
                };
                self.confirm_until = None;
                self.note = None;
                let n = self.items().len();
                self.at[self.tab] = self.at[self.tab].min(n.saturating_sub(1));
            }
            Key::Enter => self.enter(),
            Key::Back => return false,
            _ => {}
        }
        true
    }

    fn enter(&mut self) {
        let Some(act) = self
            .items()
            .get(self.at[self.tab])
            .and_then(|i| i.act.clone())
        else {
            return;
        };
        let addr = self.my_address();
        match act {
            Act::Send(line) => self.send(line),
            Act::Cycle { key, picks, at } => {
                let next = picks[(at + 1) % picks.len()];
                // Away from co-op's own windows closes this menu: asked twice.
                let away = key == "overlay"
                    && control::overlay(next)
                        .is_some_and(|o| o.resolved() == control::Overlay::Host);
                if away && self.confirm_until.is_none() {
                    self.confirm_until = Some(Instant::now() + CONFIRM_FOR);
                    self.note = Some((
                        "Press Enter again for jaxe's overlay (closes this menu).".into(),
                        Tone::Later,
                    ));
                    return;
                }
                self.confirm_until = None;
                self.send(format!("set {key} {next}"));
            }
            Act::Type(what) => self.typing = Some((what, String::new())),
            Act::Leave => {
                if self.connected() && self.confirm_until.is_none() {
                    self.confirm_until = Some(Instant::now() + CONFIRM_FOR);
                    self.note = Some((
                        "Press Enter again to leave (any other key: no).".into(),
                        Tone::Later,
                    ));
                    return;
                }
                self.confirm_until = None;
                self.send("off".into());
            }
            Act::Clipboard => (self.source.act)(Do::JoinClipboard, addr),
            Act::CopyAddress(a) => (self.source.act)(Do::CopyAddress, a),
        }
        self.refresh(Instant::now(), true);
    }

    fn typed(&mut self, what: Typed, text: &str) {
        match what {
            Typed::Join => match address_in(text) {
                Some(addr) => self.send(format!("join {addr}")),
                None => {
                    self.note = Some((
                        format!(
                            "{text:?} is not an address (like 192.168.1.20 or 203.0.113.5:7790)"
                        ),
                        BAD,
                    ))
                }
            },
            Typed::Name if !text.is_empty() => self.send(format!("set name {text}")),
            Typed::Name => {}
        }
        self.refresh(Instant::now(), true);
    }

    fn send(&mut self, line: String) {
        self.note = None;
        (self.source.act)(Do::Send(line), self.my_address());
    }

    /// The menu as a panel.
    pub(crate) fn panel(&self) -> Panel {
        let s = &self.status;
        let mut rows = Vec::new();
        let mut title = vec![span(1, "CO-OP", Tone::Heading)];
        let mut column = TABS_FROM;
        for (i, (_, name)) in TABS.iter().enumerate() {
            let (text, tone) = if i == self.tab {
                (format!("[{name}]"), Tone::Value)
            } else {
                (format!(" {name} "), Tone::Dim)
            };
            let width = text.len() as u16 + 1;
            title.push(span(column, text, tone));
            column += width;
        }
        rows.push(row(Band::Title, title));
        // The state in large letters, and who with.
        let (word, tone) = match self.phase() {
            "connected" => ("CONNECTED", Tone::Now),
            "hosting" => ("HOSTING", Tone::Value),
            "connecting" => ("JOINING", Tone::Later),
            "reconnecting" => ("LOST", BAD),
            "stopping" => ("LEAVING", Tone::Dim),
            "standby" => ("READY", Tone::Text),
            _ => ("OFF", Tone::Dim),
        };
        let mut head = vec![span(1, word, tone)];
        let peer = s.get("peer");
        let with = match self.phase() {
            "connected" if !peer.is_empty() => format!("{peer}   {}", ping_text(s.get("rtt_ms"))),
            "hosting" => format!("on {}", self.my_address()),
            "connecting" | "reconnecting" => s.get("host").to_owned(),
            _ => String::new(),
        };
        if !with.is_empty() {
            head.push(span(1 + 2 * word.len() as u16 + 2, with, Tone::Text));
        }
        rows.push(row(Band::Head, head));
        if self.pings.is_empty() {
            rows.push(row(Band::Plain, Vec::new()));
        } else {
            let bars = self
                .pings
                .iter()
                .map(|&ms| {
                    (
                        (ms.min(PING_TOP_MS) * 255 / PING_TOP_MS).max(8) as u8,
                        ping_tone(&ms.to_string()),
                    )
                })
                .collect();
            rows.push(row(Band::Bars(bars), Vec::new()));
        }
        rows.push(row(Band::Rule, Vec::new()));
        let items = self.items();
        let at = self.at[self.tab].min(items.len().saturating_sub(1));
        let top = at.saturating_sub(VISIBLE - 1);
        for slot in 0..VISIBLE {
            let Some(it) = items.get(top + slot) else {
                rows.push(row(Band::Plain, Vec::new()));
                continue;
            };
            let selected = top + slot == at && it.act.is_some();
            let value = match &self.typing {
                Some((_, text)) if selected => format!("{text}_"),
                _ => it.value.clone(),
            };
            let label_tone = if selected {
                Tone::Heading
            } else if it.act.is_some() {
                Tone::Text
            } else {
                Tone::Dim
            };
            let spans = vec![
                span(LABEL_AT, it.label.as_str(), label_tone),
                span(VALUE_AT, value, it.tone),
            ];
            rows.push(row(
                if selected {
                    Band::Selected
                } else {
                    Band::Plain
                },
                spans,
            ));
        }
        rows.push(row(Band::Rule, Vec::new()));
        let about = items.get(at).map_or("", |i| i.about);
        let mut lines = wrap(about, (COLUMNS - 2) as usize);
        lines.resize(2, String::new());
        for text in lines.into_iter().take(2) {
            rows.push(row(Band::Plain, vec![span(1, text, Tone::Dim)]));
        }
        let note = self.note.clone().or_else(|| {
            (self.source.said)().map(|said| match said.split_once(' ') {
                Some(("ok", rest)) => (rest.to_owned(), Tone::Now),
                Some(("error", rest)) => (rest.to_owned(), BAD),
                _ => (said, Tone::Text),
            })
        });
        let (note, note_tone) = note.unwrap_or_else(|| (s.get("error").to_owned(), BAD));
        rows.push(row(Band::Plain, vec![span(1, note, note_tone)]));
        let hints = if self.typing.is_some() {
            "Type it   Enter done   Esc cancel".to_owned()
        } else {
            format!(
                "Enter: do   Arrows: move, Left/Right: tab   Esc/{}: close",
                super::MENU_KEY_NAME
            )
        };
        rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
        Panel {
            columns: COLUMNS,
            rows,
        }
    }
}

fn ping_text(ms: &str) -> String {
    if ms.is_empty() {
        "-".to_owned()
    } else {
        format!("{ms} ms")
    }
}

fn ping_tone(ms: &str) -> Tone {
    match ms.parse::<u32>() {
        Ok(ms) if ms < 60 => Tone::Now,
        Ok(ms) if ms < 150 => Tone::Later,
        Ok(_) => BAD,
        Err(_) => Tone::Dim,
    }
}

/// Kilobits a second as kilobytes.
fn kb(kbps: &str) -> String {
    kbps.parse::<f32>()
        .map_or_else(|_| "-".to_owned(), |k| format!("{:.1}", k / 8.0))
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

/// `text` in lines of at most `width` characters, broken at spaces.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SENT: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn connected() -> Status {
        Status::parse(
            "loaded=1\nphase=connected\nrole=host\nlocal=0.0.0.0:7790\nlan=192.168.1.5\npeer=Kite\nrtt_ms=23\napart_m=12\nloss=0.0\nkbps_in=80\nkbps_out=96\ncrowd=shared 12\nset.port=7790\n",
        )
    }

    fn sent(d: Do, _: String) {
        if let Do::Send(line) = d {
            SENT.lock().unwrap().push(line);
        }
    }

    fn menu() -> Menu {
        menu_to(sent)
    }

    fn menu_to(act: fn(Do, String)) -> Menu {
        let mut m = Menu::new(Source {
            status: connected,
            settings: control::Settings::default,
            said: || None,
            act,
        });
        m.refresh(Instant::now(), true);
        m
    }

    #[test]
    fn the_menu_drives_co_op() {
        SENT.lock().unwrap().clear();
        let mut m = menu();
        // Session: Leave asks again while connected.
        m.key(Key::Enter);
        assert!(SENT.lock().unwrap().is_empty(), "the first Enter only asks");
        m.key(Key::Enter);
        // Player: Teleport is its last row.
        m.key(Key::Right);
        m.key(Key::Up);
        m.key(Key::Enter);
        // Sync: crowd on -> off.
        m.key(Key::Right);
        m.key(Key::Enter);
        // Session: the name typed.
        m.key(Key::Left);
        m.key(Key::Left);
        m.key(Key::Up);
        m.key(Key::Enter);
        for c in "Ann".chars() {
            m.key(Key::Char(c));
        }
        m.key(Key::Enter);
        assert_eq!(
            *SENT.lock().unwrap(),
            ["off", "meet", "set crowd off", "set name Ann"]
        );
        assert!(!m.key(Key::Back), "Esc closes");
    }

    #[test]
    fn the_header_says_the_state_and_the_ping_is_graphed() {
        let m = menu();
        let panel = m.panel();
        assert_eq!(panel.columns, COLUMNS);
        let head = panel.rows.iter().find(|r| r.band == Band::Head).unwrap();
        assert_eq!(head.spans[0].text, "CONNECTED");
        assert!(head.spans[1].text.contains("Kite") && head.spans[1].text.contains("23 ms"));
        assert!(
            panel
                .rows
                .iter()
                .any(|r| matches!(&r.band, Band::Bars(b) if b.len() == 1))
        );
    }
}
