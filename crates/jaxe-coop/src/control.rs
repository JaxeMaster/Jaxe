//! Co-op's control: what any menu calls to see co-op and to drive it.
//!
//! - **Commands** ([`command`]): one line of text, from whichever thread a menu runs on.
//!   Settings that only the menu and the overlay use (HUD, notices, start, port, name,
//!   recent hosts) change at once; what the game must do (host, join, off, the toggles) is
//!   queued for the game's own thread, which takes it at the top of its next tick
//!   ([`take`]). No native is ever called from a menu's thread.
//! - **State** ([`status_text`]): `key=value` lines, the same for every reader (the
//!   jaxe-menu page goes through jaxe.exe's exports). The game's thread says what it is
//!   doing about twice a second ([`publish`]); the checks, the distance and the crowd come
//!   from [`crate::ui`]'s status.
//! - **Notices** ([`notices`]): "Kite joined", "connection lost", a few seconds each, made
//!   from the changes between two publishes.
//! - **Settings** ([`Settings`]): `settings.ini` in co-op's folder, ours alone (never the
//!   package's `options.ini`), written on every change. At start an environment variable
//!   wins over the file (the test scripts set them), the file over the defaults.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::config::{DEFAULT_PORT, Puppet, Weather};
use crate::session::Role;

/// Hosts remembered for the join list.
pub const RECENT_KEEP: usize = 6;
/// How long a notice stays on screen.
pub const NOTICE_FOR: Duration = Duration::from_secs(5);
/// The file's name, in co-op's folder.
pub const FILE: &str = "settings.ini";

/// What a run does with co-op at start when `JAXE_COOP` is not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Nothing of co-op is loaded (as before the menu): it cannot be turned on in this run.
    Off,
    /// Loaded and waiting: no socket until Host or Join.
    Standby,
    /// Hosts, or joins the saved address, at once.
    On,
}

/// How much of co-op the overlay shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hud {
    Off,
    /// One line: state, the other player, ping.
    Compact,
    /// The panel with every check.
    Full,
}

/// Where co-op's panels are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    /// The program's overlay places where it has them ([`crate::host::has_places`]),
    /// else co-op's own windows.
    Auto,
    /// jaxe's overlay places (in the game's own picture), where the program has them.
    Host,
    /// Co-op's own windows over the game's ([`crate::screen::window`]): any jaxe fork.
    Window,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub start: Start,
    pub role: Role,
    /// The host joined last (as typed: an address or a name, with or without a port).
    pub peer: Option<String>,
    /// The port hosted on, and joined when an address has none.
    pub port: u16,
    pub name: String,
    /// Guest: the host's crowd replaces this game's own when near.
    pub crowd: bool,
    /// Guest: the host's clock.
    pub time: bool,
    /// Guest: the host's weather.
    pub weather: Weather,
    pub puppet: Puppet,
    /// The other player's character in this world.
    pub ghost: bool,
    pub hud: Hud,
    /// Notices on screen (joined, left, lost).
    pub toasts: bool,
    pub overlay: Overlay,
    /// Hosts joined, newest first.
    pub recent: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            start: Start::Off,
            role: Role::Host,
            peer: None,
            port: DEFAULT_PORT,
            name: "player".into(),
            crowd: true,
            time: true,
            weather: Weather::State,
            puppet: Puppet::Task,
            ghost: true,
            hud: Hud::Full,
            toasts: true,
            overlay: Overlay::Auto,
            recent: Vec::new(),
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn switch(word: &str) -> Option<bool> {
    match word.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

pub fn weather_word(w: Weather) -> &'static str {
    match w {
        Weather::Off => "off",
        Weather::Type => "type",
        Weather::State => "state",
    }
}

fn weather(word: &str) -> Option<Weather> {
    match word.trim().to_ascii_lowercase().as_str() {
        "off" => Some(Weather::Off),
        "type" => Some(Weather::Type),
        "state" | "on" => Some(Weather::State),
        _ => None,
    }
}

pub fn puppet_word(p: Puppet) -> &'static str {
    match p {
        Puppet::Task => "task",
        Puppet::Warp => "warp",
    }
}

fn puppet(word: &str) -> Option<Puppet> {
    match word.trim().to_ascii_lowercase().as_str() {
        "task" => Some(Puppet::Task),
        "warp" => Some(Puppet::Warp),
        _ => None,
    }
}

pub fn hud_word(h: Hud) -> &'static str {
    match h {
        Hud::Off => "off",
        Hud::Compact => "compact",
        Hud::Full => "full",
    }
}

fn hud(word: &str) -> Option<Hud> {
    match word.trim().to_ascii_lowercase().as_str() {
        "off" | "0" => Some(Hud::Off),
        "compact" | "1" => Some(Hud::Compact),
        "full" | "2" => Some(Hud::Full),
        _ => None,
    }
}

pub fn overlay_word(o: Overlay) -> &'static str {
    match o {
        Overlay::Auto => "auto",
        Overlay::Host => "host",
        Overlay::Window => "window",
    }
}

impl Overlay {
    /// Where the panels go now: `Auto` made `Host` or `Window`.
    pub fn resolved(self) -> Overlay {
        match self {
            Overlay::Auto if crate::host::has_places() => Overlay::Host,
            Overlay::Auto => Overlay::Window,
            o => o,
        }
    }
}

pub(crate) fn overlay(word: &str) -> Option<Overlay> {
    match word.trim().to_ascii_lowercase().as_str() {
        "auto" => Some(Overlay::Auto),
        "host" | "jaxe" => Some(Overlay::Host),
        "window" | "own" => Some(Overlay::Window),
        _ => None,
    }
}

pub fn start_word(s: Start) -> &'static str {
    match s {
        Start::Off => "off",
        Start::Standby => "standby",
        Start::On => "on",
    }
}

fn start(word: &str) -> Option<Start> {
    match word.trim().to_ascii_lowercase().as_str() {
        "off" | "0" => Some(Start::Off),
        "standby" => Some(Start::Standby),
        "on" | "1" => Some(Start::On),
        _ => None,
    }
}

fn role_word(r: Role) -> &'static str {
    match r {
        Role::Host => "host",
        Role::Guest => "guest",
    }
}

/// A name as co-op sends it: at most 16 bytes, cut on a character's edge, no control characters.
fn clean_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > 16 {
            break;
        }
        out.push(c);
    }
    out
}

impl Settings {
    /// The file's `key=value` lines; what is missing or cannot be read keeps its default.
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "start" => s.start = start(value).unwrap_or(s.start),
                "role" => {
                    s.role = match value {
                        "guest" => Role::Guest,
                        "host" => Role::Host,
                        _ => s.role,
                    }
                }
                "peer" => s.peer = (!value.is_empty()).then(|| value.to_owned()),
                "port" => s.port = value.parse().ok().filter(|&p| p != 0).unwrap_or(s.port),
                "name" => {
                    s.name = Some(clean_name(value))
                        .filter(|n| !n.is_empty())
                        .unwrap_or(s.name)
                }
                "crowd" => s.crowd = switch(value).unwrap_or(s.crowd),
                "time" => s.time = switch(value).unwrap_or(s.time),
                "weather" => s.weather = weather(value).unwrap_or(s.weather),
                "puppet" => s.puppet = puppet(value).unwrap_or(s.puppet),
                "ghost" => s.ghost = switch(value).unwrap_or(s.ghost),
                "hud" => s.hud = hud(value).unwrap_or(s.hud),
                "toasts" => s.toasts = switch(value).unwrap_or(s.toasts),
                "overlay" => s.overlay = overlay(value).unwrap_or(s.overlay),
                "recent"
                    if !value.is_empty()
                        && s.recent.len() < RECENT_KEEP
                        && !s.recent.iter().any(|r| r == value) =>
                {
                    s.recent.push(value.to_owned());
                }
                _ => {}
            }
        }
        s
    }

    pub fn text(&self) -> String {
        let mut out = String::from(
            "# Co-op's own settings, written by its menu. JAXE_COOP_* variables win over these.\n",
        );
        let mut put = |k: &str, v: &str| out.push_str(&format!("{k}={v}\n"));
        put("start", start_word(self.start));
        put("role", role_word(self.role));
        put("peer", self.peer.as_deref().unwrap_or(""));
        put("port", &self.port.to_string());
        put("name", &self.name);
        put("crowd", on_off(self.crowd));
        put("time", on_off(self.time));
        put("weather", weather_word(self.weather));
        put("puppet", puppet_word(self.puppet));
        put("ghost", on_off(self.ghost));
        put("hud", hud_word(self.hud));
        put("toasts", on_off(self.toasts));
        put("overlay", overlay_word(self.overlay));
        for r in &self.recent {
            put("recent", r);
        }
        out
    }

    /// Puts `addr` first in the recent hosts, once, keeping [`RECENT_KEEP`].
    pub fn remember(&mut self, addr: &str) {
        let addr = addr.trim();
        if addr.is_empty() {
            return;
        }
        self.recent.retain(|r| r != addr);
        self.recent.insert(0, addr.to_owned());
        self.recent.truncate(RECENT_KEEP);
    }

    /// The setting as its `JAXE_COOP_*` variable would say it, for [`crate::config::Config::from`].
    pub fn var(&self, name: &str) -> Option<String> {
        Some(match name {
            "JAXE_COOP_ROLE" => role_word(self.role).to_owned(),
            "JAXE_COOP_PEER" => self.peer.clone()?,
            "JAXE_COOP_PORT" => self.port.to_string(),
            "JAXE_COOP_NAME" => self.name.clone(),
            "JAXE_COOP_CROWD" => on_off(self.crowd).to_owned(),
            "JAXE_COOP_TIME" => on_off(self.time).to_owned(),
            "JAXE_COOP_WEATHER" => weather_word(self.weather).to_owned(),
            "JAXE_COOP_PUPPET" => puppet_word(self.puppet).to_owned(),
            "JAXE_COOP_GHOST" => on_off(self.ghost).to_owned(),
            _ => return None,
        })
    }

    /// What a run does at start: `JAXE_COOP` when set (`1`/`on`: on; `standby`; anything
    /// else: off), else the file's `start`.
    pub fn start_with(&self, env: Option<&str>) -> Start {
        match env.map(|v| v.trim().to_ascii_lowercase()) {
            Some(v) if v == "standby" => Start::Standby,
            Some(v) if v.is_empty() => self.start,
            Some(v) => {
                if crate::config::switch(&v) {
                    Start::On
                } else {
                    Start::Off
                }
            }
            None => self.start,
        }
    }

    fn apply(&mut self, set: &Set) {
        match set {
            Set::Crowd(on) => self.crowd = *on,
            Set::Time(on) => self.time = *on,
            Set::Weather(w) => self.weather = *w,
            Set::Puppet(p) => self.puppet = *p,
            Set::Ghost(on) => self.ghost = *on,
            Set::Hud(h) => self.hud = *h,
            Set::Toasts(on) => self.toasts = *on,
            Set::Overlay(o) => self.overlay = *o,
            Set::Start(s) => self.start = *s,
            Set::Port(p) => self.port = *p,
            Set::Name(n) => self.name = n.clone(),
        }
    }
}

/// A setting changed by a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Set {
    Crowd(bool),
    Time(bool),
    Weather(Weather),
    Puppet(Puppet),
    Ghost(bool),
    Hud(Hud),
    Toasts(bool),
    Overlay(Overlay),
    Start(Start),
    Port(u16),
    Name(String),
}

impl Set {
    /// Whether the game's thread must act on it now (the rest is read at the next connect or start).
    pub fn for_game(&self) -> bool {
        matches!(
            self,
            Set::Crowd(_) | Set::Time(_) | Set::Weather(_) | Set::Puppet(_) | Set::Ghost(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Host on the saved port (or this one).
    Host {
        port: Option<u16>,
    },
    /// Join the host at this address (`text` as typed, remembered with it).
    Join {
        addr: SocketAddr,
        text: String,
    },
    /// Join the last host again.
    Retry,
    /// Co-op off: everything it made removed, the crowd given back, the socket closed.
    Off,
    Set(Set),
    /// Forget the recent hosts.
    Forget,
    /// Go to the other player: this player put beside them.
    Meet,
    /// Co-op's own menu opened (its overlay windows only).
    Open,
}

impl Command {
    fn for_game(&self) -> bool {
        match self {
            Command::Host { .. } | Command::Join { .. } | Command::Retry | Command::Off => true,
            Command::Set(set) => set.for_game(),
            Command::Forget => false,
            Command::Meet => true,
            Command::Open => false,
        }
    }
}

/// The help line the menu and the debug port show.
pub const HELP: &str = "host [PORT] | join ADDR[:PORT] | retry | off | forget | meet | open | set crowd|time|ghost|toasts on|off | set weather state|type|off | set puppet task|warp | set hud off|compact|full | set overlay auto|host|window | set start off|standby|on | set port N | set name TEXT";

/// One command line. `resolve` turns an address as typed into one to send to (with
/// `port` when it has none).
pub fn parse(
    line: &str,
    port: u16,
    resolve: &dyn Fn(&str, u16) -> Result<SocketAddr, String>,
) -> Result<Command, String> {
    let mut words = line.split_whitespace();
    let verb = words.next().unwrap_or_default().to_ascii_lowercase();
    let rest: Vec<&str> = words.collect();
    let one = |what: &str| {
        rest.first()
            .copied()
            .ok_or_else(|| format!("{verb}: {what}"))
    };
    Ok(match verb.as_str() {
        "host" | "on" => Command::Host {
            port: match rest.first() {
                None => None,
                Some(p) => Some(
                    p.parse::<u16>()
                        .ok()
                        .filter(|&p| p != 0)
                        .ok_or_else(|| format!("host: {p:?} is not a port"))?,
                ),
            },
        },
        "join" | "connect" => {
            let text = one("ADDR[:PORT]")?;
            Command::Join {
                addr: resolve(text, port)?,
                text: text.to_owned(),
            }
        }
        "retry" | "reconnect" => Command::Retry,
        "off" | "stop" | "disconnect" => Command::Off,
        "forget" => Command::Forget,
        "meet" | "goto" => Command::Meet,
        "open" => Command::Open,
        "set" => {
            let key = one("KEY VALUE")?.to_ascii_lowercase();
            let value = rest.get(1..).map(|v| v.join(" ")).unwrap_or_default();
            let bad = || format!("set {key}: {value:?} is not a value for it");
            Command::Set(match key.as_str() {
                "crowd" => Set::Crowd(switch(&value).ok_or_else(bad)?),
                "time" | "clock" => Set::Time(switch(&value).ok_or_else(bad)?),
                "ghost" => Set::Ghost(switch(&value).ok_or_else(bad)?),
                "toasts" | "notices" => Set::Toasts(switch(&value).ok_or_else(bad)?),
                "weather" => Set::Weather(weather(&value).ok_or_else(bad)?),
                "puppet" => Set::Puppet(puppet(&value).ok_or_else(bad)?),
                "hud" => Set::Hud(hud(&value).ok_or_else(bad)?),
                "overlay" => Set::Overlay(overlay(&value).ok_or_else(bad)?),
                "start" => Set::Start(start(&value).ok_or_else(bad)?),
                "port" => Set::Port(
                    value
                        .parse()
                        .ok()
                        .filter(|&p: &u16| p != 0)
                        .ok_or_else(bad)?,
                ),
                "name" => Set::Name(
                    Some(clean_name(&value))
                        .filter(|n| !n.is_empty())
                        .ok_or_else(bad)?,
                ),
                _ => return Err(format!("set: no setting {key:?}")),
            })
        }
        "" => return Err("no command".into()),
        other => return Err(format!("{other:?}: not a command ({HELP})")),
    })
}

/// What co-op is doing, in the words every page and notice uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// Not loaded in this run.
    #[default]
    Off,
    /// Loaded, no socket.
    Standby,
    /// Host, nobody here yet.
    Hosting,
    /// Guest, not heard from the host yet.
    Connecting,
    Connected,
    /// Guest, the host not heard for a while after being connected (the hello goes on).
    Reconnecting,
    /// Removing what co-op made before going to standby.
    Stopping,
}

pub fn phase_word(p: Phase) -> &'static str {
    match p {
        Phase::Off => "off",
        Phase::Standby => "standby",
        Phase::Hosting => "hosting",
        Phase::Connecting => "connecting",
        Phase::Connected => "connected",
        Phase::Reconnecting => "reconnecting",
        Phase::Stopping => "stopping",
    }
}

/// The phase from what the game's thread knows.
pub fn phase(active: Option<Role>, stopping: bool, connected: bool, was_connected: bool) -> Phase {
    match (stopping, active, connected) {
        (true, ..) => Phase::Stopping,
        (false, None, _) => Phase::Standby,
        (false, Some(_), true) => Phase::Connected,
        (false, Some(Role::Host), false) => Phase::Hosting,
        (false, Some(Role::Guest), false) if was_connected => Phase::Reconnecting,
        (false, Some(Role::Guest), false) => Phase::Connecting,
    }
}

/// What the game's thread says it is doing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Live {
    pub phase: Phase,
    pub role: Option<Role>,
    /// The socket's own address.
    pub local: Option<SocketAddr>,
    /// Guest: the host's address.
    pub host: Option<SocketAddr>,
    /// The other player's name (empty until heard).
    pub peer: String,
    /// Seconds in this phase.
    pub for_s: u64,
    pub rtt_ms: Option<u32>,
    pub kbps_in: f32,
    pub kbps_out: f32,
    /// Counts since the socket opened.
    pub sent: u64,
    pub received: u64,
    pub lost: u64,
    pub late: u64,
    pub resent: u64,
    pub waiting: u32,
    pub by_type: String,
    /// Copies and pending creations left while stopping.
    pub left: u32,
    /// Copies of the host's crowd here (guest), the crowd being shared.
    pub copies: u32,
}

/// The notices a change from `was` to `now` makes.
pub fn notices_for(was: &Live, now: &Live) -> Vec<String> {
    let mut out = Vec::new();
    let peer = |l: &Live| {
        if l.peer.is_empty() {
            "the other player".to_owned()
        } else {
            l.peer.clone()
        }
    };
    if now.phase == Phase::Connected && was.phase != Phase::Connected {
        out.push(match now.role {
            Some(Role::Host) => format!("{} joined", peer(now)),
            _ => format!("connected to {}", peer(now)),
        });
    }
    // The host's guest went (a host that was a guest a moment ago is a new start, below).
    let guest_left = was.phase == Phase::Connected
        && now.phase == Phase::Hosting
        && was.role == Some(Role::Host);
    if guest_left {
        out.push(format!("{} left", peer(was)));
    }
    if was.phase == Phase::Connected && now.phase == Phase::Reconnecting {
        out.push(format!("connection to {} lost: trying again", peer(was)));
    }
    // A stop ends within the tick it began when nothing is still being made: the phase goes
    // straight from running to standby, or to the next start.
    if now.phase == Phase::Hosting && was.phase != Phase::Hosting && !guest_left {
        let port = now.local.map_or(0, |a| a.port());
        out.push(format!("hosting on port {port}"));
    }
    // Connecting follows a start (a loss is Reconnecting).
    if now.phase == Phase::Connecting && was.phase != Phase::Connecting {
        out.push(format!(
            "joining {}",
            now.host.map_or_else(|| "?".to_owned(), |h| h.to_string())
        ));
    }
    if now.phase == Phase::Standby && !matches!(was.phase, Phase::Standby | Phase::Off) {
        out.push("co-op off: its copies removed, the crowd given back".to_owned());
    }
    out
}

struct Control {
    settings: Settings,
    path: Option<PathBuf>,
    /// Whether co-op's hook is in the title this run (else nothing can start).
    loaded: bool,
    queue: VecDeque<Command>,
    live: Live,
    notices: VecDeque<(Instant, String)>,
    error: Option<String>,
}

static CONTROL: Mutex<Option<Control>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Control) -> T) -> T {
    let mut guard = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    f(made(&mut guard))
}

/// As [`with`], or `None` at once if a menu holds the lock: the game's thread never waits.
fn try_with<T>(f: impl FnOnce(&mut Control) -> T) -> Option<T> {
    let mut guard = match CONTROL.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    Some(f(made(&mut guard)))
}

fn made(guard: &mut Option<Control>) -> &mut Control {
    guard.get_or_insert_with(|| Control {
        settings: Settings::default(),
        path: None,
        loaded: false,
        queue: VecDeque::new(),
        live: Live::default(),
        notices: VecDeque::new(),
        error: None,
    })
}

/// Reads the settings file at `path` (none: the defaults, never written).
pub fn init(path: Option<PathBuf>) -> Settings {
    let settings = path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map_or_else(Settings::default, |t| Settings::parse(&t));
    with(|c| {
        c.settings = settings.clone();
        c.path = path;
    });
    settings
}

/// The settings this run started with (an environment variable may have set any), held
/// for the menu to show and reuse; not written until the menu changes one.
pub fn seed(config: &crate::config::Config) {
    with(|c| {
        let s = &mut c.settings;
        s.role = config.role;
        match (config.role, config.host) {
            (Role::Guest, Some(h)) => {
                s.peer = Some(h.to_string());
                s.port = h.port();
            }
            _ => s.port = config.bind.port(),
        }
        s.name = config.name.clone();
        (s.crowd, s.time, s.weather, s.puppet, s.ghost) = (
            config.crowd,
            config.time,
            config.weather,
            config.puppet,
            config.ghost,
        );
    });
}

pub fn settings() -> Settings {
    with(|c| c.settings.clone())
}

/// Co-op's hook is in (or could not be put in) this run.
pub fn set_loaded(loaded: bool) {
    with(|c| {
        c.loaded = loaded;
        if loaded && c.live.phase == Phase::Off {
            c.live.phase = Phase::Standby;
        }
    });
}

/// What to write: taken under the lock, written after it is let go.
fn to_save(c: &Control) -> Option<(PathBuf, String)> {
    c.path.clone().map(|p| (p, c.settings.text()))
}

fn save(file: Option<(PathBuf, String)>) {
    if let Some((path, text)) = file
        && let Err(e) = std::fs::write(&path, text)
    {
        tracing::warn!("coop: {} not written: {e}", path.display());
    }
}

/// A notice of the game's thread's own (shown as the others are).
pub fn say(text: String) {
    with(|c| notice(c, text));
}

fn notice(c: &mut Control, text: String) {
    tracing::info!("coop: notice: {text}");
    c.notices.push_back((Instant::now(), text));
    while c.notices.len() > 8 {
        c.notices.pop_front();
    }
}

/// Resolves `text` (`address[:port]`, a name) on the caller's thread: never on the game's.
fn resolve(text: &str, port: u16) -> Result<SocketAddr, String> {
    crate::config::peer(text, port)
}

/// A menu's command: done (a setting), queued for the game's thread, or refused. The
/// answer is a line to show.
pub fn command(line: &str) -> Result<String, String> {
    command_with(line, &resolve)
}

/// As [`command`] with addresses only as numbers (no name looked up): for the debug port,
/// whose commands run on the game's thread.
pub fn command_literal(line: &str) -> Result<String, String> {
    command_with(line, &|text, port| {
        text.parse::<SocketAddr>()
            .or_else(|_| {
                text.parse::<std::net::IpAddr>()
                    .map(|ip| SocketAddr::new(ip, port))
            })
            .map_err(|_| format!("{text:?}: only a numeric address here"))
    })
}

fn command_with(
    line: &str,
    resolve: &dyn Fn(&str, u16) -> Result<SocketAddr, String>,
) -> Result<String, String> {
    let (port, last) = with(|c| (c.settings.port, c.settings.peer.clone()));
    // Names are looked up here, with no lock held.
    let cmd = match parse(line, port, resolve)? {
        Command::Retry => {
            let text = last.ok_or("no host joined yet")?;
            Command::Join {
                addr: resolve(&text, port)?,
                text,
            }
        }
        other => other,
    };
    if cmd == Command::Open {
        if !crate::screen::window::active() {
            return Err(
                "co-op's menu shows with its own overlay windows: set overlay window first".into(),
            );
        }
        crate::screen::window::open_menu();
    }
    let overlay_to = match &cmd {
        Command::Set(Set::Overlay(o)) => Some(*o),
        _ => None,
    };
    let (said, file) = with(|c| {
        if cmd.for_game() && !c.loaded {
            return Err(String::from(
                "co-op is not loaded in this run: set Start to standby and start the game again",
            ));
        }
        let said = match &cmd {
            Command::Host { port } => {
                c.settings.role = Role::Host;
                if let Some(p) = port {
                    c.settings.port = *p;
                }
                format!("hosting on port {}", c.settings.port)
            }
            Command::Join { text, .. } => {
                c.settings.role = Role::Guest;
                c.settings.peer = Some(text.clone());
                c.settings.remember(text);
                format!("joining {text}")
            }
            Command::Retry => "joining again".into(),
            Command::Off => "co-op off".into(),
            Command::Set(set) => {
                c.settings.apply(set);
                format!("{line} done")
            }
            Command::Meet => "going to the other player".into(),
            Command::Open => "menu opened".into(),
            Command::Forget => {
                c.settings.recent.clear();
                "recent hosts forgotten".into()
            }
        };
        let file = to_save(c);
        if cmd.for_game() {
            c.error = None;
            c.queue.push_back(cmd);
        }
        Ok((said, file))
    })?;
    save(file);
    if let Some(o) = overlay_to {
        crate::screen::window::set(o);
    }
    Ok(said)
}

/// The game's thread: the commands queued since its last tick.
pub fn take() -> Vec<Command> {
    try_with(|c| c.queue.drain(..).collect()).unwrap_or_default()
}

/// The game's thread: what it is doing now. Makes the notices.
pub fn publish(live: Live) {
    // Busy: said at the next publish, the notices then made from the same change.
    try_with(|c| {
        for text in notices_for(&c.live, &live) {
            notice(c, text);
        }
        c.live = live;
    });
}

/// The game's thread: a command could not be done.
pub fn fail(why: String) {
    tracing::warn!("coop: {why}");
    with(|c| {
        notice(c, why.clone());
        c.error = Some(why);
    });
}

/// The notices younger than [`NOTICE_FOR`], oldest first (none while toasts are off).
pub fn notices() -> Vec<String> {
    with(|c| {
        if !c.settings.toasts {
            return Vec::new();
        }
        c.notices
            .iter()
            .filter(|(at, _)| at.elapsed() < NOTICE_FOR)
            .map(|(_, t)| t.clone())
            .collect()
    })
}

/// As [`notices`], each with its age: for notices that slide in and out.
pub fn notices_aged() -> Vec<(Duration, String)> {
    with(|c| {
        if !c.settings.toasts {
            return Vec::new();
        }
        c.notices
            .iter()
            .map(|(at, t)| (at.elapsed(), t.clone()))
            .filter(|(age, _)| *age < NOTICE_FOR)
            .collect()
    })
}

pub fn live() -> Live {
    with(|c| c.live.clone())
}

/// This computer's address on its network (the one a route to the internet leaves by):
/// found without sending anything (a UDP socket's connect only picks the route).
fn lan_ip() -> Option<std::net::IpAddr> {
    static FOUND: std::sync::OnceLock<Option<std::net::IpAddr>> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        s.connect("192.0.2.1:9").ok()?; // TEST-NET-1: never answered, and nothing is sent
        Some(s.local_addr().ok()?.ip()).filter(|ip| !ip.is_unspecified())
    })
}

/// Everything a menu shows, as `key=value` lines (`check`, `notice` and `recent` repeat).
pub fn status_text() -> String {
    let (settings, loaded, live, error) = with(|c| {
        (
            c.settings.clone(),
            c.loaded,
            c.live.clone(),
            c.error.clone(),
        )
    });
    let mut out = String::new();
    let mut put = |k: &str, v: &str| out.push_str(&format!("{k}={v}\n"));
    put("loaded", if loaded { "1" } else { "0" });
    put(
        "phase",
        phase_word(if loaded { live.phase } else { Phase::Off }),
    );
    put("role", live.role.map_or("", role_word));
    put(
        "local",
        &live.local.map_or_else(String::new, |a| a.to_string()),
    );
    put(
        "lan",
        &lan_ip().map_or_else(String::new, |ip| ip.to_string()),
    );
    put(
        "host",
        &live.host.map_or_else(String::new, |a| a.to_string()),
    );
    put("peer", &live.peer);
    put("for_s", &live.for_s.to_string());
    put(
        "rtt_ms",
        &live.rtt_ms.map_or_else(String::new, |r| r.to_string()),
    );
    put("kbps_in", &format!("{:.1}", live.kbps_in));
    put("kbps_out", &format!("{:.1}", live.kbps_out));
    put("sent", &live.sent.to_string());
    put("received", &live.received.to_string());
    put("lost", &live.lost.to_string());
    put("late", &live.late.to_string());
    put("resent", &live.resent.to_string());
    put("waiting", &live.waiting.to_string());
    put("by_type", &live.by_type);
    put("left", &live.left.to_string());
    put("error", error.as_deref().unwrap_or(""));
    if let Some(s) = crate::ui::status().filter(|_| {
        matches!(
            live.phase,
            Phase::Hosting | Phase::Connecting | Phase::Connected | Phase::Reconnecting
        )
    }) {
        put("loss", &format!("{:.1}", s.loss_percent));
        put(
            "apart_m",
            &s.apart_m.map_or_else(String::new, |m| format!("{m:.0}")),
        );
        put(
            "crowd",
            &format!("{} {}", if s.sharing { "shared" } else { "own" }, s.crowd),
        );
        put("ticks", &format!("{:.0}", s.ticks_per_s));
        for check in &s.checks {
            put(
                "check",
                &format!(
                    "{}|{}|{}",
                    check.name,
                    u8::from(check.ok),
                    check.detail.replace('\n', " ")
                ),
            );
        }
    }
    for n in notices() {
        put("notice", &n);
    }
    put("set.start", start_word(settings.start));
    put("set.role", role_word(settings.role));
    put("set.peer", settings.peer.as_deref().unwrap_or(""));
    put("set.port", &settings.port.to_string());
    put("set.name", &settings.name);
    put("set.crowd", on_off(settings.crowd));
    put("set.time", on_off(settings.time));
    put("set.weather", weather_word(settings.weather));
    put("set.puppet", puppet_word(settings.puppet));
    put("set.ghost", on_off(settings.ghost));
    put("set.hud", hud_word(settings.hud));
    put("set.toasts", on_off(settings.toasts));
    for r in &settings.recent {
        put("recent", r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str, port: u16) -> Result<SocketAddr, String> {
        text.parse::<SocketAddr>()
            .or_else(|_| {
                text.parse::<std::net::IpAddr>()
                    .map(|ip| SocketAddr::new(ip, port))
            })
            .map_err(|_| format!("{text:?} is not an address"))
    }

    fn p(line: &str) -> Result<Command, String> {
        parse(line, 7790, &ip)
    }

    #[test]
    fn commands_are_read() {
        assert_eq!(p("host"), Ok(Command::Host { port: None }));
        assert_eq!(p("HOST 7800"), Ok(Command::Host { port: Some(7800) }));
        assert!(p("host 0").is_err() && p("host x").is_err());
        assert_eq!(
            p("join 192.168.1.4"),
            Ok(Command::Join {
                addr: "192.168.1.4:7790".parse().unwrap(),
                text: "192.168.1.4".into()
            })
        );
        assert_eq!(
            p("join 10.0.0.2:9000")
                .map(|c| matches!(c, Command::Join { addr, .. } if addr.port() == 9000)),
            Ok(true)
        );
        assert!(p("join").is_err() && p("join nowhere").is_err());
        assert_eq!(p("disconnect"), Ok(Command::Off));
        assert_eq!(p("retry"), Ok(Command::Retry));
        assert_eq!(p("set crowd off"), Ok(Command::Set(Set::Crowd(false))));
        assert_eq!(
            p("set weather type"),
            Ok(Command::Set(Set::Weather(Weather::Type)))
        );
        assert_eq!(
            p("set hud compact"),
            Ok(Command::Set(Set::Hud(Hud::Compact)))
        );
        assert_eq!(
            p("set overlay window"),
            Ok(Command::Set(Set::Overlay(Overlay::Window)))
        );
        assert_eq!(
            p("set start standby"),
            Ok(Command::Set(Set::Start(Start::Standby)))
        );
        assert_eq!(
            p("set name  Ann the Great Player Name "),
            Ok(Command::Set(Set::Name("Ann the Great Pl".into())))
        );
        assert!(p("set crowd maybe").is_err() && p("set colour red").is_err() && p("set").is_err());
        assert!(p("").is_err() && p("fly").unwrap_err().contains("not a command"));
    }

    #[test]
    fn only_what_the_game_does_is_queued_for_it() {
        assert!(
            p("host").unwrap().for_game()
                && p("off").unwrap().for_game()
                && p("set crowd on").unwrap().for_game()
        );
        assert!(
            !p("set hud off").unwrap().for_game()
                && !p("set port 7791").unwrap().for_game()
                && !p("forget").unwrap().for_game()
        );
    }

    #[test]
    fn settings_go_to_text_and_back() {
        let mut s = Settings {
            start: Start::Standby,
            role: Role::Guest,
            peer: Some("192.168.1.4".into()),
            port: 7800,
            name: "Ann".into(),
            crowd: false,
            time: false,
            weather: Weather::Type,
            puppet: Puppet::Warp,
            ghost: false,
            hud: Hud::Compact,
            toasts: false,
            overlay: Overlay::Window,
            recent: Vec::new(),
        };
        s.remember("192.168.1.4");
        s.remember("127.0.0.1:7791");
        assert_eq!(Settings::parse(&s.text()), s);
        assert_eq!(Settings::parse(""), Settings::default());
        // Lines it cannot use keep the defaults.
        let odd = Settings::parse("port=0\nhud=huge\nname=\nrole=server\nnonsense\nrecent=\n");
        assert_eq!(Settings::parse("overlay=both").overlay, Overlay::Auto);
        // No host here: auto is co-op's own windows.
        assert_eq!(Overlay::Auto.resolved(), Overlay::Window);
        assert_eq!(Overlay::Host.resolved(), Overlay::Host);
        assert_eq!(odd, Settings::default());
    }

    #[test]
    fn recent_hosts_are_newest_first_once_and_few() {
        let mut s = Settings::default();
        for a in ["a", "b", "a", " c ", ""] {
            s.remember(a);
        }
        assert_eq!(s.recent, ["c", "a", "b"]);
        for i in 0..10 {
            s.remember(&format!("h{i}"));
        }
        assert_eq!(s.recent.len(), RECENT_KEEP);
        assert_eq!(s.recent[0], "h9");
    }

    #[test]
    fn the_file_fills_what_the_environment_leaves() {
        let s = Settings {
            role: Role::Guest,
            peer: Some("10.0.0.2".into()),
            port: 7800,
            crowd: false,
            ..Settings::default()
        };
        let env = [("JAXE_COOP_PORT", "7795")];
        let get = |name: &str| {
            env.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
                .or_else(|| s.var(name))
        };
        let c = crate::config::Config::from(&get).unwrap();
        assert_eq!(c.role, Role::Guest);
        assert_eq!(c.host, Some("10.0.0.2:7795".parse().unwrap()));
        assert!(!c.crowd);
    }

    #[test]
    fn start_follows_the_variable_then_the_file() {
        let s = Settings {
            start: Start::Standby,
            ..Settings::default()
        };
        assert_eq!(s.start_with(None), Start::Standby);
        assert_eq!(s.start_with(Some("")), Start::Standby);
        assert_eq!(s.start_with(Some("1")), Start::On);
        assert_eq!(s.start_with(Some("standby")), Start::Standby);
        assert_eq!(s.start_with(Some("0")), Start::Off);
    }

    #[test]
    fn the_phase_says_what_is_going_on() {
        assert_eq!(phase(None, false, false, false), Phase::Standby);
        assert_eq!(phase(Some(Role::Host), true, true, true), Phase::Stopping);
        assert_eq!(phase(Some(Role::Host), false, false, true), Phase::Hosting);
        assert_eq!(
            phase(Some(Role::Guest), false, false, false),
            Phase::Connecting
        );
        assert_eq!(
            phase(Some(Role::Guest), false, false, true),
            Phase::Reconnecting
        );
        assert_eq!(
            phase(Some(Role::Guest), false, true, true),
            Phase::Connected
        );
    }

    #[test]
    fn notices_come_from_changes() {
        let host = |phase| Live {
            phase,
            role: Some(Role::Host),
            peer: "Kite".into(),
            local: Some("0.0.0.0:7790".parse().unwrap()),
            ..Live::default()
        };
        let guest = |phase| Live {
            phase,
            role: Some(Role::Guest),
            peer: "Ann".into(),
            host: Some("10.0.0.1:7790".parse().unwrap()),
            ..Live::default()
        };
        assert_eq!(
            notices_for(&host(Phase::Standby), &host(Phase::Hosting)),
            ["hosting on port 7790"]
        );
        assert_eq!(
            notices_for(&host(Phase::Hosting), &host(Phase::Connected)),
            ["Kite joined"]
        );
        assert_eq!(
            notices_for(&host(Phase::Connected), &host(Phase::Hosting)),
            ["Kite left"]
        );
        assert_eq!(
            notices_for(&guest(Phase::Standby), &guest(Phase::Connecting)),
            ["joining 10.0.0.1:7790"]
        );
        assert_eq!(
            notices_for(&guest(Phase::Connecting), &guest(Phase::Connected)),
            ["connected to Ann"]
        );
        assert_eq!(
            notices_for(&guest(Phase::Connected), &guest(Phase::Reconnecting)),
            ["connection to Ann lost: trying again"]
        );
        assert_eq!(
            notices_for(&host(Phase::Connected), &host(Phase::Stopping)),
            Vec::<String>::new()
        );
        assert_eq!(
            notices_for(&host(Phase::Stopping), &host(Phase::Standby)),
            ["co-op off: its copies removed, the crowd given back"]
        );
        // What the game gives when a stop ends in the tick it began.
        assert_eq!(
            notices_for(&host(Phase::Connected), &host(Phase::Standby)),
            ["co-op off: its copies removed, the crowd given back"]
        );
        assert_eq!(
            notices_for(&host(Phase::Hosting), &host(Phase::Standby)),
            ["co-op off: its copies removed, the crowd given back"]
        );
        assert_eq!(
            notices_for(&host(Phase::Hosting), &guest(Phase::Connecting)),
            ["joining 10.0.0.1:7790"]
        );
        assert_eq!(
            notices_for(&guest(Phase::Connected), &guest(Phase::Connecting)),
            ["joining 10.0.0.1:7790"]
        );
        assert_eq!(
            notices_for(&guest(Phase::Connected), &host(Phase::Hosting)),
            ["hosting on port 7790"]
        );
        assert!(notices_for(&host(Phase::Connected), &host(Phase::Connected)).is_empty());
    }

    #[test]
    fn a_run_without_coop_refuses_what_needs_the_game_and_keeps_settings() {
        // The one test that touches the global: alone it sees it as it left it.
        init(None);
        set_loaded(false);
        assert!(command("host").unwrap_err().contains("not loaded"));
        assert_eq!(
            command("set hud compact"),
            Ok("set hud compact done".into())
        );
        assert_eq!(settings().hud, Hud::Compact);
        assert!(take().is_empty());
        let text = status_text();
        assert!(
            text.contains("loaded=0\n")
                && text.contains("phase=off\n")
                && text.contains("set.hud=compact\n"),
            "{text}"
        );
        set_loaded(true);
        assert_eq!(command("set crowd off"), Ok("set crowd off done".into()));
        assert_eq!(
            command("join 127.0.0.1:7791"),
            Ok("joining 127.0.0.1:7791".into())
        );
        assert_eq!(
            take(),
            [
                Command::Set(Set::Crowd(false)),
                Command::Join {
                    addr: "127.0.0.1:7791".parse().unwrap(),
                    text: "127.0.0.1:7791".into()
                }
            ]
        );
        assert_eq!(settings().recent, ["127.0.0.1:7791"]);
        assert_eq!(settings().role, Role::Guest);
        publish(Live {
            phase: Phase::Connecting,
            role: Some(Role::Guest),
            host: Some("127.0.0.1:7791".parse().unwrap()),
            ..Live::default()
        });
        assert_eq!(notices(), ["joining 127.0.0.1:7791"]);
        assert!(status_text().contains("notice=joining 127.0.0.1:7791\n"));
        // A run started from the environment: the menu shows and reuses what it runs with.
        let env = [("JAXE_COOP_PORT", "7795"), ("JAXE_COOP_TIME", "off")];
        let config = crate::config::Config::from(&|n: &str| {
            env.iter()
                .find(|(k, _)| *k == n)
                .map(|(_, v)| (*v).to_owned())
        })
        .unwrap();
        seed(&config);
        let s = settings();
        assert_eq!((s.role, s.port, s.time), (Role::Host, 7795, false));
        // The debug port's commands take numbers only (no name looked up on the game's thread).
        assert!(
            command_literal("join localhost")
                .unwrap_err()
                .contains("numeric")
        );
        assert!(command_literal("join 127.0.0.1").is_ok());
    }
}
